//! `menus` の台本: SnipDiff・表示・ウィンドウ・ヘルプのメニュー（設計書 9 章）。
//!
//! ウィンドウメニューのキー（⌥⌘1〜⌥⌘3）で入力が移ること（畳んだペインは戻してから移ること）、表示
//! メニューのテーマとツールバーのポップアップが互いに合うこと、キーボードショートカット一覧がメニューの
//! キーを載せることを確かめる。表示と編集のメニューのキー（⌘1〜⌘3・⌘K・⇧⌘K）を実際の打鍵と同じ経路で
//! 押し、⌘ のない数字はメニューの操作にならないことも見る。メニューの登録（ウィンドウ・ヘルプ・
//! サービス）と、AppKit の文言（テキストビューの右クリックのメニュー）が日本語になることも見る。

use std::collections::VecDeque;

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::sel;
use objc2_app_kit::{
    NSApplication, NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSEventType, NSMenu,
    NSMenuItem, NSView,
};
use objc2_foundation::{MainThreadMarker, NSBundle, NSIsEmptyRect, NSPoint, ns_string};
use snipdiff_core::session::ViewMode;
use snipdiff_core::view::Side;

use super::view::{
    MenuKey, click_menu_item, expect_key_handled, expect_key_unhandled, find_menu_item, paste,
    press, read, read_inputs,
};
use super::{SETTLE, after, metric, report_check, terminate};
use crate::chrome::THEMES;
use crate::ffi;
use crate::shortcuts;
use crate::window::{PanelLayout, WindowController, with_current};

const LEFT: &str = "one\ntwo\nthree\n";
const RIGHT: &str = "one\n2\nthree\nfour\n";

/// キーボードの入力を受けているはずのペイン。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Input(Side),
    Diff(Side),
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Setup,
    /// メインメニューのキーの照合にキーを渡す。
    Press(MenuKey),
    /// メニューの項目を実行してから、キーを渡す。
    ClickThenPress(Sel, MenuKey),
    /// 表示 > テーマ の項目を実行する。値は `THEMES` の添字。
    ThemeMenu(isize),
    /// ツールバーのテーマのポップアップで選ぶ。
    ThemePopup(isize),
    ShowShortcuts,
}

