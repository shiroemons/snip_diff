//! シンタックスハイライトの組み込み（設計書 7 章）。
//!
//! - 解析は core の `highlight::Session` を、差分より優先度の低い直列の dispatch キュー（的は
//!   `QOS_CLASS_UTILITY` の global queue）で動かす。入力は最新だけを持つ枠に入れ、新しい入力が来たら
//!   `CancelToken` で前の解析を行の切れ目で止める。解析状態は `Session` に残るので、続きから進む。
//! - 色は `NSTextStorage` に属性として付けない。描く直前に `NSLayoutManager` のデリゲート
//!   （`layoutManager:shouldUseTemporaryAttributes:...`）が、描く文字の色を `Painter` から引いて返す。
//!   属性のためのメモリも、全文に属性を付ける間のメインスレッドの停止もなく、結果が届いたときは
//!   色が変わった表示範囲を描き直すだけで済む（設計書 7 章の「全文か表示範囲か」の測定の代わり）。

use std::cell::RefCell;
use std::panic::{self, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dispatch2::{
    DispatchQoS, DispatchQueue, DispatchQueueAttr, DispatchRetained, GlobalQueueIdentifier,
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSAttributedStringKey, NSDictionary};
use snipdiff_core::engine::{CancelToken, Generation, JobPanic};
use snipdiff_core::highlight::{
    HighlightRequest, HighlightResult, PaneStyles, Parallel, Rgb, Session, StyleId, StylePair,
    StyleTable, Work,
};

use crate::colors::Rgba;
use crate::ffi;

/// 属性の辞書（文字色だけ）。
pub(crate) type Attributes = Retained<NSDictionary<NSAttributedStringKey, AnyObject>>;

/// ハイライトの解析を動かすワーカー。
#[derive(Debug)]
pub(crate) struct HighlightWorker {
    shared: Arc<Shared>,
    queue: DispatchRetained<DispatchQueue>,
}

struct Shared {
    /// 最後に受け付けた入力の世代。解析中のジョブはこれが変わったら止まる。
    latest: AtomicU64,
    /// 最新の入力だけを持つ枠。
    slot: Mutex<Option<(Generation, HighlightRequest)>>,
    /// キューは直列なので同時には使われないが、スレッドをまたいで持つため Mutex に入れる。
    session: Mutex<Session>,
    /// 結果を渡す口。ハイライトのキューのスレッドか、左右を並行して解析しているときは GCD の
    /// 作業スレッドから（同時には 1 つずつ）呼ばれる。
    deliver: fn(HighlightResult),
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("latest", &self.latest)
            .finish_non_exhaustive()
    }
}

impl HighlightWorker {
    /// `deliver` は結果が変わるたびに、ハイライトのキューのスレッドか GCD の作業スレッドから呼ばれる。
    /// どのスレッドから呼ばれてもよい作りにする（メインキューへ渡すだけにする）。
    pub(crate) fn new(deliver: fn(HighlightResult)) -> Self {
        // 直列のキューにする。global queue をそのまま使うと並列なので、世代の違う解析が同時に走り、
        // 解析状態を取り合う。Background にすると Apple Silicon では効率コアだけで動き、全文の
        // 予算を外しやすいので Utility にする（設計書 7 章）。
        // GCD のスレッドのスタックは 512 KiB（core の WORKER_STACK_SIZE）。syntect の解析と fancy-regex
        // の照合は再帰しない（照合の後戻りはヒープのスタックで持つ）。正規表現のコンパイルは入れ子の
        // 深さだけ再帰するので、対応する言語の構文の正規表現をこの大きさのスタックで全部コンパイルし、
        // 解析するテストを core に置いている。
        let target = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
            DispatchQoS::Utility,
        ));
        let queue = DispatchQueue::new_with_target(
            "com.shiroemons.snipdiff.highlight",
            DispatchQueueAttr::SERIAL,
            Some(&target),
        );
        Self {
            shared: Arc::new(Shared {
                latest: AtomicU64::new(0),
                slot: Mutex::new(None),
                session: Mutex::new(Session::new(UtilityQueue)),
                deliver,
            }),
            queue,
        }
    }

    /// 入力を枠に入れ、解析中のジョブを止める。前の入力がまだ枠に残っていれば捨てる。
    pub(crate) fn submit(&self, request: HighlightRequest) {
        {
            let mut slot = lock(&self.shared.slot);
            let generation = Generation(self.shared.latest.load(Ordering::Relaxed) + 1);
            // 枠の入れ替えは Mutex で守り、世代の番号は止める合図にだけ使うので、Relaxed で足りる。
            self.shared.latest.store(generation.0, Ordering::Relaxed);
            *slot = Some((generation, request));
        }
        let shared = Arc::clone(&self.shared);
        // 入力ごとに 1 つ積む。前の入力の分のブロックは、枠が空なら何もせずに終わる。
        self.queue.exec_async(move || run(&shared));
    }
}

