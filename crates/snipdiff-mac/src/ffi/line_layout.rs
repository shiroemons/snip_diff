//! 行のベースラインを固定の位置にそろえる、`NSLayoutManager` のデリゲート（設計書 5 章）。
//!
//! - 入力ペインには `InputLayoutDelegate` を付ける。行をそろえ、ハイライトの色を描く直前に返す
//!   （色の引き当てはメインスレッドの状態なので、メインスレッドに限る）。
//! - `LineLayoutDelegate` は行をそろえるだけで、スレッドを限らない。ビューのないテストで、入力ペインと
//!   同じ行のそろえ方（`fix_line`）を確かめるのに使う。
//! - 差分ペインは `DiffLayoutManager` が自分のデリゲートとして同じ処理を呼ぶ。

use std::cell::Cell;
use std::ptr::NonNull;
use std::rc::Rc;

#[cfg(test)]
use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSLayoutManager, NSLayoutManagerDelegate, NSTextContainer};
use objc2_foundation::{
    MainThreadMarker, NSAttributedStringKey, NSDictionary, NSObject, NSObjectProtocol, NSRange,
    NSRect, NSUInteger,
};

use super::guarded_or;
use crate::highlight::Painter;
use crate::text_style::LineMetrics;

#[derive(Debug)]
pub(crate) struct InputLayoutIvars {
    metrics: Cell<LineMetrics>,
    painter: Rc<Painter>,
}

define_class!(
    // SAFETY:
    // - NSObject はサブクラス化に追加の要件がない。
    // - Drop を実装していない。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = InputLayoutIvars]
    #[derive(Debug)]
    pub(crate) struct InputLayoutDelegate;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for InputLayoutDelegate {}

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSLayoutManagerDelegate for InputLayoutDelegate {
        #[unsafe(method(layoutManager:shouldSetLineFragmentRect:lineFragmentUsedRect:baselineOffset:inTextContainer:forGlyphRange:))]
        fn should_set_line_fragment(
            &self,
            _layout: &NSLayoutManager,
            fragment: NonNull<NSRect>,
            used: NonNull<NSRect>,
            baseline: NonNull<f64>,
            _container: &NSTextContainer,
            _glyphs: NSRange,
        ) -> bool {
            // 入力ペインは行の前後に間隔を入れない。
            // SAFETY: AppKit が、この呼び出しの間だけ有効で、ほかから参照されない値のポインタを渡す。
            unsafe {
                fix_line(
                    self.ivars().metrics.get(),
                    || (0.0, 0.0),
                    fragment,
                    used,
                    baseline,
                )
            }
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
    }
);

impl InputLayoutDelegate {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        metrics: LineMetrics,
        painter: Rc<Painter>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(InputLayoutIvars {
            metrics: Cell::new(metrics),
            painter,
        });
        // SAFETY: NSObject の init は引数なしで自身を返す。
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
define_class!(
    // SAFETY:
    // - NSObject はサブクラス化に追加の要件がない。
    // - Drop を実装していない。
    // - レイアウトはビューのないテストではメインスレッドの外でも走るので、スレッドを限らない
    //   （ivars はコピーできる数値だけ）。
    #[unsafe(super(NSObject))]
    #[ivars = LineMetrics]
    #[derive(Debug)]
    pub(crate) struct LineLayoutDelegate;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for LineLayoutDelegate {}

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSLayoutManagerDelegate for LineLayoutDelegate {
        #[unsafe(method(layoutManager:shouldSetLineFragmentRect:lineFragmentUsedRect:baselineOffset:inTextContainer:forGlyphRange:))]
        fn should_set_line_fragment(
            &self,
            _layout: &NSLayoutManager,
            fragment: NonNull<NSRect>,
            used: NonNull<NSRect>,
            baseline: NonNull<f64>,
            _container: &NSTextContainer,
            _glyphs: NSRange,
        ) -> bool {
            // 入力ペインは行の前後に間隔を入れない。
            // SAFETY: AppKit が、この呼び出しの間だけ有効で、ほかから参照されない値のポインタを渡す。
            unsafe { fix_line(*self.ivars(), || (0.0, 0.0), fragment, used, baseline) }
        }
    }
);

#[cfg(test)]
impl LineLayoutDelegate {
    pub(crate) fn new(metrics: LineMetrics) -> Retained<Self> {
        let this = Self::alloc().set_ivars(metrics);
        // SAFETY: NSObject の init は引数なしで自身を返す。
        unsafe { msg_send![super(this), init] }
    }
}

/// AppKit が提案した行の寸法を、固定の寸法に直す。直したら `true` を返す。
///
/// `spacing` は行の前後の間隔を返す。panic を受け止める範囲で呼ぶため、関数で渡す。
///
/// # Safety
///
/// 3 つのポインタは、この呼び出しの間だけ有効で、ほかから参照されていないこと
/// （`layoutManager:shouldSetLineFragmentRect:...` の引数をそのまま渡せば満たす）。
pub(crate) unsafe fn fix_line(
    metrics: LineMetrics,
    spacing: impl FnOnce() -> (f64, f64),
    mut fragment: NonNull<NSRect>,
    mut used: NonNull<NSRect>,
    mut baseline: NonNull<f64>,
) -> bool {
    // panic しても TextKit の提案のまま描けるよう、`false`（直していない）を返す。
    guarded_or("shouldSetLineFragmentRect", false, || {
        let spacing = spacing();
        // SAFETY: 呼び出し側の約束（有効で、ほかから参照されない）。
        let fragment = unsafe { fragment.as_mut() };
        // SAFETY: 呼び出し側の約束（有効で、ほかから参照されない）。
        let used = unsafe { used.as_mut() };
        // SAFETY: 呼び出し側の約束（有効で、ほかから参照されない）。
        let baseline = unsafe { baseline.as_mut() };
        metrics.fix(spacing, fragment, used, baseline);
        true
    })
}

impl InputLayoutDelegate {
    /// 文字の大きさを変えたときに、行の寸法を差し替える。レイアウトのやり直しは呼び出し側が頼む。
    pub(crate) fn set_metrics(&self, metrics: LineMetrics) {
        self.ivars().metrics.set(metrics);
    }
}
