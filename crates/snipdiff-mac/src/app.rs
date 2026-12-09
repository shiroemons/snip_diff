//! アプリの起動と、ウィンドウ・メニューの組み立て。

use std::cell::OnceCell;
use std::rc::Rc;
use std::time::Instant;

use objc2::rc::Retained;
use objc2::runtime::{ProtocolObject, Sel};
use objc2::{MainThreadOnly as _, sel};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSColor, NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSSize, NSString};
use snipdiff_core::highlight::Language;

use crate::ffi;
use crate::ffi::sparkle::Updater;
use crate::updater;
use crate::window::WindowController;

/// `AppDelegate` が持つ状態。踏み台（`ffi/app_delegate.rs`）から渡される。
pub(crate) struct AppState {
    pub(crate) started: Instant,
    window: OnceCell<Rc<WindowController>>,
    /// アプリの終了まで持つ。drop すると更新のスケジュールが止まる。
    updater: OnceCell<Updater>,
}

impl AppState {
    pub(crate) const fn new(started: Instant) -> Self {
        Self {
            started,
            window: OnceCell::new(),
            updater: OnceCell::new(),
        }
    }
}

pub(crate) fn run(mtm: MainThreadMarker, started: Instant) {
    let app = NSApplication::sharedApplication(mtm);
    // バンドルなしで実行ファイルを直接起動した場合も、Dock とメニューバーを持つ通常のアプリにする。
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.setMainMenu(Some(&build_menu(mtm)));

    let delegate = ffi::app_delegate::AppDelegate::new(mtm, AppState::new(started));
    // NSApplication の delegate は弱参照なので、run() が戻るまで delegate を生かしておく。
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
    drop(delegate);
}

/// applicationDidFinishLaunching: から呼ばれる。
pub(crate) fn did_finish_launching(state: &AppState, delegate: &ffi::app_delegate::AppDelegate) {
    let mtm = MainThreadMarker::from(delegate);
    let window = ffi::appkit::new_window(mtm, NSSize::new(1400.0, 900.0));
    window.setTitle(&NSString::from_str("SnipDiff"));
    window.setContentMinSize(NSSize::new(800.0, 600.0));
    // 起動時の白い一瞬を避けるため、外観に合わせた背景色を先に設定する（設計書 5 章）。
    window.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    window.center();
    let controller = match WindowController::new(mtm, window) {
        Ok(controller) => controller,
        Err(error) => {
            // ワーカーがないと差分を出せないので、起動をやめる。
            crate::diag::log!("差分のワーカーを起動できなかった: {error}");
            NSApplication::sharedApplication(mtm).terminate(None);
            return;
        }
    };
    cfg_select! {
        feature = "e2e-driver" => {
            let hidden = crate::e2e::hide_window_if_requested(controller.window());
        }
        _ => {
            let hidden = false;
        }
    }
    controller.window().makeKeyAndOrderFront(None);
    if !hidden {
        activate(mtm);
    }
    controller.window().displayIfNeeded();
    if state.window.set(controller).is_err() {
        // applicationDidFinishLaunching: は 1 回しか呼ばれないので、ここには来ない。
        crate::diag::log!("ウィンドウを 2 回作ろうとした");
    }
    // 遅延 0 の予約はランループのタイマーなので、最初のフレームのコミットの後に動く（設計書 12 章）。
    ffi::appkit::perform_after_delay(mtm, delegate, sel!(firstFrameCommitted:), 0.0);
}

/// 最初のフレームを描いた後に呼ばれる。起動の経路から外したい処理はここから始める。
pub(crate) fn first_frame_committed(state: &AppState, mtm: MainThreadMarker) {
    if std::env::var_os("SNIPDIFF_PRINT_READY").is_some() {
        crate::diag::metric("READY_MS", state.started.elapsed().as_secs_f64() * 1000.0);
    }
    if let Some(started_updater) = updater::start_after_first_frame(mtm)
        && state.updater.set(started_updater).is_err()
    {
        // 最初のフレームの通知は 1 回しか来ないので、ここには来ない。
        crate::diag::log!("更新の確認を 2 回始めようとした");
    }
    cfg_select! {
        feature = "e2e-driver" => { crate::e2e::start(mtm); }
        _ => {}
    }
}

