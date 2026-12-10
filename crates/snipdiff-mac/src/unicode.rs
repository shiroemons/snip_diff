//! 不可視・紛らわしい文字の検出の組み込みと、枠の描画（設計書 5 章の前景、8 章）。
//!
//! - 検出は、打鍵ごとにメインスレッドで全文を調べない（日本語 2 万行で 1 回 7.8ms）。差分より優先度の
//!   低い直列の dispatch キュー（`QOS_CLASS_UTILITY`）で core の `UnicodeScan` を作り、メインキューに渡す。
//!   入力は最新だけを持つ枠に入れ、テキストも設定も変わっていない側（同じ `Arc`）は調べ直さない。
//! - 結果はその版の位置で持ち、表示中のテキストとの違いはハイライトの色と同じく編集の窓で対応させる
//!   （core の `PaneMarks`）。
//! - 枠はテキストビューが文字を描いた後に、描き直す範囲に掛かる分だけ描く（`SnipTextView` の `drawRect:`）。
//!   色は Monaco の `editorUnicodeHighlight.border`（既定は `editorWarning.foreground`）で、太さ 1px。

#[cfg(feature = "e2e-driver")]
use std::cell::Cell;
use std::cell::{OnceCell, RefCell};
use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dispatch2::{
    DispatchQoS, DispatchQueue, DispatchQueueAttr, DispatchRetained, GlobalQueueIdentifier,
};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSBezierPath, NSBox, NSBoxType, NSColor, NSFont, NSLayoutManager, NSPanel,
    NSPopUpMenuWindowLevel, NSTextContainer, NSTextField, NSTextView, NSTitlePosition, NSView,
};
use objc2_foundation::{
    MainThreadMarker, NSAttributedString, NSMutableAttributedString, NSPoint, NSRange, NSRect,
    NSSize, NSString,
};
use snipdiff_core::engine::JobPanic;
use snipdiff_core::session::UnicodeHighlight;
use snipdiff_core::unicode::{Description, Mark, PaneMarks, UnicodeScan, describe_at};
use snipdiff_core::view::Side;

