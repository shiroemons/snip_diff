//! 差分ペインの `NSLayoutManager` のサブクラス（設計書 4・5 章）。
//!
//! 行の前のすき間を段落の前後の間隔で入れ、行の背景・文字範囲・すき間の斜線・空白の印を描く。
//! 踏み台だけを置き、中身は `crate::diff_view` に渡す。

use std::cell::RefCell;
use std::ptr;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSLayoutManager, NSLayoutManagerDelegate};
use objc2_foundation::{
    MainThreadMarker, NSObject, NSObjectProtocol, NSPoint, NSRange, NSRect, NSUInteger,
};
use snipdiff_core::view::DrawOptions;

use super::guarded;
use crate::colors::Palette;
use crate::diff_view::{self, DrawContext, Geometry, PaneRender};

#[derive(Debug)]
pub(crate) struct DiffLayoutIvars {
    /// 表示中の世代の表示のデータ。世代ごとに `Rc` を丸ごと差し替える。
    render: RefCell<Rc<PaneRender>>,
    palette: Rc<Palette>,
    line_height: f64,
    options: DrawOptions,
}

impl DiffLayoutIvars {
    pub(crate) fn new(
        render: Rc<PaneRender>,
        palette: Rc<Palette>,
        line_height: f64,
        options: DrawOptions,
    ) -> Self {
        Self {
            render: RefCell::new(render),
            palette,
            line_height,
            options,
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
                f64::from(rows) * self.ivars().line_height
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
                f64::from(rows) * self.ivars().line_height
            })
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
            line_height: self.ivars().line_height,
        }))
    }

    fn with_context(&self, origin: NSPoint, draw: impl FnOnce(&DrawContext<'_>)) {
        // SAFETY: メインスレッドで、レイアウトマネージャーにつないだテキストビューを読むだけ。
        let Some(view) = (unsafe { self.firstTextView(self.mtm()) }) else {
            return;
        };
        let view_width = view.bounds().size.width;
        let ivars = self.ivars();
        self.with_geometry(origin, |geometry| {
            draw(&DrawContext {
                geometry,
                palette: &ivars.palette,
                options: ivars.options,
                view_width,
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

/// 文字の範囲のレイアウトを無効にする（すき間の高さが変わった行に使う）。
pub(crate) fn invalidate_layout(layout: &NSLayoutManager, chars: NSRange) {
    // SAFETY: 実際に無効にした範囲は受け取らない（null を渡してよい引数）。
    unsafe { layout.invalidateLayoutForCharacterRange_actualCharacterRange(chars, ptr::null_mut()) }
}
