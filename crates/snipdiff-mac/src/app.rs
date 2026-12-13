//! アプリの起動と、ウィンドウ・メニューの組み立て。

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{MainThreadOnly as _, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSDownArrowFunctionKey,
    NSEventModifierFlags, NSF7FunctionKey, NSMenu, NSMenuItem, NSPasteboard, NSTextFinderAction,
    NSUpArrowFunctionKey,
};
use objc2_foundation::{MainThreadMarker, NSSize, NSString};
use snipdiff_core::highlight::Language;
use snipdiff_core::session::{Command, ViewMode};
use snipdiff_core::settings::{Change, ResetScope, Settings};
use snipdiff_core::view::{Direction, Side};

use crate::chrome::{self, THEMES};
use crate::ffi;
use crate::ffi::sparkle::Updater;
use crate::migration;
use crate::preferences::{self, Preferences};
use crate::settings_store::SettingsStore;
use crate::shortcuts;
use crate::updater;
use crate::whats_new;
use crate::window::{FocusTarget, PanelLayout, WindowController};

/// `AppDelegate` が持つ状態。踏み台（`ffi/app_delegate.rs`）から渡される。
pub(crate) struct AppState {
    pub(crate) started: Instant,
    window: OnceCell<Rc<WindowController>>,
    /// アプリの終了まで持つ。drop すると更新のスケジュールが止まる。
    updater: OnceCell<Updater>,
    /// Sparkle を始めようとしたか。読み込めなかったときも真にし、やり直さない。
    updater_started: Cell<bool>,
    /// 設定（config.json）。テーマ・既定値・自動更新の正本（設計書 2.2 節）。テーマは表示メニュー・
    /// ツールバー・設定ウィンドウのどれからも変わるので、アプリが持つ。
    settings: RefCell<Settings>,
    /// 設定ファイルの書き出し。置き場がない（台本のビルドで指定しなかった）ときは持たず、書かない。
    store: OnceCell<SettingsStore>,
    /// 設定ウィンドウ。起動を遅くしないよう、最初に開くときに作る。
    preferences: OnceCell<Preferences>,
}

