//! ハイライトのワーカーで動かすジョブ（設計書 7 章）。
//!
//! 左右の入力の解析状態をジョブの間で持ち続け、入力が変わるたびに変わった行から解析し直す。
//! 表示範囲を先に仮に塗り、残りを先頭から左右交互に少しずつ進めて、そのたびに結果を渡す。
//! 左右で同じ内容の行が続く範囲は、先に解析した側の結果を借りる。差分ツールの左右はほとんど同じ
//! 内容なので、借りれば全行の解析は片側分に近づく。借りられる行が少ないとき（全面置換など）は、
//! 左右を並行して解析する。

use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use syntect::parsing::{SyntaxReference, SyntaxSet};

use super::align::{self, Run};
#[cfg(test)]
use super::document::Shortcuts;
use super::document::{Document, LineTokens, Peer, Tokenizer};
use super::parallel::Parallel;
use super::styles::{Highlighters, StylePalette, StyleResolver, StyleTable, Themes};
use super::{Language, theme_vs};
use crate::diff::Timeout;
use crate::engine::Cancelled;
use crate::text::LineIndex;
use crate::view::Side;

/// 先頭からの解析を 1 回に進める行数。2 万行の JS で 1 行あたり約 0.14ms なので、1 回は数十 ms。
/// 結果を渡す回数（受け取る側の作業）と、色が付くまでの待ちの釣り合いで決める。
const ADVANCE_LINES: u32 = 256;

/// 左右を並行して解析する、短い側の解析の残りの行数の下限。
///
/// 並行にすると右側の構文の正規表現をもう 1 組コンパイルするので、footprint が 10〜14 MiB 増え、
/// malloc が OS に返さないためアプリを閉じるまで残る。左右とも全行が異なる JS で、300 行は速くならず
/// +10 MiB、5,000 行は全行の解析が 1.17 秒から 0.74 秒で +12 MiB、1 万行は 3.59 秒から 2.59 秒で
/// +13 MiB、2 万行は 7.6 秒から 5.2 秒で +14 MiB だった。1 万行以下は並行しなくても 3.6 秒ほどで
/// 解析し終えるので、メモリを増やさない方を選ぶ。
const SPLIT_MIN_BACKLOG: u32 = 10_000;

const SIDES: [Side; 2] = [Side::Original, Side::Modified];

/// ハイライトのワーカーへの入力。
#[derive(Clone, Debug)]
pub struct HighlightRequest {
    /// `None` は Plain Text（解析しない）。
    pub language: Option<Language>,
    pub original: Arc<[u16]>,
    pub modified: Arc<[u16]>,
    /// 左右の表示範囲（UTF-16 の位置）。ここを先に塗る。入力ペインと差分ペインのように、同じ側を
    /// 別の場所で表示していることがあるので、範囲は複数持てる。表示中のテキストが少し古い版でも、
    /// 先に塗る範囲がずれるだけなので、位置はそのまま渡してよい。
    pub visible: [Vec<Range<usize>>; 2],
}

/// 入力 1 つ分の解析の結果。結果が変わるたびに、その時点の全行分を渡す。
#[derive(Clone, Debug)]
pub struct HighlightResult {
    pub side: Side,
    pub language: Language,
    /// 結果の元にしたテキスト。表示中のテキストが別の版なら、`EditWindow` で位置を対応させて使う。
    pub text: Arc<[u16]>,
    /// `text` の行の索引。受け取る側が位置から行を引くのに使う。
    pub index: Arc<LineIndex>,
    /// 行ごとの結果（添字は 0 始まりの行）。前の結果から変わっていない行は、同じ `Arc` を指す。
    pub lines: Arc<Vec<LineTokens>>,
    /// 結果の ID から文字色の組を引く表。左右で同じ表の、その時点までの分。
    pub styles: Arc<StyleTable>,
    /// 全行を先頭から正確に解析し終えたか（`false` なら仮の色や未解析の行がある）。
    pub complete: bool,
}

impl HighlightResult {
    /// 色を付けない結果（入力が大きすぎるとき）。行の結果がないので、全文が既定の文字色になる。
    fn uncolored(side: Side, language: Language, text: Arc<[u16]>) -> Self {
        Self {
            side,
            language,
            index: Arc::new(LineIndex::new(&text)),
            text,
            lines: Arc::default(),
            styles: Arc::new(StyleTable::empty()),
            complete: true,
        }
    }
}

