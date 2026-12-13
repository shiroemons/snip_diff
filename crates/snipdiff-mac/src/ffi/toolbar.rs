//! ウィンドウのツールバーのデリゲート。項目は `crate::chrome` が作り、ここは渡すだけ。

use objc2::rc::Retained;
use objc2::{DefinedClass as _, MainThreadOnly, Message as _, define_class, msg_send};
use objc2_app_kit::{
    NSToolbar, NSToolbarDelegate, NSToolbarFlexibleSpaceItemIdentifier, NSToolbarItem,
    NSToolbarItemIdentifier,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSObject, NSObjectProtocol};

use super::{guarded, guarded_or};

define_class!(
    // SAFETY:
    // - 親クラスの NSObject にサブクラス化の制約はない。
    // - Drop を実装していない。
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Vec<Retained<NSToolbarItem>>]
    #[derive(Debug)]
    pub(crate) struct ToolbarDelegate;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for ToolbarDelegate {}

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSToolbarDelegate for ToolbarDelegate {
        /// 作っておいた項目を返す。AppKit は呼ばれるたびに新しい項目を返すよう求めるが、それは
        /// カスタマイズのパレットに同じ項目を並べるためで、カスタマイズを許していないので
        /// 各項目は 1 回だけ求められる。
        #[unsafe(method_id(toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:))]
        fn item(
            &self,
            _toolbar: &NSToolbar,
            identifier: &NSToolbarItemIdentifier,
            _will_be_inserted: bool,
        ) -> Option<Retained<NSToolbarItem>> {
            guarded("toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:", || {
                self.ivars()
                    .iter()
                    .find(|item| item.itemIdentifier().isEqualToString(identifier))
                    .cloned()
            })
        }

        #[unsafe(method_id(toolbarDefaultItemIdentifiers:))]
        fn default_identifiers(
            &self,
            _toolbar: &NSToolbar,
        ) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            guarded_or("toolbarDefaultItemIdentifiers:", NSArray::new(), || {
                self.identifiers()
            })
        }

        #[unsafe(method_id(toolbarAllowedItemIdentifiers:))]
        fn allowed_identifiers(
            &self,
            _toolbar: &NSToolbar,
        ) -> Retained<NSArray<NSToolbarItemIdentifier>> {
            guarded_or("toolbarAllowedItemIdentifiers:", NSArray::new(), || {
                self.identifiers()
            })
        }
    }
);

impl ToolbarDelegate {
    /// `items` を左から並べる。項目は右に寄せる（左の空きは伸縮するスペース）。
    pub(crate) fn new(
        mtm: MainThreadMarker,
        items: Vec<Retained<NSToolbarItem>>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(items);
        // SAFETY: NSObject の init は引数なしで自身を返す。
        unsafe { msg_send![super(this), init] }
    }

    fn identifiers(&self) -> Retained<NSArray<NSToolbarItemIdentifier>> {
        // SAFETY: AppKit が定義する定数の文字列を読むだけ。
        let flexible_space = unsafe { NSToolbarFlexibleSpaceItemIdentifier };
        let mut identifiers = vec![flexible_space.retain()];
        identifiers.extend(self.ivars().iter().map(|item| item.itemIdentifier()));
        NSArray::from_retained_slice(&identifiers)
    }
}