impl AppState {
    pub(crate) fn new(started: Instant) -> Self {
        Self {
            started,
            window: OnceCell::new(),
            updater: OnceCell::new(),
            updater_started: Cell::new(false),
            settings: RefCell::new(Settings::default()),
            store: OnceCell::new(),
            preferences: OnceCell::new(),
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
    let (settings, store) = SettingsStore::open();
    // 外観はウィンドウを出す前に決める（システムの外観で出してから変わる一瞬を避ける）。
    if let Some(dark) = chrome::theme_dark(settings.theme) {
        ffi::controls::set_app_appearance(mtm, Some(dark));
    }
    let theme_tag = chrome::tag_of(&THEMES, &settings.theme);
    let defaults = settings.session_defaults();
    *state.settings.borrow_mut() = settings;
    if let Some(store) = store
        && state.store.set(store).is_err()
    {
        // applicationDidFinishLaunching: は 1 回しか呼ばれないので、ここには来ない。
        crate::diag::log!("設定ファイルを 2 回開こうとした");
    }
    let window = ffi::appkit::new_window(mtm, NSSize::new(1400.0, 900.0));
    window.setTitle(&NSString::from_str("SnipDiff"));
    window.setContentMinSize(NSSize::new(800.0, 600.0));
    // 起動時の白い一瞬を避けるため、外観に合わせた背景色を先に設定する（設計書 5 章）。
    window.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    let controller = match WindowController::new(mtm, window, &defaults) {
        Ok(controller) => controller,
        Err(error) => {
            // ワーカーがないと差分を出せないので、起動をやめる。
            crate::diag::log!("差分のワーカーを起動できなかった: {error}");
            NSApplication::sharedApplication(mtm).terminate(None);
            return;
        }
    };
    controller.show_theme(theme_tag);
    // ツールバーを付けるとウィンドウの枠の大きさが変わるので、組み立てた後に中央へ置く。
    controller.window().center();
    #[cfg(feature = "e2e-driver")]
    crate::e2e::move_to_main_display(controller.window());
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
    if let Some(window) = state.window.get() {
        window.place_deferred_controls(mtm);
    }
    // Electron 版から更新した最初の起動は、案内のシートを閉じるまで Sparkle を始めない。更新の
    // ダイアログとシートが重ならないようにするため（設計書 9 章）。
    let welcoming = state.window.get().is_some_and(|window| {
        migration::on_launch(mtm, window.window(), move || start_updater_on_main(mtm))
    });
    if welcoming {
        start_updater_later(updater_deferral());
    } else {
        start_updater(state, mtm);
    }
    cfg_select! {
        feature = "e2e-driver" => { crate::e2e::start(mtm); }
        _ => {}
    }
}

/// Sparkle を始める。何度呼んでも始めるのは 1 回だけ。
fn start_updater(state: &AppState, mtm: MainThreadMarker) {
    if state.updater_started.replace(true) {
        return;
    }
    let automatically_checks = state.settings.borrow().auto_update;
    if let Some(started_updater) = updater::start_after_first_frame(mtm, automatically_checks)
        && state.updater.set(started_updater).is_err()
    {
        // updater_started で 1 回に絞っているので、ここには来ない。
        crate::diag::log!("更新の確認を 2 回始めようとした");
    }
    // Sparkle の読み込みと開始は最初のフレームの後のメインスレッドで行うので、その間は入力に応えない。
    // READY からの差を、Sparkle のありとなしで比べる（計画書の段階 0）。
    if std::env::var_os("SNIPDIFF_PRINT_READY").is_some() {
        crate::diag::metric("UPDATER_MS", state.started.elapsed().as_secs_f64() * 1000.0);
    }
}

/// 案内のシートを開いたまま放っておかれても、更新の確認が止まったままにならないよう、Sparkle を
/// 遅らせるのは 5 分までにする（設計書 9 章）。
fn updater_deferral() -> Duration {
    const DEFERRAL: Duration = Duration::from_mins(5);
    cfg_select! {
        feature = "e2e-driver" => {
            std::env::var("SNIPDIFF_E2E_UPDATER_DEFERRAL_MS")
                .ok()
                .and_then(|ms| ms.parse().ok())
                .map_or(DEFERRAL, Duration::from_millis)
        }
        _ => { DEFERRAL }
    }
}

fn start_updater_later(delay: Duration) {
    let Ok(when) = dispatch2::DispatchTime::try_from(delay) else {
        return;
    };
    let scheduled = DispatchQueue::main().after(when, || {
        ffi::guarded("更新の確認の開始", || {
            if let Some(mtm) = MainThreadMarker::new() {
                start_updater_on_main(mtm);
            }
        });
    });
    if let Err(error) = scheduled {
        crate::diag::log!("更新の確認の開始を予約できなかった: {error:?}");
    }
}

/// アクションの外（シートを閉じたときや、予約した時刻）から Sparkle を始める。
fn start_updater_on_main(mtm: MainThreadMarker) {
    if ffi::app_delegate::with_state(mtm, |state| start_updater(state, mtm)).is_none() {
        crate::diag::log!("更新の確認を始める前に、アプリの状態を取り出せなかった");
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

/// メインメニュー（設計書 9 章）。
fn build_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let main_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(""));
    let app = NSApplication::sharedApplication(mtm);
    for menu in [
        app_menu(mtm, &app),
        edit_menu(mtm),
        view_menu(mtm),
        window_menu(mtm, &app),
        help_menu(mtm, &app),
    ] {
        add_submenu(mtm, &main_menu, &menu);
    }
    main_menu
}

/// SnipDiff のメニュー。
fn app_menu(mtm: MainThreadMarker, app: &NSApplication) -> Retained<NSMenu> {
    let app_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("SnipDiff"));
    // About は NSApplication の標準のパネル。版と著作権は Info.plist から読む。
    app_menu.addItem(&menu_item(
        mtm,
        "SnipDiff について",
        sel!(orderFrontStandardAboutPanel:),
        "",
    ));
    // Sparkle を読み込めたときだけ選べる（開発中の実行と台本のビルドには Sparkle がない）。
    app_menu.addItem(&menu_item(mtm, "更新を確認…", sel!(checkForUpdates:), ""));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&menu_item(mtm, "設定…", sel!(showPreferences:), ","));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let services = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("サービス"));
    add_submenu(mtm, &app_menu, &services);
    app.setServicesMenu(Some(&services));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&menu_item(mtm, "SnipDiff を非表示", sel!(hide:), "h"));
    let hide_others = menu_item(mtm, "ほかを非表示", sel!(hideOtherApplications:), "h");
    hide_others
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Option | NSEventModifierFlags::Command);
    app_menu.addItem(&hide_others);
    app_menu.addItem(&menu_item(
        mtm,
        "すべてを表示",
        sel!(unhideAllApplications:),
        "",
    ));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&menu_item(mtm, "SnipDiff を終了", sel!(terminate:), "q"));
    app_menu
}

