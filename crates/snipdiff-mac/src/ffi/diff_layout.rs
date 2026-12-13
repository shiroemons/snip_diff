//! 差分ペインの `NSLayoutManager` のサブクラス（設計書 4・5 章）。
//!
//! 行の前のすき間を段落の前後の間隔で入れ、行の背景・文字範囲・すき間の斜線・空白の印を描く。
//! 踏み台だけを置き、中身は `crate::diff_view` に渡す。

use std::cell::{Cell, RefCell};
use std::ptr::{self, NonNull};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSControlCharacterAction, NSLayoutManager, NSLayoutManagerDelegate, NSTextContainer, NSView,
};
use objc2_foundation::{
    MainThreadMarker, NSAttributedStringKey, NSDictionary, NSInteger, NSObject, NSObjectProtocol,
    NSPoint, NSRange, NSRect, NSSize, NSUInteger,
};
use snipdiff_core::view::{ColorRole, DrawOptions, RenderWhitespace};

use super::guarded;
use crate::colors::Palette;
use crate::control_glyphs::ControlStyle;
use crate::diff_view::{self, DrawContext, Geometry, PaneRender};
use crate::highlight::Painter;
use crate::text_style::{LineMetrics, TextStyle};

#[derive(Debug)]
pub(crate) struct DiffLayoutIvars {
    /// 表示中の世代の表示のデータ。世代ごとに `Rc` を丸ごと差し替える。
    render: RefCell<Rc<PaneRender>>,
    palette: Rc<Palette>,
    /// 行の寸法。文字の大きさを変えると差し替える。
    metrics: Cell<LineMetrics>,
    /// 制御文字の記号の描き方。書式を変えると差し替える。
    controls: Cell<ControlStyle>,
    options: Cell<DrawOptions>,
    /// 折りたたみの帯の文字の書式（本文と同じフォントと行の高さで、色だけ帯の色）。
    band: RefCell<Attributes>,
    /// ハイライトの色。描く直前に引く。
    painter: Rc<Painter>,
}

type Attributes = Retained<NSDictionary<NSAttributedStringKey, AnyObject>>;

impl DiffLayoutIvars {
    pub(crate) fn new(
        render: Rc<PaneRender>,
        palette: Rc<Palette>,
        style: &TextStyle,
        render_whitespace: RenderWhitespace,
        painter: Rc<Painter>,
    ) -> Self {
        let band = style.attributes_with_color(palette.color(ColorRole::FoldBand));
        Self {
            render: RefCell::new(render),
            palette,
            metrics: Cell::new(style.metrics),
            controls: Cell::new(style.controls),
            options: Cell::new(DrawOptions {
                render_whitespace,
                tab_size: style.tab_size,
            }),
            band: RefCell::new(band),
            painter,
        }
    }
}

