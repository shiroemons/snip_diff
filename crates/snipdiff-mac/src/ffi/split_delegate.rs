//! 分割ビューのデリゲート（`NSSplitViewDelegate`）。
//!
//! - 上の入力と下の差分パネルの分割では、利用者が区切りをドラッグして置ける範囲を制限する
//!   （設計書 9 章。現行の usePanelResize と同じ下限と上限）。NSSplitView はプログラムから区切りを置く
//!   ときもこの制限を問い合わせるので、最小化・最大化・復元は `place_divider` で制限を外して置く。
//! - 差分パネルの左右の分割では、Unified で左の差分ペインを隠す（設計書 4 章）。NSSplitView は隠した
//!   サブビューを畳んだものとして扱うが、細い区切り線は畳んだ側の端に描き続ける。区切り線が 1pt の線として
//!   パネルの端に残り、ドラッグで左のペインを引き出せてしまうので、隣のサブビューを隠している区切りは隠す。
//! - どちらの分割も、大きさが変わったらウィンドウに知らせる（畳み方のボタンの絵と、幅による表示の形の
//!   自動切替）。

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSSplitView, NSSplitViewDelegate};
use objc2_foundation::{MainThreadMarker, NSInteger, NSNotification, NSObject, NSObjectProtocol};

use super::{guarded, guarded_or};
use crate::window;

/// 分割ビューの役割。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitRole {
    /// 上の入力と下の差分パネル。
    Panels,
    /// 差分パネルの左右。
    DiffPanes,
}

#[derive(Debug)]
pub(crate) struct SplitIvars {
    role: SplitRole,
    /// `place_divider` で区切りを置いている間は真。
    placing: Cell<bool>,
}

define_class!(
    // SAFETY:
    // - 親クラスの NSObject にサブクラス化の制約はない。
    // - Drop を実装していない。
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = SplitIvars]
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

        #[unsafe(method(splitView:constrainMinCoordinate:ofSubviewAt:))]
        fn constrain_min(&self, split: &NSSplitView, proposed: f64, _divider: NSInteger) -> f64 {
            guarded_or(
                "splitView:constrainMinCoordinate:ofSubviewAt:",
                proposed,
                || {
                    self.drag_range(split)
                        .map_or(proposed, |(min, _)| proposed.max(min))
                },
            )
        }

        #[unsafe(method(splitView:constrainMaxCoordinate:ofSubviewAt:))]
        fn constrain_max(&self, split: &NSSplitView, proposed: f64, _divider: NSInteger) -> f64 {
            guarded_or(
                "splitView:constrainMaxCoordinate:ofSubviewAt:",
                proposed,
                || {
                    self.drag_range(split)
                        .map_or(proposed, |(_, max)| proposed.min(max))
                },
            )
        }

        #[unsafe(method(splitViewDidResizeSubviews:))]
        fn did_resize_subviews(&self, _notification: &NSNotification) {
            guarded("splitViewDidResizeSubviews:", window::panels_resized);
        }
    }
);

impl SplitDelegate {
    pub(crate) fn new(mtm: MainThreadMarker, role: SplitRole) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SplitIvars {
            role,
            placing: Cell::new(false),
        });
        // SAFETY: NSObject の init を呼ぶだけ。
        unsafe { msg_send![super(this), init] }
    }

    /// プログラムから区切りを置く（最小化・最大化・復元）。ドラッグの範囲の制限を外す。
    pub(crate) fn place_divider(&self, split: &NSSplitView, position: f64) {
        self.ivars().placing.set(true);
        split.setPosition_ofDividerAtIndex(position, 0);
        self.ivars().placing.set(false);
    }

    /// 上下の分割で、区切りを置ける位置の範囲（上からの座標）。左右の分割と、プログラムから置いている間は
    /// 制限しない。
    fn drag_range(&self, split: &NSSplitView) -> Option<(f64, f64)> {
        let ivars = self.ivars();
        if ivars.role != SplitRole::Panels || ivars.placing.get() {
            return None;
        }
        let content = split.window()?.contentView()?;
        Some(window::divider_range(
            split.frame().size.height,
            split.dividerThickness(),
            content.frame().size.height,
        ))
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