/// 編集メニュー。
fn edit_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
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
    edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_find(mtm, &edit_menu);
    // 以下はアプリのデリゲートが受ける（設計書 9 章）。
    edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let paste_replace = menu_item(mtm, "貼り付けて置換", sel!(pasteReplace:), "v");
    paste_replace.setKeyEquivalentModifierMask(
        NSEventModifierFlags::Control | NSEventModifierFlags::Command,
    );
    edit_menu.addItem(&paste_replace);
    // 項目のタグを chrome::SIDES の添字にする（入力ペインの上のバーの貼り付けと同じ）。
    for (tag, title) in (0..).zip(["Before に貼り付けて置換", "After に貼り付けて置換"])
    {
        let item = menu_item(mtm, title, sel!(pasteReplaceSide:), "");
        item.setTag(tag);
        edit_menu.addItem(&item);
    }
    edit_menu.addItem(&menu_item(mtm, "クリア", sel!(clearInputs:), "k"));
    edit_menu.addItem(&menu_item(mtm, "左右を入れ替え", sel!(swapInputs:), "K"));
    edit_menu
}

/// 表示メニュー。
fn view_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let view_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("表示"));
    add_view_modes(mtm, &view_menu);
    view_menu.addItem(&menu_item(mtm, "Compact", sel!(toggleCompact:), "3"));
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    let language_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("言語"));
    // 項目のタグを chrome::LANGUAGES の添字にする。アクションはアプリのデリゲートが受ける。
    for (tag, language) in (0..).zip(chrome::LANGUAGES) {
        let title = language.map_or("Plain Text", Language::display_name);
        let item = menu_item(mtm, title, sel!(selectLanguage:), "");
        item.setTag(tag);
        language_menu.addItem(&item);
    }
    add_submenu(mtm, &view_menu, &language_menu);
    let theme_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("テーマ"));
    // 項目のタグを chrome::THEMES の添字にする（ツールバーのポップアップと同じ）。
    for (tag, theme) in (0..).zip(THEMES) {
        let item = menu_item(mtm, chrome::theme_title(theme), sel!(selectTheme:), "");
        item.setTag(tag);
        theme_menu.addItem(&item);
    }
    add_submenu(mtm, &view_menu, &theme_menu);
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_font_size(mtm, &view_menu);
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_change_navigation(mtm, &view_menu);
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    view_menu.addItem(&menu_item(mtm, "折りたたみを展開", sel!(expandFold:), ""));
    view_menu.addItem(&menu_item(mtm, "すべて展開", sel!(expandAllFolds:), ""));
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    view_menu.addItem(&menu_item(
        mtm,
        "差分パネルを最小化",
        sel!(toggleDiffMinimized:),
        "",
    ));
    view_menu.addItem(&menu_item(
        mtm,
        "差分を最大化",
        sel!(toggleDiffMaximized:),
        "",
    ));
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    // キーボードの利用者がマウスを置かずに説明を読むための項目（設計書 8 章）。入力ペインと差分ペインの
    // テキストビュー（SnipTextView）が受ける。キーは割り当てない（標準の操作と重ならないキーがない）。
    view_menu.addItem(&menu_item(
        mtm,
        "カーソル位置の文字の説明を表示",
        sel!(showCharacterDescription:),
        "",
    ));
    view_menu.addItem(&NSMenuItem::separatorItem(mtm));
    // ウィンドウが受ける標準のアクション。キーは macOS の標準の ⌃⌘F。
    let full_screen = menu_item(mtm, "フルスクリーンにする", sel!(toggleFullScreen:), "f");
    full_screen.setKeyEquivalentModifierMask(
        NSEventModifierFlags::Control | NSEventModifierFlags::Command,
    );
    view_menu.addItem(&full_screen);
    view_menu
}

/// ウィンドウメニュー。
fn window_menu(mtm: MainThreadMarker, app: &NSApplication) -> Retained<NSMenu> {
    let window_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("ウィンドウ"));
    window_menu.addItem(&menu_item(mtm, "しまう", sel!(performMiniaturize:), "m"));
    window_menu.addItem(&menu_item(mtm, "拡大／縮小", sel!(performZoom:), ""));
    window_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_focus_targets(mtm, &window_menu);
    window_menu.addItem(&NSMenuItem::separatorItem(mtm));
    window_menu.addItem(&menu_item(
        mtm,
        "すべてを手前に移動",
        sel!(arrangeInFront:),
        "",
    ));
    // AppKit がウィンドウの一覧を足す。
    app.setWindowsMenu(Some(&window_menu));
    window_menu
}