define_class!(
    // SAFETY:
    // - NSLayoutManager はサブクラス化を想定している（描画のメソッドの上書きは Apple の文書の例どおり）。
    // - Drop を実装していない。
    #[unsafe(super(NSLayoutManager, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DiffLayoutIvars]
    #[derive(Debug)]
    pub(crate) struct DiffLayoutManager;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for DiffLayoutManager {}

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSLayoutManagerDelegate for DiffLayoutManager {
        #[unsafe(method(layoutManager:paragraphSpacingBeforeGlyphAtIndex:withProposedLineFragmentRect:))]
        fn spacing_before(
            &self,
            layout: &NSLayoutManager,
            glyph: NSUInteger,
            _rect: NSRect,
        ) -> f64 {
            guarded("paragraphSpacingBeforeGlyphAtIndex", || {
                let rows = self
                    .render()
                    .gap_rows_before(layout.characterIndexForGlyphAtIndex(glyph));
                f64::from(rows) * self.ivars().metrics.get().height
            })
        }

        #[unsafe(method(layoutManager:paragraphSpacingAfterGlyphAtIndex:withProposedLineFragmentRect:))]
        fn spacing_after(
            &self,
            layout: &NSLayoutManager,
            glyph: NSUInteger,
            _rect: NSRect,
        ) -> f64 {
            guarded("paragraphSpacingAfterGlyphAtIndex", || {
                let rows = self
                    .render()
                    .gap_rows_after(layout.characterIndexForGlyphAtIndex(glyph));
                f64::from(rows) * self.ivars().metrics.get().height
            })
        }

        #[unsafe(method_id(layoutManager:shouldUseTemporaryAttributes:forDrawingToScreen:atCharacterIndex:effectiveRange:))]
        fn temporary_attributes(
            &self,
            _layout: &NSLayoutManager,
            attrs: &NSDictionary<NSAttributedStringKey, AnyObject>,
            _to_screen: bool,
            char_index: NSUInteger,
            effective: *mut NSRange,
        ) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
            // 画面に描くときも、画像に描かせるとき（印刷・書き出し）も同じ色にする。
            // SAFETY: AppKit が、null か、この呼び出しの間だけ有効な範囲のポインタを渡す。
            unsafe {
                super::paint::temporary_attributes(
                    &self.ivars().painter,
                    attrs,
                    char_index,
                    effective,
                )
            }
        }

        #[unsafe(method(layoutManager:shouldSetLineFragmentRect:lineFragmentUsedRect:baselineOffset:inTextContainer:forGlyphRange:))]
        fn should_set_line_fragment(
            &self,
            layout: &NSLayoutManager,
            fragment: NonNull<NSRect>,
            used: NonNull<NSRect>,
            baseline: NonNull<f64>,
            _container: &NSTextContainer,
            glyphs: NSRange,
        ) -> bool {
            // 最後の改行の後ろの空の行（extra line fragment）は、グリフがなく代わりのフォントの
            // 影響を受けないので、TextKit の提案のままにする。
            if glyphs.length == 0 {
                false
            } else {
                let metrics = self.ivars().metrics.get();
                // 差分ビューは折り返さないので、行の矩形 1 つが表示行 1 行にあたる。前後の間隔は、
                // 段落の前後の間隔のメソッドと同じすき間の段数から求める。
                let spacing = || {
                    let render = self.render();
                    let first = layout.characterIndexForGlyphAtIndex(glyphs.location);
                    let last = layout.characterIndexForGlyphAtIndex(glyphs.end() - 1);
                    (
                        f64::from(render.gap_rows_before(first)) * metrics.height,
                        f64::from(render.gap_rows_after(last)) * metrics.height,
                    )
                };
                // SAFETY: AppKit が、この呼び出しの間だけ有効で、ほかから参照されない値のポインタを渡す。
                unsafe { super::line_layout::fix_line(metrics, spacing, fragment, used, baseline) }
            }
        }

        #[unsafe(method(layoutManager:shouldUseAction:forControlCharacterAtIndex:))]
        fn control_action(
            &self,
            layout: &NSLayoutManager,
            action: NSControlCharacterAction,
            char_index: NSUInteger,
        ) -> NSControlCharacterAction {
            super::line_layout::control_action(
                layout,
                self.ivars().controls.get(),
                action,
                char_index,
            )
        }

        #[unsafe(method(layoutManager:boundingBoxForControlGlyphAtIndex:forTextContainer:proposedLineFragment:glyphPosition:characterIndex:))]
        fn control_box(
            &self,
            layout: &NSLayoutManager,
            _glyph: NSUInteger,
            _container: &NSTextContainer,
            proposed: NSRect,
            position: NSPoint,
            char_index: NSUInteger,
        ) -> NSRect {
            super::line_layout::control_box(
                layout,
                self.ivars().controls.get(),
                proposed,
                position,
                char_index,
            )
        }

        // 空の最後の行の前後のすき間は、末尾までレイアウトが済むまで位置が決まらず、テキストビューの
        // 背景の描画で飛ばしている（`diff_view::draw_edge_gaps`）。済んだときに描き直させる。
        #[unsafe(method(layoutManager:didCompleteLayoutForTextContainer:atEnd:))]
        fn did_complete_layout(
            &self,
            _layout: &NSLayoutManager,
            _container: Option<&NSTextContainer>,
            at_end: bool,
        ) {
            if at_end {
                guarded("didCompleteLayoutForTextContainer:atEnd:", || {
                    self.redraw_end_gaps();
                });
            }
        }
    }

    impl DiffLayoutManager {
        #[unsafe(method(drawBackgroundForGlyphRange:atPoint:))]
        fn draw_background(&self, glyphs: NSRange, origin: NSPoint) {
            // 差分の背景を先に描き、選択範囲の背景（親クラス）を上に重ねる。
            guarded("drawBackgroundForGlyphRange:atPoint:", || {
                self.with_context(origin, |context| diff_view::draw_background(context, glyphs));
            });
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), drawBackgroundForGlyphRange: glyphs, atPoint: origin] }
        }

        #[unsafe(method(drawGlyphsForGlyphRange:atPoint:))]
        fn draw_glyphs(&self, glyphs: NSRange, origin: NSPoint) {
            // 空白の印は空白の文字（インクを持たないグリフ）の位置に描くので、文字と重ならない。
            guarded("drawGlyphsForGlyphRange:atPoint:", || {
                self.with_context(origin, |context| diff_view::draw_whitespace(context, glyphs));
            });
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            let (): () =
                unsafe { msg_send![super(self), drawGlyphsForGlyphRange: glyphs, atPoint: origin] };
            #[cfg(feature = "e2e-driver")]
            guarded("drawGlyphsForGlyphRange:atPoint:", || {
                crate::e2e::diff_drawn(self.render().model.side());
            });
        }
    }
);

