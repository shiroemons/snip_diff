//! 行のベースラインを固定の位置にそろえる、`NSLayoutManager` のデリゲート（設計書 5 章）。
//!
//! 入力ペインに付ける。差分ペインは `DiffLayoutManager` が自分のデリゲートとして同じ処理を呼ぶ。

use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::{AnyThread as _, DefinedClass as _, define_class, msg_send};
use objc2_app_kit::{NSLayoutManager, NSLayoutManagerDelegate, NSTextContainer};
use objc2_foundation::{NSObject, NSObjectProtocol, NSRange, NSRect};

use super::guarded_or;
use crate::text_style::LineMetrics;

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