#[derive(Clone, Copy, Debug)]
enum Expect {
    Registered,
    Focus(Focus),
    /// 表示の形と Compact。
    View(ViewMode, bool),
    /// メニューがキーを受けず、表示の形も入力も変わらない。
    Unhandled,
    /// 左右の入力の文字列。
    Texts([&'static str; 2]),
    Theme(isize),
    Shortcuts,
}

struct Step {
    name: &'static str,
    action: Action,
    expect: Expect,
}

const fn step(name: &'static str, action: Action, expect: Expect) -> Step {
    Step {
        name,
        action,
        expect,
    }
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let digit = MenuKey::OptionCommandDigit;
    let steps = [
        step("MENUS_SETUP", Action::Setup, Expect::Registered),
        step(
            "MENUS_FOCUS_BEFORE",
            Action::Press(digit(1)),
            Expect::Focus(Focus::Input(Side::Original)),
        ),
        // 左右に並べているので、Before から移ると左の差分ペインに入る。
        step(
            "MENUS_FOCUS_DIFF_LEFT",
            Action::Press(digit(3)),
            Expect::Focus(Focus::Diff(Side::Original)),
        ),
        step(
            "MENUS_FOCUS_AFTER",
            Action::Press(digit(2)),
            Expect::Focus(Focus::Input(Side::Modified)),
        ),
        step(
            "MENUS_FOCUS_DIFF_RIGHT",
            Action::Press(digit(3)),
            Expect::Focus(Focus::Diff(Side::Modified)),
        ),
        // 差分パネルを畳むと入力は Before に移る。⌥⌘3 で元の高さに戻してから左の差分ペインに入る。
        step(
            "MENUS_FOCUS_RESTORES_DIFF",
            Action::ClickThenPress(sel!(toggleDiffMinimized:), digit(3)),
            Expect::Focus(Focus::Diff(Side::Original)),
        ),
        // 入力側を畳んだまま ⌥⌘2 を押すと、元の高さに戻してから After に入る。
        step(
            "MENUS_FOCUS_RESTORES_INPUT",
            Action::ClickThenPress(sel!(toggleDiffMaximized:), digit(2)),
            Expect::Focus(Focus::Input(Side::Modified)),
        ),
        step(
            "MENUS_KEY_UNIFIED",
            Action::Press(MenuKey::CommandDigit(1)),
            Expect::View(ViewMode::Unified, false),
        ),
        step(
            "MENUS_KEY_SIDE_BY_SIDE",
            Action::Press(MenuKey::CommandDigit(2)),
            Expect::View(ViewMode::SideBySide, false),
        ),
        step(
            "MENUS_KEY_COMPACT",
            Action::Press(MenuKey::CommandDigit(3)),
            Expect::View(ViewMode::SideBySide, true),
        ),
        step(
            "MENUS_KEY_COMPACT_OFF",
            Action::Press(MenuKey::CommandDigit(3)),
            Expect::View(ViewMode::SideBySide, false),
        ),
        // ⌘ のない 1 は、メニューの操作にならない（入力の文字になる）。
        step(
            "MENUS_KEY_WITHOUT_COMMAND",
            Action::Press(MenuKey::Digit(1)),
            Expect::Unhandled,
        ),
        step(
            "MENUS_KEY_SWAP",
            Action::Press(MenuKey::ShiftCommandK),
            Expect::Texts([RIGHT, LEFT]),
        ),
        step(
            "MENUS_KEY_CLEAR",
            Action::Press(MenuKey::CommandK),
            Expect::Texts(["", ""]),
        ),
        step("MENUS_THEME_DARK", Action::ThemeMenu(2), Expect::Theme(2)),
        step("MENUS_THEME_POPUP", Action::ThemePopup(1), Expect::Theme(1)),
        step("MENUS_THEME_SYSTEM", Action::ThemeMenu(0), Expect::Theme(0)),
        step("MENUS_SHORTCUTS", Action::ShowShortcuts, Expect::Shortcuts),
    ];
    run(steps.into(), true);
}

fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    with_current(|controller| perform(controller, step.action));
    after(SETTLE, move || {
        let expect = step.expect;
        let result = read(move |controller| check(controller, expect))
            .unwrap_or_else(|| Err("ウィンドウがない".to_owned()));
        if let Err(reason) = &result {
            crate::diag::log!("{}: {reason}", step.name);
        }
        report_check(step.name, result.is_ok());
        run(steps, passed && result.is_ok());
    });
}

fn perform(controller: &WindowController, action: Action) {
    match action {
        Action::Setup => {
            paste(controller, Side::Original, LEFT);
            paste(controller, Side::Modified, RIGHT);
            controller.set_view_mode(ViewMode::SideBySide);
        }
        Action::Press(key) => press(controller, key),
        Action::ClickThenPress(action, key) => {
            if !click_menu_item(action) {
                crate::diag::log!("メニューの項目を実行できなかった: {action:?}");
            }
            press(controller, key);
        }
        Action::ThemeMenu(tag) => {
            if !perform_nested_item(sel!(selectTheme:), tag) {
                crate::diag::log!("表示 > テーマ の項目を実行できなかった: {tag}");
            }
        }
        Action::ThemePopup(tag) => {
            let popup = controller.toolbar().theme_popup();
            popup.selectItemWithTag(tag);
            let sent =
                MainThreadMarker::new().is_some_and(|mtm| ffi::controls::send_action(mtm, popup));
            if !sent {
                crate::diag::log!("テーマのポップアップのアクションが受け手に届かなかった");
            }
        }
        Action::ShowShortcuts => {
            if !click_menu_item(sel!(showShortcuts:)) {
                crate::diag::log!("ヘルプ > キーボードショートカット一覧 を実行できなかった");
            }
        }
    }
}

fn check(controller: &WindowController, expect: Expect) -> Result<(), String> {
    match expect {
        Expect::Registered => expect_registered(controller),
        Expect::Focus(focus) => expect_focus(controller, focus),
        Expect::View(mode, compact) => {
            expect_key_handled()?;
            expect_view(controller, mode, compact)
        }
        Expect::Unhandled => {
            expect_key_unhandled()?;
            expect_view(controller, ViewMode::SideBySide, false)?;
            expect_texts(controller, [LEFT, RIGHT])
        }
        Expect::Texts(texts) => {
            expect_key_handled()?;
            expect_texts(controller, texts)
        }
        Expect::Theme(tag) => expect_theme(controller, tag),
        Expect::Shortcuts => {
            let result = expect_shortcuts();
            shortcuts::close();
            result
        }
    }
}

fn expect_view(controller: &WindowController, mode: ViewMode, compact: bool) -> Result<(), String> {
    let options = controller.session_options();
    if options.view_mode == mode && options.compact == compact {
        Ok(())
    } else {
        Err(format!(
            "表示が違う: 期待 {mode:?}・Compact {compact}、実際 {:?}・Compact {}",
            options.view_mode, options.compact
        ))
    }
}

fn expect_texts(controller: &WindowController, expected: [&str; 2]) -> Result<(), String> {
    let texts = read_inputs(controller);
    if texts == expected {
        Ok(())
    } else {
        Err(format!("入力が違う: 期待 {expected:?}、実際 {texts:?}"))
    }
}

/// サブメニューの中の項目（`action` と `tag`）を、クリックしたときと同じく検証してから実行する。
pub(super) fn perform_nested_item(action: Sel, tag: isize) -> bool {
    let Some((menu, item)) = nested_item(action, tag) else {
        return false;
    };
    if !item.isEnabled() {
        return false;
    }
    menu.performActionForItemAtIndex(menu.indexOfItem(&item));
    true
}

/// サブメニューもたどって `action` と `tag` の項目を探し、入っているメニューと一緒に返す。メニューを
/// 開いたときと同じく、先にそのメニューの項目の検証を走らせる。
fn nested_item(action: Sel, tag: isize) -> Option<(Retained<NSMenu>, Retained<NSMenuItem>)> {
    fn find(
        menu: Retained<NSMenu>,
        action: Sel,
        tag: isize,
    ) -> Option<(Retained<NSMenu>, Retained<NSMenuItem>)> {
        let items = menu.itemArray();
        if let Some(item) = items
            .iter()
            .find(|item| item.action() == Some(action) && item.tag() == tag)
        {
            menu.update();
            return Some((menu, item));
        }
        items
            .iter()
            .filter_map(|item| item.submenu())
            .find_map(|submenu| find(submenu, action, tag))
    }
    let mtm = MainThreadMarker::new()?;
    find(
        NSApplication::sharedApplication(mtm).mainMenu()?,
        action,
        tag,
    )
}

/// メニューの登録・項目の置き場所・AppKit の文言の言語。
fn expect_registered(controller: &WindowController) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
    let app = NSApplication::sharedApplication(mtm);
    let title = |menu: Option<Retained<NSMenu>>| menu.map(|menu| menu.title().to_string());
    let registered = [
        title(app.windowsMenu()),
        title(app.helpMenu()),
        title(app.servicesMenu()),
    ];
    let expected = ["ウィンドウ", "ヘルプ", "サービス"].map(|name| Some(name.to_owned()));
    if registered != expected {
        return Err(format!("登録したメニューが違う: {registered:?}"));
    }
    // 開発中と台本のビルドには Sparkle がないので、更新の確認は選べない。
    let (menu, index) = find_menu_item(sel!(checkForUpdates:)).ok_or("更新を確認…がない")?;
    menu.update();
    if menu.itemAtIndex(index).is_none_or(|item| item.isEnabled()) {
        return Err("Sparkle がないのに、更新を確認…を選べる".to_owned());
    }
    let (menu, _) =
        find_menu_item(sel!(showCharacterDescription:)).ok_or("文字の説明の項目がない")?;
    if menu.title().to_string() != "表示" {
        return Err(format!(
            "文字の説明の項目が表示メニューにない: {}",
            menu.title()
        ));
    }
    // AppKit はフルスクリーンの項目を自分でも足し、OS の版によってキーを 🌐F にして、こちらの ⌃⌘F を
    // メニューに出さない予備のキーにする。⌃⌘F が残り、見えている項目があるかを見る。選べるかは見ない
    // （透明なウィンドウではアプリが前面にならず、項目を検証するキーウィンドウがないため）。
    let full_screen = full_screen_items().ok_or("フルスクリーンの項目がない")?;
    let ours = full_screen.iter().any(|item| {
        item.keyEquivalent().to_string() == "f"
            && item.keyEquivalentModifierMask()
                == NSEventModifierFlags::Control | NSEventModifierFlags::Command
    });
    if !ours {
        return Err("フルスクリーンの ⌃⌘F がない".to_owned());
    }
    if !full_screen.iter().any(|item| !item.isHidden()) {
        return Err("フルスクリーンの見えている項目がない".to_owned());
    }
    expect_japanese_appkit(controller)
}