impl DiffLayoutManager {
    pub(crate) fn new(mtm: MainThreadMarker, ivars: DiffLayoutIvars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSLayoutManager の init は引数なしで自身を返す（指定イニシャライザ）。
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        // すき間の高さは自分のデリゲートのメソッドで返す（デリゲートは弱参照なので循環しない）。
        this.setDelegate(Some(ProtocolObject::from_ref(&*this)));
        this
    }

    /// 表示中の世代を差し替える。レイアウトと再描画の無効化は呼び出し側が行う。
    pub(crate) fn set_render(&self, render: Rc<PaneRender>) {
        *self.ivars().render.borrow_mut() = render;
    }

    /// 文字の大きさかタブ幅を変えたときに、行の寸法・タブ幅・帯の文字の書式を差し替える。
    /// レイアウトのやり直しは呼び出し側が頼む。
    pub(crate) fn set_style(&self, style: &TextStyle) {
        let ivars = self.ivars();
        ivars.metrics.set(style.metrics);
        ivars.controls.set(style.controls);
        ivars.options.set(DrawOptions {
            tab_size: style.tab_size,
            ..ivars.options.get()
        });
        *ivars.band.borrow_mut() =
            style.attributes_with_color(ivars.palette.color(ColorRole::FoldBand));
    }

    /// 空白の表示のモードを差し替える。再描画は呼び出し側が頼む。
    pub(crate) fn set_render_whitespace(&self, render_whitespace: RenderWhitespace) {
        let options = &self.ivars().options;
        options.set(DrawOptions {
            render_whitespace,
            ..options.get()
        });
    }

