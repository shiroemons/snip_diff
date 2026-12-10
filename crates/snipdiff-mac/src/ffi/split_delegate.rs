//! 差分パネルの左右の分割ビューのデリゲート（`NSSplitViewDelegate`）。
//!
//! Unified では左の差分ペインを隠す（設計書 4 章）。NSSplitView は隠したサブビューを畳んだものとして扱うが、
//! 細い区切り線は畳んだ側の端に描き続ける。区切り線が 1pt の線としてパネルの端に残り、ドラッグで左の
//! ペインを引き出せてしまうので、隣のサブビューを隠している区切りは隠す。

use objc2::rc::Retained;
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSSplitView, NSSplitViewDelegate};
use objc2_foundation::{MainThreadMarker, NSInteger, NSObject, NSObjectProtocol};

use super::guarded;

define_class!(
    // SAFETY:
    // - 親クラスの NSObject にサブクラス化の制約はない。
    // - Drop を実装していない。
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[derive(Debug)]
    pub(crate) struct SplitDelegate;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for SplitDelegate {}

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSSplitViewDelegate for SplitDelegate {
        #[unsafe(method(splitView:shouldHideDividerAtIndex:))]
        fn should_hide_divider(&self, split: &NSSplitView, divider: NSInteger) -> bool {
            guarded("splitView:shouldHideDividerAtIndex:", || {
                adjacent_hidden(split, divider)
            })
        }
    }
);

impl SplitDelegate {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSObject の init を呼ぶだけで、ivars はない。
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// `divider` 番目の区切りの両隣（`divider` と `divider + 1` 番目のサブビュー）のどちらかを隠しているか。
fn adjacent_hidden(split: &NSSplitView, divider: NSInteger) -> bool {
    let Ok(divider) = usize::try_from(divider) else {
        return false;
    };
    let subviews = split.subviews();
    [divider, divider + 1]
        .into_iter()
        .filter_map(|index| subviews.iter().nth(index))
        .any(|view| view.isHidden())
}