/// 表示メニューのフルスクリーンの項目（AppKit が足したものを含む）。項目の検証を走らせてから返す。
fn full_screen_items() -> Option<Vec<Retained<NSMenuItem>>> {
    let (menu, _) = find_menu_item(sel!(toggleFullScreen:))?;
    menu.update();
    Some(
        menu.itemArray()
            .iter()
            .filter(|item| item.action() == Some(sel!(toggleFullScreen:)))
            .collect(),
    )
}

/// AppKit が出す文言が日本語か。Info.plist で日本語を扱うと宣言しないと、AppKit の文言（右クリックの
/// メニュー・検索バー・Sparkle の画面）が開発言語の英語になる。
///
/// Info.plist のない起動（実行ファイルを直接起動したとき）は宣言を読めないので、確かめずにログに残す。
/// 配布物の宣言は scripts/verify-migration.sh が確かめる。
fn expect_japanese_appkit(controller: &WindowController) -> Result<(), String> {
    let bundle = NSBundle::mainBundle();
    if bundle
        .objectForInfoDictionaryKey(ns_string!("CFBundleLocalizations"))
        .is_none()
    {
        crate::diag::log!("Info.plist に言語の宣言がないので、AppKit の文言の言語は確かめない");
        return Ok(());
    }
    let preferred = bundle
        .preferredLocalizations()
        .firstObject()
        .map(|language| language.to_string());
    if preferred.as_deref() != Some("ja") {
        return Err(format!("アプリの言語が日本語でない: {preferred:?}"));
    }
    let view = &controller.input_pane(Side::Original).pane.view;
    let location = view.convertPoint_toView(NSPoint::new(4.0, 4.0), None);
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::RightMouseDown,
        location,
        NSEventModifierFlags::empty(),
        0.0,
        controller.window().windowNumber(),
        None,
        0,
        1,
        1.0,
    )
    .ok_or("右クリックのイベントを作れなかった")?;
    let menu = view
        .menuForEvent(&event)
        .ok_or("右クリックのメニューがない")?;
    let cut = menu
        .itemArray()
        .iter()
        .find(|item| item.action() == Some(sel!(cut:)))
        .map(|item| item.title().to_string());
    if cut.as_deref() == Some("カット") {
        Ok(())
    } else {
        Err(format!(
            "右クリックのメニューのカットが日本語でない: {cut:?}"
        ))
    }
}