/// ヘルプメニュー。
fn help_menu(mtm: MainThreadMarker, app: &NSApplication) -> Retained<NSMenu> {
    let help_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("ヘルプ"));
    help_menu.addItem(&menu_item(
        mtm,
        "キーボードショートカット一覧",
        sel!(showShortcuts:),
        "",
    ));
    help_menu.addItem(&menu_item(
        mtm,
        "このバージョンの変更点",
        sel!(showWhatsNew:),
        "",
    ));
    // AppKit がメニューの項目の検索欄を足す。
    app.setHelpMenu(Some(&help_menu));
    help_menu
}

/// ウィンドウ > Before へ移動 / After へ移動 / 差分へ移動（タグの順）。
const FOCUS_TARGETS: [(&str, FocusTarget, &str); 3] = [
    ("Before へ移動", FocusTarget::Input(Side::Original), "1"),
    ("After へ移動", FocusTarget::Input(Side::Modified), "2"),
    ("差分へ移動", FocusTarget::Diff, "3"),
];

/// ウィンドウ > Before へ移動 / After へ移動 / 差分へ移動。キーは ⌥⌘1 / ⌥⌘2 / ⌥⌘3（⌘1〜⌘3 は表示の形）。
fn add_focus_targets(mtm: MainThreadMarker, menu: &NSMenu) {
    for (tag, (title, _, key)) in (0..).zip(FOCUS_TARGETS) {
        let item = menu_item(mtm, title, sel!(focusPane:), key);
        item.setKeyEquivalentModifierMask(
            NSEventModifierFlags::Option | NSEventModifierFlags::Command,
        );
        item.setTag(tag);
        menu.addItem(&item);
    }
}

/// ウィンドウ > Before へ移動 / After へ移動 / 差分へ移動。`tag` は `FOCUS_TARGETS` の添字。
pub(crate) fn focus_pane(state: &AppState, tag: isize) {
    let Some((_, target, _)) = chrome::item_at(&FOCUS_TARGETS, tag) else {
        crate::diag::log!("移動先のタグが不正: {tag}");
        return;
    };
    if let Some(window) = state.window.get() {
        window.focus_pane(target);
    }
}

/// SnipDiff > 更新を確認…。案内のシートの間（Sparkle をまだ始めていない）に選んだら、ここで始める。
pub(crate) fn check_for_updates(state: &AppState, mtm: MainThreadMarker) {
    start_updater(state, mtm);
    if let Some(updater) = state.updater.get() {
        updater.check_now();
    }
}

/// ヘルプ > キーボードショートカット一覧。
pub(crate) fn show_shortcuts(mtm: MainThreadMarker) {
    shortcuts::show(mtm);
}

/// ヘルプ > このバージョンの変更点。
pub(crate) fn show_whats_new(mtm: MainThreadMarker) {
    whats_new::show(mtm);
}

/// 表示の形の項目（タグの順）。キーは現行と同じ ⌘1 / ⌘2。
const VIEW_MODES: [(&str, ViewMode, &str); 2] = [
    ("Unified", ViewMode::Unified, "1"),
    ("Side by Side", ViewMode::SideBySide, "2"),
];

/// 表示 > Unified / Side by Side。今の表示の形に印を付ける。
fn add_view_modes(mtm: MainThreadMarker, menu: &NSMenu) {
    for (tag, (title, _, key)) in (0..).zip(VIEW_MODES) {
        let item = menu_item(mtm, title, sel!(selectViewMode:), key);
        item.setTag(tag);
        menu.addItem(&item);
    }
}

/// 表示 > Unified / Side by Side が選ばれた。`tag` は `VIEW_MODES` の添字。
pub(crate) fn select_view_mode(state: &AppState, tag: isize) {
    let Some(&(_, mode, _)) = usize::try_from(tag)
        .ok()
        .and_then(|tag| VIEW_MODES.get(tag))
    else {
        crate::diag::log!("表示の形のタグが不正: {tag}");
        return;
    };
    if let Some(window) = state.window.get() {
        window.set_view_mode(mode);
    }
}

/// 表示 > Unified / Side by Side の項目に印を付けるか（実際に出している表示の形か。幅が狭くて
/// Unified で出している間は、Side by Side を選んでいても Unified に印を付ける）。
pub(crate) fn view_mode_checked(state: &AppState, tag: isize) -> bool {
    let current = state
        .window
        .get()
        .map(|window| window.displayed_view_mode());
    usize::try_from(tag)
        .ok()
        .and_then(|tag| VIEW_MODES.get(tag))
        .is_some_and(|&(_, mode, _)| Some(mode) == current)
}