/// ハイライトのキューで動く。枠の入力を取り出して、取り消されるか解析し終えるまで進める。
fn run(shared: &Shared) {
    let Some((generation, request)) = lock(&shared.slot).take() else {
        return;
    };
    let mut session = lock(&shared.session);
    let token = CancelToken::new(&shared.latest, generation);
    let deliver = shared.deliver;
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        session.run(request, &token, &mut |result| deliver(result))
    }));
    // 取り消し（Err(Cancelled)）は、次の入力のブロックが続きから進めるので何もしない。
    if let Err(payload) = outcome {
        // 解析状態が中途半端かもしれないので捨て、次の入力で作り直す。
        *session = Session::new(UtilityQueue);
        crate::diag::log!(
            "ハイライトの解析で panic が起きた（世代 {}）: {}",
            generation.0,
            JobPanic::from_payload(payload.as_ref())
        );
    }
}

/// 借りられる行が少ないとき（全面置換など）に、左右の解析を `QOS_CLASS_UTILITY` の global queue で
/// 並行して動かす。ハイライトのキューと同じ優先度で、差分の計算より低い。
#[derive(Debug)]
struct UtilityQueue;

impl Parallel for UtilityQueue {
    fn join(&self, original: Work<'_>, modified: Work<'_>) {
        ffi::apply::join_on_utility_queue(original, modified);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // panic はジョブの中で捕まえるので毒は残らないが、残っていても中身はそのまま使える。
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 結果の ID ごとの属性の辞書。ID は解析しながら振られて増えるだけなので、表の先頭から作り足す。
#[derive(Debug, Default)]
pub(crate) struct StyleColors {
    /// 添字が ID。言語を替えると同じ ID に別の組が振られるので、組も持って確かめる。
    attributes: RefCell<Vec<(StylePair, Attributes)>>,
}

impl StyleColors {
    /// 表の色の辞書を作り足す。結果が届いたときに呼び、描画の途中では作らない。
    pub(crate) fn update(&self, table: &StyleTable) {
        let mut attributes = self.attributes.borrow_mut();
        for slot in 0..table.len() {
            let Some(pair) = u16::try_from(slot)
                .ok()
                .and_then(|id| table.pair(StyleId(id)))
            else {
                break;
            };
            match attributes.get(slot) {
                Some((cached, _)) if *cached == pair => {}
                _ => {
                    let color = ffi::color::dynamic_color(rgba(pair.light), rgba(pair.dark));
                    let entry = (pair, ffi::appkit::foreground_attributes(&color));
                    if slot < attributes.len() {
                        attributes[slot] = entry;
                    } else {
                        attributes.push(entry);
                    }
                }
            }
        }
    }

    /// ID の属性の辞書。既定の色（属性を足さない）か、まだ作っていない ID なら `None`。
    fn get(&self, id: StyleId) -> Option<Attributes> {
        if id.is_default() {
            return None;
        }
        self.attributes
            .borrow()
            .get(usize::from(id.0))
            .map(|(_, attributes)| attributes.clone())
    }
}

const fn rgba(color: Rgb) -> Rgba {
    Rgba {
        red: color.red,
        green: color.green,
        blue: color.blue,
        alpha: u8::MAX,
    }
}

/// ペイン 1 枚の色の引き当て。描画のデリゲートとウィンドウが共有する。
#[derive(Debug)]
pub(crate) struct Painter {
    styles: RefCell<Option<PaneStyles>>,
    colors: Rc<StyleColors>,
}

impl Painter {
    pub(crate) fn new(colors: Rc<StyleColors>) -> Self {
        Self {
            styles: RefCell::new(None),
            colors,
        }
    }

    /// 表示中のテキストの `offset` の文字に足す属性と、同じ属性が続く範囲の終わり（含まない）。
    /// 足す属性がない（既定の色か、ハイライトしていない）なら `None`。
    pub(crate) fn attributes_at(&self, offset: usize) -> (Option<Attributes>, usize) {
        let run = self
            .styles
            .borrow()
            .as_ref()
            .map(|styles| styles.run_at(offset));
        match run {
            Some((style, end)) => (self.colors.get(style), end),
            None => (None, usize::MAX),
        }
    }

    /// 今の色。
    pub(crate) fn styles(&self) -> Option<PaneStyles> {
        self.styles.borrow().clone()
    }

    /// 色を差し替え、前の色を返す。
    pub(crate) fn replace(&self, styles: Option<PaneStyles>) -> Option<PaneStyles> {
        self.styles.replace(styles)
    }

    /// 表示中のテキストに編集が 1 つ加わった（`EditWindow::record` と同じ引数）。
    pub(crate) fn record_edit(&self, at: usize, removed: usize, inserted: usize) {
        if let Some(styles) = self.styles.borrow_mut().as_mut() {
            styles.record(at, removed, inserted);
        }
    }
}
