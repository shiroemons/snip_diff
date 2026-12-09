//! `NSApplication` のデリゲート。踏み台だけを置き、中身は `crate::app` に渡す。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDelegate, NSControlStateValueOff, NSControlStateValueOn,
    NSMenuItem, NSMenuItemValidation,
};
use objc2_foundation::{MainThreadMarker, NSNotification, NSObject, NSObjectProtocol};

use super::{guarded, guarded_or};
use crate::app::{self, AppState};

define_class!(
    // SAFETY:
    // - 親クラスの NSObject にサブクラス化の制約はない。
    // - Drop を実装していない。
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = AppState]
    pub(crate) struct AppDelegate;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for AppDelegate {}

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            guarded("applicationDidFinishLaunching:", || {
                app::did_finish_launching(self.ivars(), self);
            });
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _sender: &NSApplication) -> bool {
            true
        }
    }

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSMenuItemValidation for AppDelegate {
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            // 表示 > 言語 の項目には、選んでいる言語の印を付ける。どの項目も選べる。
            guarded_or("validateMenuItem:", true, || {
                if item.action() == Some(sel!(selectLanguage:)) {
                    let checked = app::language_checked(self.ivars(), item.tag());
                    item.setState(if checked {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                }
                true
            })
        }
    }

    impl AppDelegate {
        // SAFETY: メニューの項目から呼ばれる。引数は送り主（id）1 つで戻り値はない。
        #[unsafe(method(selectLanguage:))]
        fn select_language(&self, sender: Option<&AnyObject>) {
            guarded("selectLanguage:", || {
                let Some(item) = sender.and_then(AnyObject::downcast_ref::<NSMenuItem>) else {
                    return;
                };
                app::select_language(self.ivars(), item.tag());
            });
        }

        // SAFETY: performSelector から呼ばれる。引数は id 1 つで戻り値はない。
        #[unsafe(method(firstFrameCommitted:))]
        fn first_frame_committed(&self, _sender: Option<&AnyObject>) {
            guarded("firstFrameCommitted:", || {
                app::first_frame_committed(self.ivars(), self.mtm());
            });
        }
    }
);

impl AppDelegate {
    pub(crate) fn new(mtm: MainThreadMarker, state: AppState) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(state);
        // SAFETY: NSObject の init は引数なしで自身を返す。
        unsafe { msg_send![super(this), init] }
    }
}