fn expect_focus(controller: &WindowController, expected: Focus) -> Result<(), String> {
    expect_key_handled()?;
    let actual = controller
        .focused_input()
        .map(Focus::Input)
        .or_else(|| controller.focused_diff_pane().map(Focus::Diff));
    let layout = controller.panel_layout();
    if actual == Some(expected) && layout == PanelLayout::Split {
        Ok(())
    } else {
        Err(format!(
            "入力の場所が違う: 期待 {expected:?}、実際 {actual:?}、差分パネル {layout:?}"
        ))
    }
}

/// アプリの外観・ツールバーのポップアップ・表示メニューの印が、`tag` のテーマにそろっているか。
pub(super) fn expect_theme(controller: &WindowController, tag: isize) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
    let appearance = NSApplication::sharedApplication(mtm)
        .appearance()
        .map(|appearance| appearance.name().to_string());
    let expected_appearance = match tag {
        1 => Some("NSAppearanceNameAqua".to_owned()),
        2 => Some("NSAppearanceNameDarkAqua".to_owned()),
        _ => None,
    };
    let popup = controller.toolbar().theme_popup().selectedTag();
    let checks: Vec<bool> = (0..)
        .zip(THEMES)
        .map(|(item_tag, _)| {
            nested_item(sel!(selectTheme:), item_tag)
                .is_some_and(|(_, item)| item.state() == NSControlStateValueOn)
        })
        .collect();
    let expected_checks: Vec<bool> = (0..)
        .zip(THEMES)
        .map(|(item_tag, _)| item_tag == tag)
        .collect();
    if appearance != expected_appearance || popup != tag || checks != expected_checks {
        return Err(format!(
            "テーマがそろっていない: 外観 {appearance:?}、ポップアップ {popup}、メニューの印 {checks:?}"
        ));
    }
    // システムに従うときは、システムの今の外観で描かれていればよい（システムの設定は台本から変えない）。
    let dark = match tag {
        1 => false,
        2 => true,
        _ => ffi::color::is_dark(&NSApplication::sharedApplication(mtm).effectiveAppearance()),
    };
    expect_redrawn(controller, dark)
}