fn activate(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    if objc2::available!(macos = 14.0) {
        app.activate();
    } else {
        #[expect(
            deprecated,
            reason = "macOS 13 には activate がないため、非推奨の旧 API を使う"
        )]
        app.activateIgnoringOtherApps(true);
    }
}

fn build_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let main_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(""));

    let app_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("SnipDiff"));
    app_menu.addItem(&menu_item(mtm, "SnipDiff を終了", sel!(terminate:), "q"));
    add_submenu(mtm, &main_menu, &app_menu);

    // 標準のセレクタを nil ターゲット（ファーストレスポンダ）へ送る。
    // NSTextView がそのまま受け取るので、コピー・ペースト・取り消しが動く。
    let edit_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("編集"));
    edit_menu.addItem(&menu_item(mtm, "取り消す", sel!(undo:), "z"));
    // 大文字の Z は Shift 付きの ⌘Z として扱われる。
    edit_menu.addItem(&menu_item(mtm, "やり直す", sel!(redo:), "Z"));
    edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
    edit_menu.addItem(&menu_item(mtm, "カット", sel!(cut:), "x"));
    edit_menu.addItem(&menu_item(mtm, "コピー", sel!(copy:), "c"));
    edit_menu.addItem(&menu_item(mtm, "ペースト", sel!(paste:), "v"));
    edit_menu.addItem(&menu_item(mtm, "すべてを選択", sel!(selectAll:), "a"));
    add_submenu(mtm, &main_menu, &edit_menu);

    let view_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("表示"));
    let language_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("言語"));
    // 項目のタグを LANGUAGES の添字にする。アクションはアプリのデリゲートが受ける。
    for (tag, language) in (0..).zip(LANGUAGES) {
        let title = language.map_or("Plain Text", Language::display_name);
        let item = menu_item(mtm, title, sel!(selectLanguage:), "");
        item.setTag(tag);
        language_menu.addItem(&item);
    }
    let language_item = NSMenuItem::new(mtm);
    language_item.setTitle(&NSString::from_str("言語"));
    language_item.setSubmenu(Some(&language_menu));
    view_menu.addItem(&language_item);
    add_submenu(mtm, &main_menu, &view_menu);

    main_menu
}

/// 表示 > 言語 のメニューに並べる言語。`None` は Plain Text（既定）。
const LANGUAGES: [Option<Language>; 2] = [None, Some(Language::JavaScript)];

/// 表示 > 言語 の項目が選ばれた。`tag` は項目のタグ（`LANGUAGES` の添字）。
pub(crate) fn select_language(state: &AppState, tag: isize) {
    let Some(&language) = usize::try_from(tag)
        .ok()
        .and_then(|slot| LANGUAGES.get(slot))
    else {
        crate::diag::log!("言語のメニューのタグが不正: {tag}");
        return;
    };
    if let Some(window) = state.window.get() {
        window.set_language(language);
    }
}

/// 表示 > 言語 の項目に、選んでいる言語の印を付ける。項目は常に選べる。
pub(crate) fn language_checked(state: &AppState, tag: isize) -> bool {
    let current = state.window.get().and_then(|window| window.language());
    usize::try_from(tag)
        .ok()
        .and_then(|slot| LANGUAGES.get(slot))
        .is_some_and(|&language| language == current)
}

fn menu_item(mtm: MainThreadMarker, title: &str, action: Sel, key: &str) -> Retained<NSMenuItem> {
    ffi::appkit::new_menu_item(mtm, title, action, key)
}

fn add_submenu(mtm: MainThreadMarker, parent: &NSMenu, submenu: &NSMenu) {
    let item = NSMenuItem::new(mtm);
    item.setSubmenu(Some(submenu));
    parent.addItem(&item);
}