/// build.rs が作った構文のダンプ（two-face の構文の、Unicode の文字種を小さな文字クラスに置き換えたもの）。
static SYNTAX_DUMP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/syntaxes.bin"));

/// 構文を読む。各構文の中身（文脈）は、初めて使うときに展開される。
#[expect(
    clippy::expect_used,
    reason = "build.rs が同じ版の syntect で作ったダンプなので、読めなければビルドの誤り。読めることはテストで確かめる"
)]
pub(super) fn load_syntaxes() -> SyntaxSet {
    syntect::dumps::from_uncompressed_data(SYNTAX_DUMP)
        .expect("build.rs が作った構文のダンプを読める")
}

/// 構文と色の規則。言語を初めて選んだときに、ワーカーのスレッドで読む。
#[derive(Debug)]
struct Grammar {
    syntaxes: SyntaxSet,
    /// 左右を並行して解析するときに、右側が使う構文の複製。初めて並行にしたときに作る。
    ///
    /// 正規表現（regex-automata）は照合の作業領域をプールで持ち、最初に使ったスレッドだけが速い道を
    /// 通る。速い道でもプールの持ち主の欄を照合のたびに書くので、左右のスレッドが同じ正規表現を
    /// 使うと、その欄を CPU のキャッシュの間で取り合い、両側とも遅くなる（2 万行の全面置換で、並行に
    /// しても 7.4 秒かかり、CPU の時間が 15 秒から 19.5 秒に増えた）。複製の正規表現は未コンパイルから
    /// 始まり、右側のスレッドがコンパイルして持ち主になる。
    ///
    /// 並行の解析を終えたら捨てる。malloc が解放した領域を OS に返さないので footprint はほとんど
    /// 減らないが、増えることはない（2 万行の全面置換の後に、別の全面置換を続けて 153 MiB から 150 MiB、
    /// 1% 変更を続けて 158 MiB のまま）。次に並行にするときはコンパイルし直すが、右側のスレッドで
    /// 進むので、全行の解析の時間にはほとんど出ない（初めて並行にした 300 行で 127ms から 131ms）。
    /// 取り消されたときは、次のジョブも並行にすれば続きで使うので残し、並行にしなければ（片側が
    /// 解析し終えた、小さな入力に替わった、上限を超えた、言語を外した）そのジョブで捨てる。
    split_syntaxes: Option<SyntaxSet>,
    themes: Themes,
}

impl Grammar {
    fn load() -> Self {
        Self {
            syntaxes: load_syntaxes(),
            split_syntaxes: None,
            themes: Themes::new(&theme_vs::LIGHT, &theme_vs::DARK),
        }
    }

    fn syntax(&self, language: Language) -> &SyntaxReference {
        self.syntaxes
            .find_syntax_by_name(language.syntax_name())
            .unwrap_or_else(|| self.syntaxes.find_syntax_plain_text())
    }
}

/// 選んだ言語での、左右の解析状態。
#[derive(Debug)]
struct Active {
    language: Language,
    lanes: [Lane; 2],
    palette: StylePalette,
    alignment: Option<Alignment>,
}

/// 片側の解析状態。左右を並行して解析するときは、側ごとに別のスレッドで進める。
#[derive(Debug)]
struct Lane {
    document: Document,
    resolver: StyleResolver,
    /// 最後に渡した結果の版（`Document::revision`）と、そのときに解析し終えていたか。
    sent: Option<Sent>,
}

/// 渡した結果の印。版は行の結果が変わったときだけ増えるので、解析し終えたことは別に持つ。仮の色が
/// 正確な色と同じだった（打鍵の後によくある）ときは、版が変わらないまま解析し終えるので、版だけでは
/// 「解析し終えた」結果を渡しそびれる。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sent {
    revision: u64,
    complete: bool,
}

/// 1 回のジョブの間、左右で共有するもの。
#[derive(Clone, Copy)]
struct Job<'a> {
    language: Language,
    syntaxes: &'a SyntaxSet,
    highlighters: &'a Highlighters<'a>,
    palette: &'a StylePalette,
    cancel: &'a (dyn Timeout + Sync),
    /// 先頭からの解析を 1 回に進める行数（`ADVANCE_LINES`）。
    advance_lines: u32,
}