    /// 描くときに使う設定（台本用）。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn draw_options(&self) -> DrawOptions {
        self.ivars().options.get()
    }

    /// 表示中の世代。借用はここで手放し、AppKit を呼ぶ間は `Rc` の複製を使う。
    pub(crate) fn render(&self) -> Rc<PaneRender> {
        Rc::clone(&self.ivars().render.borrow())
    }

    /// 位置の計算をする。`origin` はテキストビューの `textContainerOrigin`。
    pub(crate) fn with_geometry<R>(
        &self,
        origin: NSPoint,
        compute: impl FnOnce(Geometry<'_>) -> R,
    ) -> Option<R> {
        let container = self.textContainers().firstObject()?;
        let render = self.render();
        Some(compute(Geometry {
            render: &render,
            layout: self,
            container: &container,
            origin,
            line_height: self.ivars().metrics.get().height,
            text_height: self.ivars().metrics.get().text_height,
        }))
    }

    /// 文書の端のすき間を描く。テキストビューの背景の描画から呼ぶ。
    pub(crate) fn draw_edge_gaps(&self, origin: NSPoint) {
        self.with_context(origin, diff_view::draw_edge_gaps);
    }

    /// 空の最後の行の前後のすき間が見えていれば、そこから下を描き直させる。
    fn redraw_end_gaps(&self) {
        // SAFETY: メインスレッドで、レイアウトマネージャーにつないだテキストビューを読むだけ。
        let Some(view) = (unsafe { self.firstTextView(self.mtm()) }) else {
            return;
        };
        let Some(Some(top)) = self.with_geometry(view.textContainerOrigin(), |geometry| {
            geometry.end_gaps_top()
        }) else {
            return;
        };
        let visible = view.visibleRect();
        let bottom = visible.origin.y + visible.size.height;
        if bottom > top {
            let y = top.max(visible.origin.y);
            view.setNeedsDisplayInRect(NSRect::new(
                NSPoint::new(visible.origin.x, y),
                NSSize::new(visible.size.width, bottom - y),
            ));
        }
    }

    fn with_context(&self, origin: NSPoint, draw: impl FnOnce(&DrawContext<'_>)) {
        // SAFETY: メインスレッドで、レイアウトマネージャーにつないだテキストビューを読むだけ。
        let Some(view) = (unsafe { self.firstTextView(self.mtm()) }) else {
            return;
        };
        let view_width = view.bounds().size.width;
        let drawing = bounds_being_drawn(&view);
        let ivars = self.ivars();
        let options = ivars.options.get();
        // 選択範囲の印は、選択が変わったときにテキストビューが選択の前後の範囲を描き直すので、描くたびに
        // 今の選択を読めば足りる。
        let selections: Vec<_> = if options.render_whitespace == RenderWhitespace::Selection {
            super::appkit::selected_ranges(&view)
                .into_iter()
                .map(|range| range.location..range.end())
                .collect()
        } else {
            Vec::new()
        };
        // 描く間は借用を持たない（AppKit を呼ぶ間の決まり）。複製は参照を数えるだけ。
        let band = ivars.band.borrow().clone();
        self.with_geometry(origin, |geometry| {
            draw(&DrawContext {
                geometry,
                palette: &ivars.palette,
                band_attributes: &band,
                options,
                selections: &selections,
                view_width,
                drawing,
            });
        });
    }
}

/// グリフの範囲に対応する文字の範囲。
pub(crate) fn char_range_for_glyphs(layout: &NSLayoutManager, glyphs: NSRange) -> NSRange {
    // SAFETY: 実際のグリフの範囲は受け取らない（null を渡してよい引数）。
    unsafe { layout.characterRangeForGlyphRange_actualGlyphRange(glyphs, ptr::null_mut()) }
}

/// 文字の範囲に対応するグリフの範囲。
pub(crate) fn glyph_range_for_chars(layout: &NSLayoutManager, chars: NSRange) -> NSRange {
    // SAFETY: 実際の文字の範囲は受け取らない（null を渡してよい引数）。
    unsafe { layout.glyphRangeForCharacterRange_actualCharacterRange(chars, ptr::null_mut()) }
}

/// グリフを含む行の、文字が載る部分の矩形（段落の前後の間隔を含まない）。
pub(crate) fn line_used_rect(layout: &NSLayoutManager, glyph: NSUInteger) -> NSRect {
    // SAFETY: 行のグリフの範囲は受け取らない（null を渡してよい引数）。
    unsafe { layout.lineFragmentUsedRectForGlyphAtIndex_effectiveRange(glyph, ptr::null_mut()) }
}

/// グリフを含む行の line fragment の矩形。`locationForGlyphAtIndex:` の位置は、この原点から測る。
pub(crate) fn line_fragment_rect(layout: &NSLayoutManager, glyph: NSUInteger) -> NSRect {
    // SAFETY: 行のグリフの範囲は受け取らない（null を渡してよい引数）。
    unsafe { layout.lineFragmentRectForGlyphAtIndex_effectiveRange(glyph, ptr::null_mut()) }
}

/// ビューがいま描いている矩形をまとめた矩形（ビューの座標）。描いている矩形がなければ `None`。
///
/// ビューの `drawRect:` の中（レイアウトマネージャーの描画はここから呼ばれる）でだけ使う。
pub(crate) fn bounds_being_drawn(view: &NSView) -> Option<NSRect> {
    let mut rects: *const NSRect = ptr::null();
    let mut count: NSInteger = 0;
    // SAFETY: 2 つの出力先は、どちらもこの関数の有効な変数を指す。
    unsafe { view.getRectsBeingDrawn_count(&raw mut rects, &raw mut count) };
    let count = usize::try_from(count).ok().filter(|&count| count > 0)?;
    if rects.is_null() {
        return None;
    }
    // SAFETY: AppKit は count 個の矩形の配列を返し、配列は drawRect: の間は有効。ここで読み終える。
    let rects = unsafe { std::slice::from_raw_parts(rects, count) };
    rects.iter().copied().reduce(|union, rect| {
        let left = union.min().x.min(rect.min().x);
        let top = union.min().y.min(rect.min().y);
        let right = union.max().x.max(rect.max().x);
        let bottom = union.max().y.max(rect.max().y);
        NSRect::new(
            NSPoint::new(left, top),
            NSSize::new(right - left, bottom - top),
        )
    })
}

/// 文字の範囲のレイアウトを無効にする（すき間の高さが変わった行に使う）。
pub(crate) fn invalidate_layout(layout: &NSLayoutManager, chars: NSRange) {
    // 改行で終わる文書の最後の空の行は長さ 0 の範囲になり、そのままでは何も無効にならず、その行
    // （extra line fragment）が前のすき間の高さのまま残る。直前の改行から無効にして、最後の行と
    // ともにレイアウトし直させる。
    let chars = if chars.length == 0 && chars.location > 0 {
        NSRange::new(chars.location - 1, 1)
    } else {
        chars
    };
    // SAFETY: 実際に無効にした範囲は受け取らない（null を渡してよい引数）。
    unsafe { layout.invalidateLayoutForCharacterRange_actualCharacterRange(chars, ptr::null_mut()) }
}