/// 表示 > Compact と、差分パネルのヘッダーのチェックボックス。
pub(crate) fn toggle_compact(state: &AppState) {
    if let Some(window) = state.window.get() {
        window.toggle_compact();
    }
}

/// 表示 > Compact に印を付けるか。
pub(crate) fn compact_checked(state: &AppState) -> bool {
    state.window.get().is_some_and(|window| window.compact())
}

/// 表示 > 折りたたみを展開。
pub(crate) fn expand_fold(state: &AppState) {
    if let Some(window) = state.window.get() {
        window.expand_fold_at_caret();
    }
}

/// 表示 > すべて展開。
pub(crate) fn expand_all_folds(state: &AppState) {
    if let Some(window) = state.window.get() {
        window.expand_all_folds();
    }
}

/// 表示 > 文字を大きく / 小さく / 標準の大きさに（設計書 13 章。現行の Chromium のズームの代わりに、
/// 4 枚のペインの文字の大きさを変える）。
///
/// ⌘+ は US 配列では ⇧⌘= なので、⇧ なしの ⌘= もメニューに出さない項目で受ける（Chromium のズームと
/// 同じ割り当て）。
fn add_font_size(mtm: MainThreadMarker, menu: &NSMenu) {
    menu.addItem(&menu_item(mtm, "文字を大きく", sel!(largerFontSize:), "+"));
    let alternate = menu_item(mtm, "文字を大きく", sel!(largerFontSize:), "=");
    alternate.setHidden(true);
    alternate.setAllowsKeyEquivalentWhenHidden(true);
    menu.addItem(&alternate);
    menu.addItem(&menu_item(mtm, "文字を小さく", sel!(smallerFontSize:), "-"));
    menu.addItem(&menu_item(
        mtm,
        "文字を標準の大きさに",
        sel!(defaultFontSize:),
        "0",
    ));
}

/// 表示 > 文字を大きく / 小さく / 標準の大きさに。`None` は標準。
pub(crate) fn resize_font(state: &AppState, larger: Option<bool>) {
    if let Some(window) = state.window.get() {
        window.resize_font(larger);
    }
}

/// 表示 > 差分パネルを最小化 / 差分を最大化。
pub(crate) fn toggle_diff_panel(state: &AppState, layout: PanelLayout) {
    let Some(window) = state.window.get() else {
        return;
    };
    match layout {
        PanelLayout::DiffMinimized => window.toggle_diff_minimized(),
        PanelLayout::DiffMaximized => window.toggle_diff_maximized(),
        PanelLayout::Split => {}
    }
}

/// 表示 > 差分パネルを最小化 / 差分を最大化 の印を付けるか（その畳み方になっているか）。
pub(crate) fn panel_checked(state: &AppState, action: Sel) -> bool {
    let layout = state
        .window
        .get()
        .map_or(PanelLayout::Split, |window| window.panel_layout());
    (action == sel!(toggleDiffMinimized:) && layout == PanelLayout::DiffMinimized)
        || (action == sel!(toggleDiffMaximized:) && layout == PanelLayout::DiffMaximized)
}

/// 表示 > 次の変更 / 前の変更（設計書 13 章）。
///
/// キーは Monaco の差分エディタと同じ F7 / ⇧F7。F7 は fn が要るキーボードがあるので、⌥⌘↓ / ⌥⌘↑ も
/// 割り当てる。こちらはメニューに出さない項目にして、キーだけを受ける。
fn add_change_navigation(mtm: MainThreadMarker, menu: &NSMenu) {
    let items = [
        (
            "次の変更",
            sel!(nextChange:),
            NSEventModifierFlags::empty(),
            NSDownArrowFunctionKey,
        ),
        (
            "前の変更",
            sel!(previousChange:),
            NSEventModifierFlags::Shift,
            NSUpArrowFunctionKey,
        ),
    ];
    for (title, action, f7_modifiers, arrow) in items {
        let item = menu_item(mtm, title, action, &function_key(NSF7FunctionKey));
        item.setKeyEquivalentModifierMask(f7_modifiers);
        menu.addItem(&item);
        let alternate = menu_item(mtm, title, action, &function_key(arrow));
        alternate.setKeyEquivalentModifierMask(
            NSEventModifierFlags::Option | NSEventModifierFlags::Command,
        );
        alternate.setHidden(true);
        alternate.setAllowsKeyEquivalentWhenHidden(true);
        menu.addItem(&alternate);
    }
}

