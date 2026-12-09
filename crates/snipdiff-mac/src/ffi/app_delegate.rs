//! `NSApplication` のデリゲート。踏み台だけを置き、中身は `crate::app` に渡す。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSApplicationDelegate};
use objc2_foundation::{MainThreadMarker, NSNotification, NSObject, NSObjectProtocol};

use super::guarded;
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

    impl AppDelegate {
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
