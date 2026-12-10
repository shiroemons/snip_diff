//! 不可視・紛らわしい文字の検出の組み込みと、枠の描画（設計書 5 章の前景、8 章）。
//!
//! - 検出は、打鍵ごとにメインスレッドで全文を調べない（日本語 2 万行で 1 回 7.8ms）。差分より優先度の
//!   低い直列の dispatch キュー（`QOS_CLASS_UTILITY`）で core の `UnicodeScan` を作り、メインキューに渡す。
//!   入力は最新だけを持つ枠に入れ、テキストも設定も変わっていない側（同じ `Arc`）は調べ直さない。
//! - 結果はその版の位置で持ち、表示中のテキストとの違いはハイライトの色と同じく編集の窓で対応させる
//!   （core の `PaneMarks`）。
//! - 枠はテキストビューが文字を描いた後に、描き直す範囲に掛かる分だけ描く（`SnipTextView` の `drawRect:`）。
//!   色は Monaco の `editorUnicodeHighlight.border`（既定は `editorWarning.foreground`）で、太さ 1px。

use std::cell::OnceCell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dispatch2::{
    DispatchQoS, DispatchQueue, DispatchQueueAttr, DispatchRetained, GlobalQueueIdentifier,
};
use objc2::rc::Retained;
use objc2_app_kit::{NSBezierPath, NSColor, NSLayoutManager, NSTextContainer, NSTextView};
use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize};
use snipdiff_core::engine::JobPanic;
use snipdiff_core::session::UnicodeHighlight;
use snipdiff_core::unicode::{PaneMarks, UnicodeScan};
use snipdiff_core::view::Side;

use crate::colors::Rgba;
use crate::ffi;

const SIDES: [Side; 2] = [Side::Original, Side::Modified];

/// 枠の最小の幅（pt）。ゼロ幅の文字も、Monaco の枠（左右 1px の線）と同じく見えるようにする。
const MIN_FRAME_WIDTH: f64 = 2.0;

/// 検出のワーカーへの入力。
#[derive(Clone, Debug)]
pub(crate) struct UnicodeRequest {
    /// 左右のテキスト（LF に正規化したもの）。
    pub(crate) texts: [Arc<[u16]>; 2],
    pub(crate) options: UnicodeHighlight,
}

/// 検出を動かすワーカー。
#[derive(Debug)]
pub(crate) struct UnicodeWorker {
    shared: Arc<Shared>,
    queue: DispatchRetained<DispatchQueue>,
}

/// 調べたテキストの版と、使った設定。
type Scanned = (Arc<[u16]>, UnicodeHighlight);

struct Shared {
    /// 最新の入力だけを持つ枠。
    slot: Mutex<Option<UnicodeRequest>>,
    /// 最後に調べた左右の版と設定。同じなら調べ直さない。
    scanned: Mutex<[Option<Scanned>; 2]>,
    /// 結果を渡す口。検出のキューのスレッドから呼ばれる。
    deliver: fn(UnicodeScan),
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared").finish_non_exhaustive()
    }
}

impl UnicodeWorker {
    /// `deliver` は検出のキューのスレッドから呼ばれる（メインキューへ渡すだけにする）。
    pub(crate) fn new(deliver: fn(UnicodeScan)) -> Self {
        // 直列にして、左右の結果と「最後に調べた版」の更新を順に進める。優先度はハイライトと同じ。
        let target = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
            DispatchQoS::Utility,
        ));
        let queue = DispatchQueue::new_with_target(
            "com.shiroemons.snipdiff.unicode",
            DispatchQueueAttr::SERIAL,
            Some(&target),
        );
        Self {
            shared: Arc::new(Shared {
                slot: Mutex::new(None),
                scanned: Mutex::new([None, None]),
                deliver,
            }),
            queue,
        }
    }

    /// 入力を枠に入れる。前の入力がまだ枠に残っていれば捨てる。
    pub(crate) fn submit(&self, request: UnicodeRequest) {
        *lock(&self.shared.slot) = Some(request);
        let shared = Arc::clone(&self.shared);
        // 入力ごとに 1 つ積む。前の入力の分のブロックは、枠が空なら何もせずに終わる。
        self.queue.exec_async(move || run(&shared));
    }
}