/// ファンクションキーと矢印キーのキー（AppKit の私用領域の文字）を、メニューのキーの文字列にする。
fn function_key(code: u32) -> String {
    char::from_u32(code).map_or_else(String::new, String::from)
}

/// 表示 > 次の変更 / 前の変更。
pub(crate) fn go_to_change(state: &AppState, direction: Direction) {
    if let Some(window) = state.window.get() {
        window.go_to_change(direction);
    }
}

/// 表示 > 言語 の項目か、ステータスバーの言語が選ばれた。`tag` は `chrome::LANGUAGES` の添字。
pub(crate) fn select_language(state: &AppState, tag: isize) {
    let Some(language) = chrome::item_at(&chrome::LANGUAGES, tag) else {
        crate::diag::log!("言語のタグが不正: {tag}");
        return;
    };
    if let Some(window) = state.window.get() {
        window.set_language(language);
    }
}

/// 表示 > 言語 の項目に、選んでいる言語の印を付ける。項目は常に選べる。
pub(crate) fn language_checked(state: &AppState, tag: isize) -> bool {
    let current = state.window.get().and_then(|window| window.language());
    chrome::item_at(&chrome::LANGUAGES, tag).is_some_and(|language| language == current)
}

/// 編集 > 貼り付けて置換。キーボードの入力を受けている入力ペインの全文を、利用者のクリップボードの
/// 文字列で置き換える。
pub(crate) fn paste_replace_focused(state: &AppState) {
    if let Some(window) = state.window.get()
        && let Some(side) = window.focused_input()
    {
        window.paste_replace(side, &NSPasteboard::generalPasteboard());
    }
}

/// 編集 > Before / After に貼り付けて置換か、入力ペインの上の貼り付け。`tag` は `chrome::SIDES` の添字。
pub(crate) fn paste_replace_side(state: &AppState, tag: isize) {
    let Some(side) = side_of(tag) else {
        return;
    };
    if let Some(window) = state.window.get() {
        window.paste_replace(side, &NSPasteboard::generalPasteboard());
    }
}

/// 編集 > クリアか、ツールバーのクリア。両側を空にする。
pub(crate) fn clear_inputs(state: &AppState) {
    if let Some(window) = state.window.get() {
        window.clear(None);
    }
}

/// 入力ペインの上のクリア。その側だけを空にする。
pub(crate) fn clear_input(state: &AppState, tag: isize) {
    let Some(side) = side_of(tag) else {
        return;
    };
    if let Some(window) = state.window.get() {
        window.clear(Some(side));
    }
}

/// 入力ペインの上の改行コードが選ばれた。`side_tag` はポップアップのタグ、`eol_tag` は選んだ項目のタグ。
pub(crate) fn select_eol(state: &AppState, side_tag: isize, eol_tag: isize) {
    let (Some(side), Some(eol)) = (side_of(side_tag), chrome::item_at(&chrome::EOLS, eol_tag))
    else {
        crate::diag::log!("改行コードのタグが不正: {side_tag}, {eol_tag}");
        return;
    };
    if let Some(window) = state.window.get() {
        window.select_eol(side, eol);
    }
}

/// ツールバーの空白無視。
pub(crate) fn toggle_ignore_whitespace(state: &AppState) {
    if let Some(window) = state.window.get() {
        window.toggle_ignore_whitespace();
    }
}

/// ツールバーの折り返し。
pub(crate) fn toggle_word_wrap(state: &AppState) {
    if let Some(window) = state.window.get() {
        window.toggle_word_wrap();
    }
}

/// 表示 > テーマ の項目か、ツールバーのテーマ。`tag` は `chrome::THEMES` の添字。設定ウィンドウで
/// 選んだときと同じく、設定に保存する（テーマの正本は設定。設計書 2.2 節）。
pub(crate) fn select_theme(state: &AppState, mtm: MainThreadMarker, tag: isize) {
    let Some(theme) = chrome::item_at(&THEMES, tag) else {
        crate::diag::log!("テーマのタグが不正: {tag}");
        return;
    };
    change_setting(state, mtm, Change::Theme(theme));
}

/// 表示 > テーマ の項目に、選んでいるテーマの印を付ける。
pub(crate) fn theme_checked(state: &AppState, tag: isize) -> bool {
    chrome::item_at(&THEMES, tag) == Some(state.settings.borrow().theme)
}