impl Lane {
    fn tokenizer<'a>(resolver: &'a mut StyleResolver, job: &'a Job<'_>) -> Tokenizer<'a> {
        Tokenizer {
            syntaxes: job.syntaxes,
            highlighters: job.highlighters,
            palette: job.palette,
            resolver,
            #[cfg(test)]
            tokenized: 0,
        }
    }

    fn paint_provisional(
        &mut self,
        visible: &[Range<usize>],
        job: &Job<'_>,
    ) -> Result<(), Cancelled> {
        let mut tokenizer = Self::tokenizer(&mut self.resolver, job);
        for chars in visible {
            let lines = self.document.lines_of(chars);
            self.document
                .paint_provisional(&mut tokenizer, lines, job.cancel)?;
        }
        Ok(())
    }

    fn advance(&mut self, peer: Option<Peer<'_>>, job: &Job<'_>) -> Result<(), Cancelled> {
        let mut tokenizer = Self::tokenizer(&mut self.resolver, job);
        self.document
            .advance(&mut tokenizer, job.advance_lines, peer, job.cancel)
    }

    /// 結果か、解析し終えたかが、前に渡したときから変わっていれば渡す。
    fn send(&mut self, side: Side, job: &Job<'_>, emit: &mut dyn FnMut(HighlightResult)) {
        let complete = self.document.is_complete();
        let sent = Some(Sent {
            revision: self.document.revision(),
            complete,
        });
        if self.sent == sent {
            return;
        }
        self.sent = sent;
        emit(HighlightResult {
            side,
            language: job.language,
            text: Arc::clone(self.document.text()),
            index: Arc::clone(self.document.index()),
            lines: self.document.lines(),
            styles: job.palette.table(),
            complete,
        });
    }
}

/// 左右で同じ内容の行が続く範囲と、それを求めたときのテキストの版（`Document::text_version`）。
#[derive(Debug)]
struct Alignment {
    versions: [u64; 2],
    runs: Vec<Run>,
}

impl Alignment {
    /// 今のテキストの範囲。テキストが変わっていて、解析の残りが多ければ求め直す。
    ///
    /// 打鍵のたびには求め直さない（2 万行で最大約 3ms かかる）。打鍵の後は前の結果への収束で
    /// 済むので、借りなくても解析はすぐ終わる。求め直すのは、どちらかの解析の残りが `min_backlog` 行
    /// （1 回に進める行数）を超えるときだけ。
    fn current<'a>(
        slot: &'a mut Option<Self>,
        lanes: &[Lane; 2],
        min_backlog: u32,
    ) -> Option<&'a [Run]> {
        let versions = lanes.each_ref().map(|lane| lane.document.text_version());
        let stale = slot
            .as_ref()
            .is_none_or(|alignment| alignment.versions != versions);
        if stale
            && lanes
                .iter()
                .any(|lane| lane.document.backlog() > min_backlog)
        {
            let [original, modified] = lanes.each_ref().map(|lane| lane.document.line_texts());
            *slot = Some(Self {
                versions,
                runs: align::matching_runs(&original, &modified),
            });
        }
        slot.as_ref()
            .filter(|alignment| alignment.versions == versions)
            .map(|alignment| alignment.runs.as_slice())
    }
}

/// ハイライトのワーカーが持ち続ける状態。`run` をジョブとして呼ぶ。
#[derive(Debug)]
pub struct Session {
    grammar: Option<Grammar>,
    active: Option<Active>,
    parallel: Box<dyn Parallel>,
    /// 先頭からの解析を 1 回に進める行数（`ADVANCE_LINES`）。
    advance_lines: u32,
    /// 左右を並行して解析する、短い側の解析の残りの行数の下限（`SPLIT_MIN_BACKLOG`）。
    split_min_backlog: u32,
}

impl Session {
    /// `parallel` は、借りられる行が少ないときに左右を並行して解析するのに使う。
    #[must_use]
    pub fn new(parallel: impl Parallel + 'static) -> Self {
        Self {
            grammar: None,
            active: None,
            parallel: Box::new(parallel),
            advance_lines: ADVANCE_LINES,
            split_min_backlog: SPLIT_MIN_BACKLOG,
        }
    }

    /// 1 回に進める行数を変える。小さな入力で、左右を交互に少しずつ進めて借りる道を試すテスト用。
    /// 行の対応づけも、解析の残りがこの行数を超えれば作る。
    #[cfg(test)]
    pub(super) const fn with_advance_lines(mut self, lines: u32) -> Self {
        self.advance_lines = lines;
        self
    }