/// 検出のキューで動く。変わった側だけを調べて渡す。
fn run(shared: &Shared) {
    let Some(UnicodeRequest { texts, options }) = lock(&shared.slot).take() else {
        return;
    };
    let mut scanned = lock(&shared.scanned);
    for ((side, text), last) in SIDES.into_iter().zip(texts).zip(scanned.iter_mut()) {
        if last
            .as_ref()
            .is_some_and(|(text_scanned, options_scanned)| {
                Arc::ptr_eq(text_scanned, &text) && *options_scanned == options
            })
        {
            continue;
        }
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            UnicodeScan::new(side, Arc::clone(&text), options)
        }));
        match outcome {
            Ok(scan) => {
                *last = Some((text, options));
                (shared.deliver)(scan);
            }
            Err(payload) => {
                // 枠が出ないだけなので、次の入力で調べ直す。
                *last = None;
                crate::diag::log!(
                    "Unicode の検出で panic が起きた: {}",
                    JobPanic::from_payload(payload.as_ref())
                );
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // panic はジョブの中で捕まえるので毒は残らないが、残っていても中身はそのまま使える。
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    /// 枠の色。外観に追従する `NSColor` を初めて描くときに 1 回だけ作る（メインスレッドだけで使う）。
    static FRAME_COLOR: OnceCell<Retained<NSColor>> = const { OnceCell::new() };
}

/// テキストビューが文字を描いた後に、`dirty` に掛かる文字の枠を描く。`layout` と `container` はビューの
/// もの。
pub(crate) fn draw_marks(
    view: &NSTextView,
    layout: &NSLayoutManager,
    container: &NSTextContainer,
    marks: &PaneMarks,
    dirty: NSRect,
) {
    let origin = view.textContainerOrigin();
    let rect = NSRect::new(
        NSPoint::new(dirty.origin.x - origin.x, dirty.origin.y - origin.y),
        dirty.size,
    );
    // まだレイアウトしていない所は描かれないので、レイアウトを足さずに引く。
    let glyphs =
        layout.glyphRangeForBoundingRectWithoutAdditionalLayout_inTextContainer(rect, container);
    let chars = ffi::diff_layout::char_range_for_glyphs(layout, glyphs);
    let found = marks.in_range(chars.location..chars.end());
    if found.is_empty() {
        return;
    }
    let Some(font) = view.font() else {
        return;
    };
    let (ascender, descender) = (font.ascender(), font.descender());
    let path = NSBezierPath::bezierPath();
    for mark in found {
        let glyphs = ffi::diff_layout::glyph_range_for_chars(
            layout,
            NSRange::new(mark.range.start, mark.range.len()),
        );
        if glyphs.length == 0 {
            continue;
        }
        let bounds = layout.boundingRectForGlyphRange_inTextContainer(glyphs, container);
        // 縦は文字の高さ（ベースラインからアセンダーとディセンダーまで）。行の矩形は、差分ペインでは
        // すき間の段の高さを含むことがあるので使わない。
        let fragment = ffi::diff_layout::line_fragment_rect(layout, glyphs.location);
        let baseline = fragment.origin.y + layout.locationForGlyphAtIndex(glyphs.location).y;
        let width = bounds.size.width.max(MIN_FRAME_WIDTH);
        let frame = NSRect::new(
            NSPoint::new(
                origin.x + bounds.origin.x - (width - bounds.size.width) / 2.0,
                origin.y + baseline - ascender,
            ),
            NSSize::new(width, ascender - descender),
        );
        // 線の中心を画素の内側に置き、太さ 1px の線が隣の画素ににじまないようにする。
        path.appendBezierPathWithRect(inset(frame, 0.5));
    }
    path.setLineWidth(1.0);
    FRAME_COLOR.with(|color| {
        color
            .get_or_init(|| {
                // editorWarning.foreground の既定値（vs と vs-dark）。
                ffi::color::dynamic_color(
                    Rgba {
                        red: 0xBF,
                        green: 0x88,
                        blue: 0x03,
                        alpha: 0xFF,
                    },
                    Rgba {
                        red: 0xCC,
                        green: 0xA7,
                        blue: 0x00,
                        alpha: 0xFF,
                    },
                )
            })
            .setStroke();
    });
    path.stroke();
}

fn inset(rect: NSRect, by: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.origin.x + by, rect.origin.y + by),
        NSSize::new(
            (rect.size.width - by - by).max(0.0),
            (rect.size.height - by - by).max(0.0),
        ),
    )
}
