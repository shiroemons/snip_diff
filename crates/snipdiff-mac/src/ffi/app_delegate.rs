//! `NSApplication` のデリゲート。踏み台だけを置き、中身は `crate::app` に渡す。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDelegate, NSControl, NSControlStateValueOff, NSControlStateValueOn,
    NSMenuItem, NSMenuItemValidation, NSPopUpButton, NSSegmentedControl, NSToolbarItem,
    NSToolbarItemValidation,
};
use objc2_foundation::{MainThreadMarker, NSNotification, NSObject, NSObjectProtocol};
use snipdiff_core::view::Direction;

use super::{guarded, guarded_or};
use crate::app::{self, AppState};
use crate::window::PanelLayout;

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

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            guarded("applicationWillTerminate:", || app::will_terminate(self.ivars()));
        }
    }

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSMenuItemValidation for AppDelegate {
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            guarded_or("validateMenuItem:", true, || {
                let Some(action) = item.action() else {
                    return true;
                };
                // 表示 > 言語 の項目には、選んでいる言語の印を付ける。どの言語も選べる。
                if action == sel!(selectLanguage:) {
                    let checked = app::language_checked(self.ivars(), item.tag());
                    item.setState(if checked {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    return true;
                }
                // 表示 > Unified / Side by Side は、今の表示の形に印を付ける。どちらも選べる。
                if action == sel!(selectViewMode:) {
                    let checked = app::view_mode_checked(self.ivars(), item.tag());
                    item.setState(if checked {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    return true;
                }
                // 表示 > テーマ は、選んでいるテーマに印を付ける。どれも選べる。
                if action == sel!(selectTheme:) {
                    item.setState(if app::theme_checked(self.ivars(), item.tag()) {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    return true;
                }
                // 表示 > Compact は、Compact で表示しているなら印を付ける。
                if action == sel!(toggleCompact:) {
                    item.setState(if app::compact_checked(self.ivars()) {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    return true;
                }
                // 差分パネルの最小化と最大化は、今その畳み方なら印を付ける（選ぶと元に戻す）。
                if action == sel!(toggleDiffMinimized:) || action == sel!(toggleDiffMaximized:) {
                    item.setState(if app::panel_checked(self.ivars(), action) {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    return true;
                }
                app::item_enabled(self.ivars(), action)
            })
        }
    }

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSToolbarItemValidation for AppDelegate {
        /// ツールバーの入替とクリアは、メニューの同じ項目と同じ条件で選べる。
        #[unsafe(method(validateToolbarItem:))]
        fn validate_toolbar_item(&self, item: &NSToolbarItem) -> bool {
            guarded_or("validateToolbarItem:", true, || {
                item.action()
                    .is_none_or(|action| app::item_enabled(self.ivars(), action))
            })
        }
    }

    // 以下のメソッドは、メニューの項目・ボタン・ポップアップ・ツールバーの項目からターゲットなしで
    // 送られる。引数は送り主（id）1 つで戻り値はない。
    impl AppDelegate {
        // SAFETY: 上のとおり。
        #[unsafe(method(selectLanguage:))]
        fn select_language(&self, sender: Option<&AnyObject>) {
            guarded("selectLanguage:", || {
                if let Some(tag) = chosen_tag(sender) {
                    app::select_language(self.ivars(), tag);
                }
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(selectViewMode:))]
        fn select_view_mode(&self, sender: Option<&AnyObject>) {
            guarded("selectViewMode:", || {
                if let Some(tag) = own_tag(sender) {
                    app::select_view_mode(self.ivars(), tag);
                }
            });
        }

        // SAFETY: 上のとおり。
        /// 差分パネルのヘッダーの Unified / Side by Side。区切りの番号は表示メニューの項目のタグと同じ。
        #[unsafe(method(selectLayoutSegment:))]
        fn select_layout_segment(&self, sender: Option<&AnyObject>) {
            guarded("selectLayoutSegment:", || {
                let Some(control) =
                    sender.and_then(AnyObject::downcast_ref::<NSSegmentedControl>)
                else {
                    return;
                };
                app::select_view_mode(self.ivars(), control.selectedSegment());
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(expandFold:))]
        fn expand_fold(&self, _sender: Option<&AnyObject>) {
            guarded("expandFold:", || app::expand_fold(self.ivars()));
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(expandAllFolds:))]
        fn expand_all_folds(&self, _sender: Option<&AnyObject>) {
            guarded("expandAllFolds:", || app::expand_all_folds(self.ivars()));
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(pasteReplace:))]
        fn paste_replace(&self, _sender: Option<&AnyObject>) {
            guarded("pasteReplace:", || app::paste_replace_focused(self.ivars()));
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(pasteReplaceSide:))]
        fn paste_replace_side(&self, sender: Option<&AnyObject>) {
            guarded("pasteReplaceSide:", || {
                if let Some(tag) = own_tag(sender) {
                    app::paste_replace_side(self.ivars(), tag);
                }
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(clearInputs:))]
        fn clear_inputs(&self, _sender: Option<&AnyObject>) {
            guarded("clearInputs:", || app::clear_inputs(self.ivars()));
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(clearInput:))]
        fn clear_input(&self, sender: Option<&AnyObject>) {
            guarded("clearInput:", || {
                if let Some(tag) = own_tag(sender) {
                    app::clear_input(self.ivars(), tag);
                }
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(swapInputs:))]
        fn swap_inputs(&self, _sender: Option<&AnyObject>) {
            guarded("swapInputs:", || app::swap_inputs(self.ivars()));
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(largerFontSize:))]
        fn larger_font_size(&self, _sender: Option<&AnyObject>) {
            guarded("largerFontSize:", || app::resize_font(self.ivars(), Some(true)));
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(smallerFontSize:))]
        fn smaller_font_size(&self, _sender: Option<&AnyObject>) {
            guarded("smallerFontSize:", || app::resize_font(self.ivars(), Some(false)));
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(defaultFontSize:))]
        fn default_font_size(&self, _sender: Option<&AnyObject>) {
            guarded("defaultFontSize:", || app::resize_font(self.ivars(), None));
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(toggleDiffMinimized:))]
        fn toggle_diff_minimized(&self, _sender: Option<&AnyObject>) {
            guarded("toggleDiffMinimized:", || {
                app::toggle_diff_panel(self.ivars(), PanelLayout::DiffMinimized);
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(toggleDiffMaximized:))]
        fn toggle_diff_maximized(&self, _sender: Option<&AnyObject>) {
            guarded("toggleDiffMaximized:", || {
                app::toggle_diff_panel(self.ivars(), PanelLayout::DiffMaximized);
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(nextChange:))]
        fn next_change(&self, _sender: Option<&AnyObject>) {
            guarded("nextChange:", || {
                app::go_to_change(self.ivars(), Direction::Next);
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(previousChange:))]
        fn previous_change(&self, _sender: Option<&AnyObject>) {
            guarded("previousChange:", || {
                app::go_to_change(self.ivars(), Direction::Previous);
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(selectEol:))]
        fn select_eol(&self, sender: Option<&AnyObject>) {
            guarded("selectEol:", || {
                let Some(popup) = sender.and_then(AnyObject::downcast_ref::<NSPopUpButton>) else {
                    return;
                };
                app::select_eol(self.ivars(), popup.tag(), popup.selectedTag());
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(toggleIgnoreWhitespace:))]
        fn toggle_ignore_whitespace(&self, _sender: Option<&AnyObject>) {
            guarded("toggleIgnoreWhitespace:", || {
                app::toggle_ignore_whitespace(self.ivars());
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(toggleWordWrap:))]
        fn toggle_word_wrap(&self, _sender: Option<&AnyObject>) {
            guarded("toggleWordWrap:", || {
                app::toggle_word_wrap(self.ivars());
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(toggleCompact:))]
        fn toggle_compact(&self, _sender: Option<&AnyObject>) {
            guarded("toggleCompact:", || {
                app::toggle_compact(self.ivars());
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(selectTheme:))]
        fn select_theme(&self, sender: Option<&AnyObject>) {
            guarded("selectTheme:", || {
                if let Some(tag) = chosen_tag(sender) {
                    app::select_theme(self.ivars(), self.mtm(), tag);
                }
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(focusPane:))]
        fn focus_pane(&self, sender: Option<&AnyObject>) {
            guarded("focusPane:", || {
                if let Some(tag) = own_tag(sender) {
                    app::focus_pane(self.ivars(), tag);
                }
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(checkForUpdates:))]
        fn check_for_updates(&self, _sender: Option<&AnyObject>) {
            guarded("checkForUpdates:", || {
                app::check_for_updates(self.ivars(), self.mtm());
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(showPreferences:))]
        fn show_preferences(&self, _sender: Option<&AnyObject>) {
            guarded("showPreferences:", || {
                app::show_preferences(self.ivars(), self.mtm());
            });
        }

        // SAFETY: 上のとおり。
        /// 設定ウィンドウの部品。どの項目かは部品のタグで分かる。
        #[unsafe(method(changePreference:))]
        fn change_preference(&self, sender: Option<&AnyObject>) {
            guarded("changePreference:", || {
                if let Some(sender) = sender {
                    app::change_preference(self.ivars(), self.mtm(), sender);
                }
            });
        }

        // SAFETY: 上のとおり。
        /// 設定ウィンドウの「デフォルトに戻す…」。どのタブかはボタンのタグで分かる。
        #[unsafe(method(resetPreferences:))]
        fn reset_preferences(&self, sender: Option<&AnyObject>) {
            guarded("resetPreferences:", || {
                if let Some(sender) = sender {
                    app::confirm_reset(self.ivars(), self.mtm(), sender);
                }
            });
        }

        // SAFETY: 上のとおり。
        /// ステータスバーの文字の大きさ・空白文字の表示・インデントのポップアップ。どれかは部品のタグで分かる。
        #[unsafe(method(changeSessionOption:))]
        fn change_session_option(&self, sender: Option<&AnyObject>) {
            guarded("changeSessionOption:", || {
                if let Some(sender) = sender {
                    app::change_session_option(self.ivars(), sender);
                }
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(showShortcuts:))]
        fn show_shortcuts(&self, _sender: Option<&AnyObject>) {
            guarded("showShortcuts:", || {
                app::show_shortcuts(self.mtm());
            });
        }

        // SAFETY: 上のとおり。
        #[unsafe(method(showWhatsNew:))]
        fn show_whats_new(&self, _sender: Option<&AnyObject>) {
            guarded("showWhatsNew:", || {
                app::show_whats_new(self.mtm());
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

/// 送り主自身のタグ（メニューの項目とボタン）。
fn own_tag(sender: Option<&AnyObject>) -> Option<isize> {
    let sender = sender?;
    if let Some(item) = sender.downcast_ref::<NSMenuItem>() {
        return Some(item.tag());
    }
    sender.downcast_ref::<NSControl>().map(NSControl::tag)
}

/// 選ばれた項目のタグ。ポップアップは選んだ項目のタグ、メニューの項目は自身のタグ。
fn chosen_tag(sender: Option<&AnyObject>) -> Option<isize> {
    match sender?.downcast_ref::<NSPopUpButton>() {
        Some(popup) => Some(popup.selectedTag()),
        None => own_tag(sender),
    }
}

impl AppDelegate {
    pub(crate) fn new(mtm: MainThreadMarker, state: AppState) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(state);
        // SAFETY: NSObject の init は引数なしで自身を返す。
        unsafe { msg_send![super(this), init] }
    }
}

/// アプリのデリゲートが持つ状態を読む。アクションの外（シートを閉じたときのブロックや台本）から使う。
pub(crate) fn with_state<R>(mtm: MainThreadMarker, read: impl FnOnce(&AppState) -> R) -> Option<R> {
    let delegate = NSApplication::sharedApplication(mtm).delegate()?;
    let delegate: &AnyObject = delegate.as_ref();
    Some(read(delegate.downcast_ref::<AppDelegate>()?.ivars()))
}