use crate::colors::Rgba;
use crate::ffi;
use crate::ffi::text_view::SnipTextView;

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
    let path = NSBezierPath::bezierPath();
    for mark in found {
        if let Some(frame) = char_frame(view, layout, container, mark.range) {
            // 線の中心を画素の内側に置き、太さ 1px の線が隣の画素ににじまないようにする。
            path.appendBezierPathWithRect(inset(frame, 0.5));
        }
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

/// 文字の範囲を囲む枠（ビューの座標）。枠の描画と、ポインタが文字の上にあるかの判定と、浮き窓の位置に
/// 使う。グリフがなければ `None`。
pub(crate) fn char_frame(
    view: &NSTextView,
    layout: &NSLayoutManager,
    container: &NSTextContainer,
    chars: Range<usize>,
) -> Option<NSRect> {
    let font = view.font()?;
    let glyphs =
        ffi::diff_layout::glyph_range_for_chars(layout, NSRange::new(chars.start, chars.len()));
    if glyphs.length == 0 {
        return None;
    }
    let origin = view.textContainerOrigin();
    let bounds = layout.boundingRectForGlyphRange_inTextContainer(glyphs, container);
    // 縦は文字の高さ（ベースラインからアセンダーとディセンダーまで）。行の矩形は、差分ペインでは
    // すき間の段の高さを含むことがあるので使わない。
    let fragment = ffi::diff_layout::line_fragment_rect(layout, glyphs.location);
    let baseline = fragment.origin.y + layout.locationForGlyphAtIndex(glyphs.location).y;
    let width = bounds.size.width.max(MIN_FRAME_WIDTH);
    Some(NSRect::new(
        NSPoint::new(
            origin.x + bounds.origin.x - (width - bounds.size.width) / 2.0,
            origin.y + baseline - font.ascender(),
        ),
        NSSize::new(width, font.ascender() - font.descender()),
    ))
}

/// 表示中のテキストの位置 `offset` の文字の範囲と説明（core の `describe_at`）。全文を写さず、前後の
/// 数文字だけを読む（ポインタが動くたびに呼ぶため）。
fn describe_char(view: &SnipTextView, offset: usize) -> Option<(Range<usize>, Description)> {
    let string = view.string();
    let length = string.length();
    if offset >= length {
        return None;
    }
    // サロゲートペアの前後の半分を含める。
    let base = offset.saturating_sub(1);
    let end = (offset + 2).min(length);
    let units = ffi::appkit::copy_utf16_range(&string, NSRange::new(base, end - base));
    let mark = view.unicode_mark_at(offset).map(|mark| Mark {
        range: mark.range.start - base..mark.range.end - base,
        ..mark
    });
    describe_at(&units, offset - base, mark.as_ref())
        .map(|(range, description)| (range.start + base..range.end + base, description))
}

/// ポインタがビューの `point`（ビューの座標）に来た。説明のある文字の上なら浮き窓を出し、そうでなければ
/// 閉じる。
pub(crate) fn pointer_moved(view: &SnipTextView, point: NSPoint) {
    let found = view
        .with_layout(|layout, container| {
            let origin = view.textContainerOrigin();
            let count = layout.numberOfGlyphs();
            if count == 0 {
                return None;
            }
            let glyph = layout.glyphIndexForPoint_inTextContainer(
                NSPoint::new(point.x - origin.x, point.y - origin.y),
                container,
            );
            // 最も近いグリフと、その前後を調べる。ゼロ幅の文字は隣の文字と同じ位置にあり、最も近いグリフに
            // 選ばれないことがある。
            [glyph, glyph.saturating_sub(1), glyph + 1]
                .into_iter()
                .filter(|&glyph| glyph < count)
                .find_map(|glyph| {
                    let (range, description) =
                        describe_char(view, layout.characterIndexForGlyphAtIndex(glyph))?;
                    let frame = char_frame(view, layout, container, range.clone())?;
                    contains(widen(frame, HIT_SLOP), point).then_some((range, description, frame))
                })
        })
        .flatten();
    match found {
        Some((range, description, frame)) => show_description(view, range, &description, frame),
        None => hide_description(),
    }
}

/// カーソル位置の文字の説明を浮き窓に出し、VoiceOver に読ませる。カーソルの後ろの文字に説明がなければ、
/// 前の文字を見る（説明のある文字を打った直後や、ゼロ幅の文字の後ろにカーソルがあるとき）。
pub(crate) fn describe_caret(view: &SnipTextView) {
    let location = view.selectedRange().location;
    let found = describe_char(view, location).or_else(|| {
        location
            .checked_sub(1)
            .and_then(|before| describe_char(view, before))
    });
    let text = if let Some((range, description)) = found {
        let frame = view
            .with_layout(|layout, container| char_frame(view, layout, container, range.clone()))
            .flatten();
        if let Some(frame) = frame {
            show_description(view, range, &description, frame);
        }
        description.plain_text()
    } else {
        hide_description();
        NO_DESCRIPTION.to_owned()
    };
    if let Some(window) = view.window() {
        ffi::appkit::announce(&window, &text);
    }
    #[cfg(feature = "e2e-driver")]
    LAST_ANNOUNCEMENT.set(Some(text));
}

/// カーソル位置に説明のある文字がないときの読み上げ。
pub(crate) const NO_DESCRIPTION: &str = "カーソル位置の文字に説明はありません";

/// ポインタが文字の上にあるとみなす、枠の左右の余裕（pt）。ゼロ幅の文字の枠は 2pt しかない。
const HIT_SLOP: f64 = 2.0;
/// 浮き窓の本文の最大の幅（pt）。
const PANEL_MAX_WIDTH: f64 = 420.0;
/// 浮き窓の縁から本文までの余白（pt）。
const PANEL_PADDING: f64 = 8.0;
/// 文字と浮き窓の間（pt）。
const PANEL_GAP: f64 = 4.0;

/// 文字の説明の浮き窓（設計書 8 章）。非アクティブのパネルにし、キーボードの入力を奪わず、ポインタも
/// 素通しする（浮き窓の上にポインタが乗って、下の文字の判定が途切れないように）。アプリに 1 つだけ持つ。
struct DescriptionPanel {
    panel: Retained<NSPanel>,
    frame: Retained<NSBox>,
    label: Retained<NSTextField>,
    /// 出している文字（ビューの番地と範囲）。同じ文字の上でポインタが動いても作り直さない。
    shown: RefCell<Option<(usize, Range<usize>)>>,
}

impl DescriptionPanel {
    fn new(mtm: MainThreadMarker) -> Self {
        let panel = ffi::appkit::new_floating_panel(mtm);
        panel.setFloatingPanel(true);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(true);
        panel.setIgnoresMouseEvents(true);
        panel.setHasShadow(true);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setLevel(NSPopUpMenuWindowLevel);
        let frame = NSBox::new(mtm);
        frame.setBoxType(NSBoxType::Custom);
        frame.setTitlePosition(NSTitlePosition::NoTitle);
        frame.setCornerRadius(6.0);
        frame.setBorderWidth(1.0);
        frame.setBorderColor(&NSColor::separatorColor());
        frame.setFillColor(&NSColor::windowBackgroundColor());
        frame.setContentViewMargins(NSSize::new(PANEL_PADDING, PANEL_PADDING));
        let label = NSTextField::wrappingLabelWithString(&NSString::new(), mtm);
        label.setSelectable(false);
        label.setPreferredMaxLayoutWidth(PANEL_MAX_WIDTH);
        frame.setContentView(Some(&label));
        panel.setContentView(Some(&frame));
        cfg_select! {
            feature = "e2e-driver" => { crate::e2e::hide_window_if_requested(&panel); }
            _ => {}
        }
        Self {
            panel,
            frame,
            label,
            shown: RefCell::new(None),
        }
    }

    fn show(
        &self,
        view: &NSView,
        key: (usize, Range<usize>),
        text: &NSAttributedString,
        anchor: NSRect,
    ) {
        if self.shown.borrow().as_ref() == Some(&key) && self.panel.isVisible() {
            return;
        }
        let Some(window) = view.window() else {
            return;
        };
        self.label.setAttributedStringValue(text);
        let size = self.label.cell().map_or(NSSize::ZERO, |cell| {
            cell.cellSizeForBounds(NSRect::new(
                NSPoint::ZERO,
                NSSize::new(PANEL_MAX_WIDTH, f64::MAX),
            ))
        });
        self.frame
            .setFrameFromContentFrame(NSRect::new(NSPoint::ZERO, size));
        let content = self.frame.frame().size;
        self.frame.setFrameOrigin(NSPoint::ZERO);
        self.panel.setContentSize(content);
        // 文字の下に出す。画面の下にはみ出すなら上に出し、左右は画面の見える範囲に収める。
        let anchor = window.convertRectToScreen(view.convertRect_toView(anchor, None));
        let visible = window
            .screen()
            .map_or(anchor, |screen| screen.visibleFrame());
        let below = anchor.origin.y - PANEL_GAP - content.height;
        let y = if below >= visible.origin.y {
            below
        } else {
            anchor.origin.y + anchor.size.height + PANEL_GAP
        };
        let x = anchor
            .origin
            .x
            .min(visible.origin.x + visible.size.width - content.width)
            .max(visible.origin.x);
        self.panel.setFrameOrigin(NSPoint::new(x, y));
        self.panel.orderFront(None);
        self.shown.replace(Some(key));
    }

    fn hide(&self) {
        if self.shown.take().is_some() || self.panel.isVisible() {
            self.panel.orderOut(None);
        }
    }
}

thread_local! {
    /// 説明の浮き窓。初めて出すときに作る（メインスレッドだけで使う）。
    static PANEL: OnceCell<DescriptionPanel> = const { OnceCell::new() };
}

#[cfg(feature = "e2e-driver")]
thread_local! {
    /// 最後に VoiceOver に読ませた文。
    static LAST_ANNOUNCEMENT: Cell<Option<String>> = const { Cell::new(None) };
}

fn show_description(
    view: &SnipTextView,
    range: Range<usize>,
    description: &Description,
    anchor: NSRect,
) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let key = (std::ptr::from_ref(view).addr(), range);
    let text = description_text(description);
    PANEL.with(|panel| {
        panel
            .get_or_init(|| DescriptionPanel::new(mtm))
            .show(view, key, &text, anchor);
    });
}

