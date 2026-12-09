//! ハイライトのワーカーで動かすジョブ（設計書 7 章）。
//!
//! 左右の入力の解析状態をジョブの間で持ち続け、入力が変わるたびに変わった行から解析し直す。
//! 表示範囲を先に仮に塗り、残りを先頭から左右交互に少しずつ進めて、そのたびに結果を渡す。
//! 左右で同じ内容の行が続く範囲は、先に解析した側の結果を借りる。差分ツールの左右はほとんど同じ
//! 内容なので、借りれば全行の解析は片側分に近づく。

use std::ops::Range;
use std::sync::Arc;

use syntect::parsing::{SyntaxReference, SyntaxSet};

use super::align::{self, Run};
use super::document::{Document, LineTokens, Peer, Tokenizer};
use super::styles::{StyleResolver, StyleTable, Themes};
use super::{Language, theme_vs};
use crate::diff::Timeout;
use crate::engine::Cancelled;
use crate::text::LineIndex;
use crate::view::Side;

/// 先頭からの解析を 1 回に進める行数。2 万行の JS で 1 行あたり約 0.14ms なので、1 回は数十 ms。
/// 結果を渡す回数（受け取る側の作業）と、色が付くまでの待ちの釣り合いで決める。
const ADVANCE_LINES: u32 = 256;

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
    /// 結果の ID から文字色の組を引く表。
    pub styles: Arc<StyleTable>,
    /// 全行を先頭から正確に解析し終えたか（`false` なら仮の色や未解析の行がある）。
    pub complete: bool,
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
    themes: Themes,
}

impl Grammar {
    fn load() -> Self {
        Self {
            syntaxes: load_syntaxes(),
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
    documents: [Document; 2],
    resolver: StyleResolver,
    /// 最後に渡した結果の版（`Document::revision`）。
    sent: [Option<u64>; 2],
    alignment: Option<Alignment>,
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
    /// 済むので、借りなくても解析はすぐ終わる。
    fn current<'a>(slot: &'a mut Option<Self>, documents: &[Document; 2]) -> Option<&'a [Run]> {
        let versions = documents.each_ref().map(Document::text_version);
        let stale = slot
            .as_ref()
            .is_none_or(|alignment| alignment.versions != versions);
        if stale
            && documents
                .iter()
                .any(|document| document.backlog() > ADVANCE_LINES)
        {
            let [original, modified] = documents.each_ref().map(Document::line_texts);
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
#[derive(Debug, Default)]
pub struct Session {
    grammar: Option<Grammar>,
    active: Option<Active>,
}

impl Session {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 入力を反映して、全行を解析し終えるか取り消されるまで解析を進める。結果は変わるたびに `emit` に渡す。
    ///
    /// # Errors
    ///
    /// 新しい入力が来て `cancel` が無効になったら、行の切れ目で止めて `Cancelled` を返す。
    /// 解析状態は残るので、次の入力で続きから進める。
    pub fn run(
        &mut self,
        request: HighlightRequest,
        cancel: &dyn Timeout,
        emit: &mut dyn FnMut(HighlightResult),
    ) -> Result<(), Cancelled> {
        let Some(language) = request.language else {
            self.active = None;
            return Ok(());
        };
        let grammar = self.grammar.get_or_insert_with(Grammar::load);
        let texts = [request.original, request.modified];
        match &mut self.active {
            Some(active) if active.language == language => {
                for (document, text) in active.documents.iter_mut().zip(texts) {
                    document.set_text(text);
                }
            }
            _ => {
                let syntax = grammar.syntax(language);
                self.active = Some(Active {
                    language,
                    documents: texts.map(|text| Document::new(text, syntax)),
                    resolver: StyleResolver::new(grammar.themes.defaults()),
                    sent: [None; 2],
                    alignment: None,
                });
            }
        }
        let Some(Active {
            language,
            documents,
            resolver,
            sent,
            alignment,
        }) = &mut self.active
        else {
            return Ok(());
        };

        let highlighters = grammar.themes.highlighters();
        let mut tokenizer = Tokenizer {
            syntaxes: &grammar.syntaxes,
            highlighters: &highlighters,
            resolver,
            #[cfg(test)]
            tokenized: 0,
        };
        let mut send = |documents: &[Document; 2], styles: &Arc<StyleTable>, side: Side| {
            let document = &documents[slot(side)];
            let revision = Some(document.revision());
            if sent[slot(side)] != revision {
                sent[slot(side)] = revision;
                emit(HighlightResult {
                    side,
                    language: *language,
                    text: Arc::clone(document.text()),
                    index: Arc::clone(document.index()),
                    lines: document.lines(),
                    styles: Arc::clone(styles),
                    complete: document.is_complete(),
                });
            }
        };
        for (document, visible) in documents.iter_mut().zip(&request.visible) {
            for chars in visible {
                let lines = document.lines_of(chars);
                document.paint_provisional(&mut tokenizer, lines, cancel)?;
            }
        }
        for side in [Side::Original, Side::Modified] {
            send(documents, &tokenizer.resolver.table(), side);
        }
        let runs = Alignment::current(alignment, documents);
        loop {
            let mut advanced = false;
            for side in [Side::Original, Side::Modified] {
                let [original, modified] = &mut *documents;
                let (document, other) = match side {
                    Side::Original => (original, &*modified),
                    Side::Modified => (modified, &*original),
                };
                if document.is_complete() {
                    continue;
                }
                // 左右交互に進めるので、先に進んだ側の結果を、遅れている側が借りる。
                let peer = runs.map(|runs| Peer {
                    document: other,
                    runs,
                    slot: slot(side),
                });
                document.advance(&mut tokenizer, ADVANCE_LINES, peer, cancel)?;
                advanced = true;
                send(documents, &tokenizer.resolver.table(), side);
            }
            if !advanced {
                return Ok(());
            }
        }
    }
}

const fn slot(side: Side) -> usize {
    match side {
        Side::Original => 0,
        Side::Modified => 1,
    }
}