    /// 並行にする下限を変える。小さな入力で並行の道を試すテスト用。
    #[cfg(test)]
    pub(super) const fn with_split_min_backlog(mut self, lines: u32) -> Self {
        self.split_min_backlog = lines;
        self
    }

    /// 左右の解析で、収束と借用で飛ばした回数の合計。テストがその道を通ったかを確かめる。
    #[cfg(test)]
    pub(super) fn shortcuts(&self) -> Shortcuts {
        self.active
            .as_ref()
            .map_or_else(Shortcuts::default, |active| {
                let [original, modified] =
                    active.lanes.each_ref().map(|lane| lane.document.shortcuts);
                original + modified
            })
    }

    /// 入力を反映して、全行を解析し終えるか取り消されるまで解析を進める。結果は変わるたびに `emit` に渡す。
    /// 左右を並行して解析しているときは、`emit` を解析のスレッドから（同時には 1 つずつ）呼ぶ。
    ///
    /// # Errors
    ///
    /// 新しい入力が来て `cancel` が無効になったら、行の切れ目で止めて `Cancelled` を返す。
    /// 解析状態は残るので、次の入力で続きから進める。
    pub fn run(
        &mut self,
        request: HighlightRequest,
        cancel: &(dyn Timeout + Sync),
        emit: &mut (dyn FnMut(HighlightResult) + Send),
    ) -> Result<(), Cancelled> {
        let Some(language) = request.language else {
            self.deactivate();
            return Ok(());
        };
        let texts = [request.original, request.modified];
        if texts.iter().any(|text| is_too_large(text)) {
            // 解析状態を捨ててメモリを返し、色のない結果を渡す（受け取る側は前の色を消す）。
            self.deactivate();
            for (side, text) in SIDES.into_iter().zip(texts) {
                emit(HighlightResult::uncolored(side, language, text));
            }
            return Ok(());
        }
        let grammar = self.grammar.get_or_insert_with(Grammar::load);
        match &mut self.active {
            Some(active) if active.language == language => {
                for (lane, text) in active.lanes.iter_mut().zip(texts) {
                    lane.document.set_text(text);
                }
            }
            _ => {
                let syntax = grammar.syntax(language);
                self.active = Some(Active {
                    language,
                    lanes: texts.map(|text| Lane {
                        document: Document::new(text, syntax),
                        resolver: StyleResolver::default(),
                        sent: None,
                    }),
                    palette: StylePalette::new(grammar.themes.defaults()),
                    alignment: None,
                });
            }
        }
        let Some(Active {
            lanes,
            palette,
            alignment,
            ..
        }) = &mut self.active
        else {
            return Ok(());
        };

        let Grammar {
            syntaxes,
            split_syntaxes,
            themes,
        } = grammar;
        let syntaxes = &*syntaxes;
        let highlighters = themes.highlighters();
        let job = Job {
            language,
            syntaxes,
            highlighters: &highlighters,
            palette,
            cancel,
            advance_lines: self.advance_lines,
        };
        for (lane, visible) in lanes.iter_mut().zip(&request.visible) {
            lane.paint_provisional(visible, &job)?;
        }
        for (lane, side) in lanes.iter_mut().zip(SIDES) {
            lane.send(side, &job, emit);
        }
        let runs = Alignment::current(alignment, lanes, self.advance_lines);
        if should_split(lanes, runs, self.split_min_backlog) {
            let modified = Job {
                syntaxes: split_syntaxes.get_or_insert_with(|| syntaxes.clone()),
                ..job
            };
            let outcome = split(lanes, &[job, modified], self.parallel.as_ref(), emit);
            if outcome.is_ok() {
                *split_syntaxes = None;
            }
            outcome
        } else {
            *split_syntaxes = None;
            alternate(lanes, runs, &job, emit)
        }
    }

    /// 解析状態と、取り消された並行の解析が残した構文の複製を捨てる。
    fn deactivate(&mut self) {
        self.active = None;
        if let Some(grammar) = &mut self.grammar {
            grammar.split_syntaxes = None;
        }
    }
}

