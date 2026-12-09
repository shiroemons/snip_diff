//! 通知の受け取り。差分ペインのスクロール同期に、クリップビューの境界の変化を使う（設計書 4 章）。

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSView, NSViewBoundsDidChangeNotification};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol};

use super::guarded;

/// ビューの境界（クリップビューならスクロール位置）が変わるたびに呼ぶ。捨てると受け取りをやめる。
#[derive(Debug)]
pub(crate) struct BoundsObserver {
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl BoundsObserver {
    /// `on_change` は、通知を出したスレッド（ビューの境界の変化はメインスレッド）でその場で呼ばれる。
    /// ブロックは Send であることが API の条件なので、`on_change` も Send に限る。
    pub(crate) fn new(view: &NSView, on_change: impl Fn() + Send + 'static) -> Self {
        view.setPostsBoundsChangedNotifications(true);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            guarded("NSViewBoundsDidChangeNotification", &on_change);
        });
        // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
        let name = unsafe { NSViewBoundsDidChangeNotification };
        // SAFETY:
        // - obj には通知を出すビューそのものを渡す。
        // - queue は None なので、ブロックは通知を出したスレッドでその場で呼ばれる。
        // - ブロックが持つのは Send な `on_change` だけ。
        let token = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                Some(view.as_ref()),
                None,
                &block,
            )
        };
        Self { token }
    }
}

impl Drop for BoundsObserver {
    fn drop(&mut self) {
        // SAFETY: 登録したときに受け取った token をそのまま渡す。
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(self.token.as_ref()) };
    }
}