/// 自前で描くビューのうち見えているものが、どれも `dark` の外観で描き直されたか（設計書 6 章）。色は
/// すべて動的な `NSColor` なので、描き直されれば新しい外観の色になる。
fn expect_redrawn(controller: &WindowController, dark: bool) -> Result<(), String> {
    let mut views: Vec<(String, &NSView)> = Vec::new();
    for side in [Side::Original, Side::Modified] {
        let input = controller.input_pane(side);
        views.push((format!("入力 {side:?}"), &input.pane.view));
        views.push((format!("入力の行番号 {side:?}"), &input.gutter));
        views.push((
            format!("差分 {side:?}"),
            &controller.diff_text_pane(side).view,
        ));
        views.push((
            format!("差分の行番号 {side:?}"),
            controller.diff_gutter(side),
        ));
    }
    views.push(("概観".to_owned(), controller.overview_view()));
    let stale: Vec<String> = views
        .into_iter()
        .filter(|(_, view)| {
            !view.isHiddenOrHasHiddenAncestor() && !NSIsEmptyRect(view.visibleRect())
        })
        .filter_map(|(name, view)| {
            let drawn = super::drawn_dark(view);
            (drawn != Some(dark)).then(|| format!("{name}: {drawn:?}"))
        })
        .collect();
    if stale.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "外観 dark={dark} で描き直されていないビュー: {}",
            stale.join("、")
        ))
    }
}

/// 一覧が開き、メニューのキーを載せているか。
fn expect_shortcuts() -> Result<(), String> {
    let text = shortcuts::shown_text().ok_or("キーボードショートカット一覧が開いていない")?;
    let expected = [
        "Before へ移動\t⌥⌘1",
        "差分へ移動\t⌥⌘3",
        "貼り付けて置換\t⌃⌘V",
        "やり直す\t⇧⌘Z",
        "左右を入れ替え\t⇧⌘K",
        "検索 > 次を検索\t⌘G",
        "次の変更\tF7 / ⌥⌘↓",
        "前の変更\t⇧F7 / ⌥⌘↑",
        "文字を大きく\t⌘+\n",
        "ほかを非表示\t⌥⌘H",
        "SnipDiff を終了\t⌘Q",
    ];
    // フルスクリーンは、メニューに見えている項目のキー（OS の版によって 🌐F か ⌃⌘F）を載せる。
    let full_screen = full_screen_items()
        .into_iter()
        .flatten()
        .find(|item| !item.isHidden())
        .and_then(|item| {
            shortcuts::key_label(
                &item.keyEquivalent().to_string(),
                item.keyEquivalentModifierMask(),
            )
        })
        .map(|key| format!("フルスクリーンにする\t{key}\n"))
        .ok_or("フルスクリーンの見えている項目にキーがない")?;
    let missing: Vec<&str> = expected
        .into_iter()
        .chain([full_screen.as_str()])
        .filter(|line| !text.contains(line))
        .collect();
    if !missing.is_empty() {
        return Err(format!("一覧に載っていない: {missing:?}\n{text}"));
    }
    // キーのない項目・サービスのメニュー・AppKit が足す音声入力と絵文字の項目は載せない。
    for absent in [
        "システム",
        "サービス >",
        "キーボードショートカット一覧",
        "音声入力を開始",
        "絵文字と記号",
    ] {
        if text.contains(absent) {
            return Err(format!("一覧に載せない項目がある: {absent}"));
        }
    }
    Ok(())
}

fn finish(passed: bool) {
    metric("MENUS_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