/// 左右を並行して解析するか。両側とも解析の残りが `min_backlog` 行を超え、借りられる行が少ないとき
/// （全面置換など）だけ。
///
/// 並行にすると、待ち時間は借りずに交互に進めるより、短い側の解析の分だけ縮む。代わりに、借りられた
/// 行も解析するので CPU の時間は借りられた行の分だけ増える。縮む時間が増える時間より大きいときに選ぶ。
fn should_split(lanes: &[Lane; 2], runs: Option<&[Run]>, min_backlog: u32) -> bool {
    let shorter = lanes
        .iter()
        .map(|lane| lane.document.backlog())
        .min()
        .unwrap_or(0);
    let shared: u32 = runs.map_or(0, |runs| runs.iter().map(|run| run.len).sum());
    shorter > min_backlog && shared.saturating_mul(2) < shorter
}

/// Monaco と同じく、どちらかの側がこれを超えたらハイライトしない（textModel.js の
/// `LARGE_FILE_SIZE_THRESHOLD` と `LARGE_FILE_LINE_COUNT_THRESHOLD`。現行版は `largeFileOptimizations`
/// を既定のまま使っている）。解析状態・行の対応づけ・色の結果のメモリは行数に比例して増えるので、
/// 上限で抑える。Monaco は側ごとに止めるが、片側だけ色が付くと左右を見比べにくいので、両側とも止める。
pub(super) const MAX_TEXT_LEN: usize = 20 * 1024 * 1024;
pub(super) const MAX_LINES: usize = 300_000;

pub(super) fn is_too_large(text: &[u16]) -> bool {
    const LF: u16 = b'\n' as u16;
    // 行の数は改行の数 + 1。上限に届いた時点で数えるのをやめる。
    text.len() > MAX_TEXT_LEN
        || text
            .iter()
            .filter(|&&unit| unit == LF)
            .nth(MAX_LINES - 1)
            .is_some()
}

/// 左右交互に少しずつ進める。先に進んだ側の結果を、遅れている側が借りる。
fn alternate(
    lanes: &mut [Lane; 2],
    runs: Option<&[Run]>,
    job: &Job<'_>,
    emit: &mut dyn FnMut(HighlightResult),
) -> Result<(), Cancelled> {
    loop {
        let mut advanced = false;
        for side in SIDES {
            let [original, modified] = &mut *lanes;
            let (lane, other) = match side {
                Side::Original => (original, &*modified),
                Side::Modified => (modified, &*original),
            };
            if lane.document.is_complete() {
                continue;
            }
            let peer = runs.map(|runs| Peer {
                document: &other.document,
                runs,
                slot: slot(side),
            });
            lane.advance(peer, job)?;
            advanced = true;
            lane.send(side, job, emit);
        }
        if !advanced {
            return Ok(());
        }
    }
}

/// 片側の解析の終わり方。`None` は、並行して動かす口がその側を動かさなかった。
type Outcome = Option<thread::Result<Result<(), Cancelled>>>;

/// 左右を `parallel` で並行して最後まで解析する。借りずに、側ごとに `jobs` の同じ位置のもので進めて
/// 結果を渡す。
fn split(
    lanes: &mut [Lane; 2],
    jobs: &[Job<'_>; 2],
    parallel: &dyn Parallel,
    emit: &mut (dyn FnMut(HighlightResult) + Send),
) -> Result<(), Cancelled> {
    let emit = Mutex::new(emit);
    let [original, modified] = lanes;
    let lanes = [Mutex::new(original), Mutex::new(modified)];
    let outcomes: [Mutex<Outcome>; 2] = Default::default();
    let work = |index: usize| {
        // panic は C の関数（dispatch_apply）をまたがせず、ここで捕まえてジョブのスレッドで投げ直す。
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut lane = lock(&lanes[index]);
            let job = &jobs[index];
            while !lane.document.is_complete() {
                lane.advance(None, job)?;
                lane.send(SIDES[index], job, &mut **lock(&emit));
            }
            Ok(())
        }));
        *lock(&outcomes[index]) = Some(outcome);
    };
    parallel.join(&|| work(0), &|| work(1));
    let mut result = Ok(());
    for outcome in outcomes {
        match outcome.into_inner().unwrap_or_else(PoisonError::into_inner) {
            Some(Ok(done)) => result = result.and(done),
            Some(Err(payload)) => panic::resume_unwind(payload),
            None => panic!("並行して動かす口が、片側の解析を動かさなかった"),
        }
    }
    result
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // panic は catch_unwind で捕まえて投げ直すので、毒が残っていても中身は使わずに終わる。
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const fn slot(side: Side) -> usize {
    match side {
        Side::Original => 0,
        Side::Modified => 1,
    }
}