/// 説明の浮き窓を閉じる。出していなければ何もしない。
pub(crate) fn hide_description() {
    PANEL.with(|panel| {
        if let Some(panel) = panel.get() {
            panel.hide();
        }
    });
}

/// 浮き窓の本文。現行のツールチップと同じ順と見出し（種類・名前・説明・節）で、見出しを太字にする。
fn description_text(description: &Description) -> Retained<NSAttributedString> {
    let size = NSFont::smallSystemFontSize();
    let color = NSColor::labelColor();
    let bold = ffi::appkit::font_attributes(&NSFont::boldSystemFontOfSize(size), &color);
    let regular = ffi::appkit::font_attributes(&NSFont::systemFontOfSize(size), &color);
    let code = ffi::appkit::font_attributes(&ffi::appkit::monospaced_font(size), &color);
    let text = NSMutableAttributedString::new();
    let push = |part: &str, attributes| {
        let units: Vec<u16> = part.encode_utf16().collect();
        text.appendAttributedString(&ffi::appkit::attributed_string(&units, attributes));
    };
    // 説明の本文の `…` は、現行のツールチップ（Markdown）と同じく、記号を出さずに等幅で出す。
    let push_body = |body: &str| {
        for (index, part) in body.split('`').enumerate() {
            push(part, if index % 2 == 1 { &code } else { &regular });
        }
    };
    push(&format!("⚠️ {}\n\n", description.category.label()), &bold);
    push(&format!("{}\n\n", description.name), &bold);
    push_body(&description.description);
    for section in description.sections() {
        push(&format!("\n\n{}\n", section.heading), &bold);
        push_body(&section.body);
    }
    text.into_super()
}

/// 出している浮き窓の本文と、最後に VoiceOver に読ませた文。
#[cfg(feature = "e2e-driver")]
pub(crate) fn shown_description() -> (Option<String>, Option<String>) {
    let panel = PANEL.with(|panel| {
        panel
            .get()
            .filter(|panel| panel.panel.isVisible())
            .map(|panel| panel.label.stringValue().to_string())
    });
    let announced = LAST_ANNOUNCEMENT.take();
    LAST_ANNOUNCEMENT.set(announced.clone());
    (panel, announced)
}

fn widen(rect: NSRect, by: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.origin.x - by, rect.origin.y),
        NSSize::new(rect.size.width + by + by, rect.size.height),
    )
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

/// `rect` が `point` を含むか（左と下の辺を含み、右と上の辺を含まない）。
fn contains(rect: NSRect, point: NSPoint) -> bool {
    (rect.origin.x..rect.origin.x + rect.size.width).contains(&point.x)
        && (rect.origin.y..rect.origin.y + rect.size.height).contains(&point.y)
}