/// SnipDiff > 設定…（⌘,）。
pub(crate) fn show_preferences(state: &AppState, mtm: MainThreadMarker) {
    // 案内のシートの間に開いても、更新機能が使えるかを正しく出せるよう、先に Sparkle を始める。
    start_updater(state, mtm);
    let preferences = state.preferences.get_or_init(|| {
        let preferences = Preferences::new(mtm, state.updater.get().is_some());
        // 台本の透明なモードでは、設定ウィンドウも利用者の画面に出さない。
        #[cfg(feature = "e2e-driver")]
        crate::e2e::hide_window_if_requested(preferences.window());
        preferences
    });
    preferences.show(&state.settings.borrow());
    preferences.window().makeKeyAndOrderFront(None);
}

/// 設定ウィンドウの部品で値を変えた。`sender` はその部品。
pub(crate) fn change_preference(state: &AppState, mtm: MainThreadMarker, sender: &AnyObject) {
    let Some(change) = preferences::change_of(sender) else {
        crate::diag::log!("設定ウィンドウの部品の値を読めなかった");
        return;
    };
    change_setting(state, mtm, change);
}

/// ステータスバーで表示の設定を変えた。今の比較だけを変え、設定ファイルには書かない（現行のフッターと同じ）。
pub(crate) fn change_session_option(state: &AppState, sender: &AnyObject) {
    let Some(command) = chrome::status_command(sender) else {
        crate::diag::log!("ステータスバーの部品の値を読めなかった");
        return;
    };
    if let Some(window) = state.window.get() {
        window.change_option(command);
    }
}

/// 設定を 1 項目変えて保存し、アプリと今のセッションに反映する（設計書 11 章）。
fn change_setting(state: &AppState, mtm: MainThreadMarker, change: Change) {
    let commands = state.settings.borrow_mut().change(change);
    let touched = Touched {
        theme: matches!(change, Change::Theme(_)),
        auto_update: matches!(change, Change::AutoUpdate(_)),
    };
    settings_changed(state, mtm, touched, &commands);
}

/// 設定ウィンドウの「デフォルトに戻す…」。シートで確かめてから、そのタブの項目を既定値に戻す
/// （設計書 9 章・11 章）。
pub(crate) fn confirm_reset(state: &AppState, mtm: MainThreadMarker, sender: &AnyObject) {
    let Some(scope) = preferences::reset_scope_of(sender) else {
        crate::diag::log!("「デフォルトに戻す」のボタンのタグが不正");
        return;
    };
    let Some(preferences) = state.preferences.get() else {
        return;
    };
    preferences.confirm_reset(mtm, scope, move || {
        // 状態はアプリのデリゲートが終了まで持つ。シートを閉じたときに取り出す。
        if ffi::app_delegate::with_state(mtm, |state| reset_settings(state, mtm, scope)).is_none() {
            crate::diag::log!("設定を戻す前に、アプリの状態を取り出せなかった");
        }
    });
}

/// `scope` のタブの項目を既定値に戻して保存し、アプリと今のセッションに反映する。
fn reset_settings(state: &AppState, mtm: MainThreadMarker, scope: ResetScope) {
    let commands = state.settings.borrow_mut().reset(scope);
    let general = scope == ResetScope::General;
    let touched = Touched {
        theme: general,
        auto_update: general,
    };
    settings_changed(state, mtm, touched, &commands);
}

/// 設定のうち、セッションの外に反映するもののどれを変えたか。
#[derive(Clone, Copy)]
struct Touched {
    theme: bool,
    auto_update: bool,
}

/// 設定を変えた後に、保存し、アプリ・今のセッション（`commands`）・設定ウィンドウに反映する。
fn settings_changed(
    state: &AppState,
    mtm: MainThreadMarker,
    touched: Touched,
    commands: &[Command],
) {
    let settings = state.settings.borrow();
    if let Some(store) = state.store.get() {
        store.save(&settings);
    }
    let (theme, auto_update) = (settings.theme, settings.auto_update);
    let defaults = settings.session_defaults();
    drop(settings);
    if touched.theme {
        ffi::controls::set_app_appearance(mtm, chrome::theme_dark(theme));
        if let Some(window) = state.window.get() {
            window.show_theme(chrome::tag_of(&THEMES, &theme));
        }
    }
    if touched.auto_update
        && let Some(updater) = state.updater.get()
    {
        updater.set_automatically_checks(auto_update);
    }
    if !commands.is_empty()
        && let Some(window) = state.window.get()
    {
        window.apply_changed_default(&defaults, commands);
    }
    // メニューやツールバーで変えたときも、開いている設定ウィンドウの表示を合わせる。
    if let Some(preferences) = state.preferences.get() {
        preferences.show(&state.settings.borrow());
    }
}

#[cfg(feature = "e2e-driver")]
impl AppState {
    /// 今の設定（台本用）。
    pub(crate) fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    /// 設定ウィンドウ（台本用）。まだ開いていなければ `None`。
    pub(crate) fn preferences(&self) -> Option<&Preferences> {
        self.preferences.get()
    }

    /// Sparkle を読み込めたか（台本用）。
    pub(crate) fn updater_available(&self) -> bool {
        self.updater.get().is_some()
    }

    /// Sparkle を始めようとしたか（台本用）。
    pub(crate) fn updater_started(&self) -> bool {
        self.updater_started.get()
    }
}

/// 終了の直前。まだ書いていない設定の変更を書く。
pub(crate) fn will_terminate(state: &AppState) {
    if let Some(store) = state.store.get() {
        store.flush();
    }
}

fn side_of(tag: isize) -> Option<Side> {
    let side = chrome::item_at(&chrome::SIDES, tag);
    if side.is_none() {
        crate::diag::log!("左右のタグが不正: {tag}");
    }
    side
}

/// 編集 > 左右を入れ替え。
pub(crate) fn swap_inputs(state: &AppState) {
    if let Some(window) = state.window.get() {
        window.swap();
    }
}

/// アプリのデリゲートが受けるメニューとツールバーの項目を、今選べるか。
///
/// 貼り付けて置換はペーストボードに文字列があるときだけ、クリアと入替はどちらかの入力に文字が
/// あるときだけ選べる（何も変わらない操作を取り消しに積まない）。次の変更 / 前の変更は、表示中の差分に
/// 変更があるときだけ選べる。文字の大きさは、変わらないとき（端の大きさ・標準のとき）は選べない。
pub(crate) fn item_enabled(state: &AppState, action: Sel) -> bool {
    if action == sel!(checkForUpdates:) {
        // まだ始めていなければ、選んだときに始める。
        return !state.updater_started.get() || state.updater.get().is_some_and(Updater::can_check);
    }
    let Some(window) = state.window.get() else {
        return false;
    };
    let has_string = || ffi::pasteboard::has_string(&NSPasteboard::generalPasteboard());
    if action == sel!(pasteReplace:) {
        window.focused_input().is_some() && has_string()
    } else if action == sel!(pasteReplaceSide:) {
        has_string()
    } else if action == sel!(largerFontSize:) {
        window.can_resize_font(true)
    } else if action == sel!(smallerFontSize:) {
        window.can_resize_font(false)
    } else if action == sel!(defaultFontSize:) {
        !window.has_default_font_size()
    } else if action == sel!(expandFold:) || action == sel!(expandAllFolds:) {
        window.has_folds()
    } else if action == sel!(nextChange:) || action == sel!(previousChange:) {
        window.has_changes()
    } else if action == sel!(clearInputs:) || action == sel!(swapInputs:) {
        window.has_input()
    } else {
        true
    }
}

fn menu_item(mtm: MainThreadMarker, title: &str, action: Sel, key: &str) -> Retained<NSMenuItem> {
    ffi::appkit::new_menu_item(mtm, title, action, key)
}

/// 編集 > 検索（設計書 9 章・10 章）。キーボードの入力を受けているテキストビューが、スクロールビューの
/// find bar で受ける。入力ペインでも差分ペインでも選べる。項目のタグは `NSTextFinderAction` の値。
fn add_find(mtm: MainThreadMarker, menu: &NSMenu) {
    let find_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("検索"));
    for (title, key, action) in [
        ("検索…", "f", NSTextFinderAction::ShowFindInterface),
        ("次を検索", "g", NSTextFinderAction::NextMatch),
        // 大文字の G は Shift 付きの ⌘G として扱われる。
        ("前を検索", "G", NSTextFinderAction::PreviousMatch),
        (
            "選択部分を検索に使用",
            "e",
            NSTextFinderAction::SetSearchString,
        ),
    ] {
        let item = menu_item(mtm, title, sel!(performTextFinderAction:), key);
        item.setTag(action.0);
        find_menu.addItem(&item);
    }
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str("検索"));
    item.setSubmenu(Some(&find_menu));
    menu.addItem(&item);
}

fn add_submenu(mtm: MainThreadMarker, parent: &NSMenu, submenu: &NSMenu) {
    let item = NSMenuItem::new(mtm);
    // メニューの中のサブメニュー（言語・テーマ・サービス）は、項目の名前がそのまま見出しになる。
    item.setTitle(&submenu.title());
    item.setSubmenu(Some(submenu));
    parent.addItem(&item);
}
