//! `settings` の台本: 設定ウィンドウと設定ファイル（設計書 9 章・11 章）。
//!
//! 部品は、利用者が選んだときと同じく値を変えてから、アクションをレスポンダーチェーンに送って動かす。
//! 変えた値が今のセッションとアプリに反映されるか、設定ファイルに書かれるか、メニューで変えた値が設定
//! ウィンドウに写るか、esc と ⌘W で閉じるかを見る。既定値を今のセッションに重ねる規則そのものは、core の
//! 単体テスト（`settings::tests`）で確かめる。
//!
//! 設定ファイルは `SNIPDIFF_E2E_CONFIG_DIR` の置き場に書く。空のディレクトリを渡す。開いただけでは
//! 書かないことを、ファイルがないことで確かめるため。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::sel;
use objc2_app_kit::{
    NSButton, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventModifierFlags,
    NSEventType, NSPopUpButton, NSTabViewController, NSWindow,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSString};
use snipdiff_core::highlight::Language;
use snipdiff_core::session::ViewMode;
use snipdiff_core::settings::{self, LoadStatus, Theme};
use snipdiff_core::text::Eol;
use snipdiff_core::view::{RenderWhitespace, Side};

use super::menus::{expect_theme, perform_nested_item};
use super::view::{MenuKey, expect_key_handled, press, read};
use super::{SETTLE, access, after, metric, report_check, terminate};
use crate::app::AppState;
use crate::chrome::{LANGUAGES, SIDES, THEMES, tag_of};
use crate::ffi;
use crate::preferences::{self, ITEMS, Item};
use crate::window::{WindowController, with_current};

/// 開発ビルドのタブ（開発者向けを含む）。
const TABS: [&str; 3] = ["一般", "デフォルト", "開発者向け"];
/// esc と W のキーコード（US 配列と JIS で同じ位置）。
const ESCAPE: u16 = 0x35;
const W: u16 = 0x0D;

thread_local! {
    /// キーをウィンドウに渡した結果（受けたか）。
    static KEY_RESULT: Cell<Option<bool>> = const { Cell::new(None) };
    /// 変えた直後に終了時の書き出しを呼び、読み直した結果。
    static FLUSHED: RefCell<Option<Result<(), String>>> = const { RefCell::new(None) };
    /// 台本を始めた時点の設定ファイルの中身（ファイルがなければ `None`）。
    static INITIAL_FILE: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, Debug)]
enum Action {
    /// SnipDiff > 設定…
    Open,
    /// 設定ウィンドウの部品で値を選ぶ。値はポップアップの項目のタグか、チェックボックスの 1 と 0。
    Choose(Item, isize),
    /// メインメニューのキーの照合にキーを渡す。
    Press(MenuKey),
    /// 表示 > テーマ の項目を実行する。値は `THEMES` の添字。
    ThemeMenu(isize),
    /// 設定ウィンドウに esc を送る。
    Escape,
    /// ⌘W を、キーウィンドウに渡すときと同じくウィンドウのキーの照合に渡す。真なら設定ウィンドウ。
    CommandW { preferences: bool },
    /// 値を選んだ直後（まとめ書きの待ちの間）に、終了時の書き出しを呼ぶ。
    ChooseThenFlush(Item, isize),
    /// 設定ウィンドウのタブを選ぶ（添字）。
    SelectTab(usize),
    /// 何もしない（待ちの間に書き出したかを見る）。
    Wait,
}

type Check = fn(&WindowController, &AppState) -> Result<(), String>;

struct Step {
    name: &'static str,
    action: Action,
    check: Check,
}

const fn step(name: &'static str, action: Action, check: Check) -> Step {
    Step {
        name,
        action,
        check,
    }
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    INITIAL_FILE.set(config_file().ok().and_then(|file| std::fs::read(file).ok()));
    let steps = open_steps()
        .into_iter()
        .chain(access_steps())
        .chain(default_steps())
        .chain(window_steps())
        .collect();
    run(steps, true);
}

/// 起動時の設定を確かめ、開いて、テーマと文字の大きさを変える手。
fn open_steps() -> [Step; 6] {
    [
        step("SETTINGS_LOADED", Action::Wait, |controller, state| {
            expect_loaded(controller, state)
        }),
        step("SETTINGS_OPEN", Action::Open, |_, state| {
            expect_open(state)?;
            expect_tabs(state)?;
            expect_check_now(state)?;
            let contents = std::fs::read(config_file()?).ok();
            if INITIAL_FILE.with_borrow(|initial| *initial != contents) {
                return Err("開いただけで設定ファイルを書いた".to_owned());
            }
            Ok(())
        }),
        step(
            "SETTINGS_THEME_DARK",
            Action::Choose(Item::Theme, 2),
            |controller, state| {
                expect_theme(controller, 2)?;
                expect_setting(state.settings().theme == Theme::Dark, "theme")
            },
        ),
        // 現行の設定画面のテストと同じく、最大の 36 を選ぶ。
        step(
            "SETTINGS_FONT_SIZE",
            Action::Choose(Item::FontSize, 36),
            |controller, _| expect_font_size(controller, 36),
        ),
        // ⌘0 は、設定で選んだ文字の大きさに戻す。
        step(
            "SETTINGS_FONT_SMALLER",
            Action::Press(MenuKey::CommandMinus),
            |controller, _| {
                expect_key_handled()?;
                expect_font_size(controller, 34)
            },
        ),
        step(
            "SETTINGS_FONT_DEFAULT",
            Action::Press(MenuKey::CommandZero),
            |controller, _| {
                expect_key_handled()?;
                expect_font_size(controller, 36)
            },
        ),
    ]
}

/// デフォルトタブと一般タブの残りの項目を 1 つずつ変える手。
fn default_steps() -> [Step; 10] {
    let javascript = tag_of(&LANGUAGES, &Some(Language::JavaScript));
    [
        step(
            "SETTINGS_LANGUAGE",
            Action::Choose(Item::Language, javascript),
            |controller, _| {
                let language = controller.language();
                expect_setting(language == Some(Language::JavaScript), "言語")
            },
        ),
        step(
            "SETTINGS_EOL_CRLF",
            Action::Choose(Item::Eol, 2),
            |controller, _| expect_eols(controller, Eol::Crlf),
        ),
        // Auto は今の改行コードを変えない。
        step(
            "SETTINGS_EOL_AUTO",
            Action::Choose(Item::Eol, 0),
            |controller, _| expect_eols(controller, Eol::Crlf),
        ),
        step(
            "SETTINGS_INDENT_TAB",
            Action::Choose(Item::Indent, 1),
            |controller, _| {
                let insert_spaces = controller.session_options().insert_spaces;
                expect_setting(!insert_spaces, "インデント")
            },
        ),
        step(
            "SETTINGS_TAB_SIZE",
            Action::Choose(Item::TabSize, 8),
            |controller, _| {
                let tab_size = controller.session_options().tab_size;
                expect_setting(tab_size == 8, "インデントの幅")
            },
        ),
        step(
            "SETTINGS_WHITESPACE",
            Action::Choose(Item::RenderWhitespace, 4),
            |controller, _| expect_render_whitespace(controller, RenderWhitespace::All),
        ),
        step(
            "SETTINGS_VIEW_MODE",
            Action::Choose(Item::ViewMode, 1),
            |controller, _| {
                let mode = controller.session_options().view_mode;
                expect_setting(mode == ViewMode::Unified, "比較の方式")
            },
        ),
        step(
            "SETTINGS_COMPACT",
            Action::Choose(Item::Compact, 1),
            |controller, _| expect_setting(controller.compact(), "Compact"),
        ),
        step(
            "SETTINGS_AUTO_UPDATE",
            Action::Choose(Item::AutoUpdate, 0),
            |_, state| expect_setting(!state.settings().auto_update, "autoUpdate"),
        ),
        step(
            "SETTINGS_DEV_MODE",
            Action::Choose(Item::DevMode, 1),
            |_, state| expect_setting(state.settings().dev_mode, "devMode"),
        ),
    ]
}

/// 保存・メニューからの同期・閉じ方・終了時の書き出しの手。
fn window_steps() -> [Step; 7] {
    [
        step("SETTINGS_SAVED", Action::Wait, |_, state| {
            expect_saved(state)
        }),
        // メニューで変えた値も、開いている設定ウィンドウに写る（どの手でも表示を見る）。
        step(
            "SETTINGS_MENU_THEME",
            Action::ThemeMenu(1),
            |controller, state| {
                expect_theme(controller, 1)?;
                expect_setting(state.settings().theme == Theme::Light, "theme")
            },
        ),
        step("SETTINGS_ESCAPE", Action::Escape, |controller, state| {
            expect_closed(controller, state)
        }),
        step("SETTINGS_REOPEN", Action::Open, |_, state| {
            expect_open(state)
        }),
        step(
            "SETTINGS_COMMAND_W",
            Action::CommandW { preferences: true },
            |controller, state| {
                expect_key(true)?;
                expect_closed(controller, state)
            },
        ),
        // メインのウィンドウは ⌘W で閉じない（メニューに「閉じる」がない。現行も macOS では置いていない）。
        step(
            "SETTINGS_MAIN_KEEPS_COMMAND_W",
            Action::CommandW { preferences: false },
            |controller, _| {
                expect_key(false)?;
                expect_setting(controller.window().isVisible(), "メインのウィンドウ")
            },
        ),
        step(
            "SETTINGS_FLUSH",
            Action::ChooseThenFlush(Item::DevMode, 0),
            |_, _| {
                FLUSHED
                    .with_borrow(Clone::clone)
                    .unwrap_or_else(|| Err("書き出しを呼べなかった".to_owned()))
            },
        ),
    ]
}

/// タブごとに、部品の読み上げの名前と、キーボードで移る順を確かめる手（手動確認の前の機械の検査）。
/// 最後に最初のタブへ戻す。
fn access_steps() -> [Step; 4] {
    [
        step("SETTINGS_ACCESS_GENERAL", Action::SelectTab(0), |_, _| {
            expect_tab_accessible(0)
        }),
        step("SETTINGS_ACCESS_DEFAULTS", Action::SelectTab(1), |_, _| {
            expect_tab_accessible(1)
        }),
        step("SETTINGS_ACCESS_DEVELOPER", Action::SelectTab(2), |_, _| {
            expect_tab_accessible(2)
        }),
        step("SETTINGS_FIRST_TAB", Action::SelectTab(0), |_, _| {
            expect_selected_tab(0)
        }),
    ]
}

fn tab_controller() -> Result<Retained<NSTabViewController>, String> {
    preferences_window()?
        .contentViewController()
        .ok_or("設定ウィンドウに中身がない")?
        .downcast::<NSTabViewController>()
        .map_err(|_| "設定ウィンドウの中身がタブでない".to_owned())
}

fn select_tab(index: usize) -> Result<(), String> {
    let tabs = tab_controller()?;
    let index = isize::try_from(index).map_err(|_| "タブの添字が大きすぎる".to_owned())?;
    tabs.setSelectedTabViewItemIndex(index);
    Ok(())
}

fn expect_selected_tab(index: usize) -> Result<(), String> {
    let selected = tab_controller()?.selectedTabViewItemIndex();
    if usize::try_from(selected).ok() == Some(index) {
        Ok(())
    } else {
        Err(format!("選んだタブが違う: {selected}"))
    }
}

/// 選んでいるタブの部品が、どれも読み上げの名前を持ち、キーボードで移る順に入っているか。
fn expect_tab_accessible(index: usize) -> Result<(), String> {
    expect_selected_tab(index)?;
    let window = preferences_window()?;
    access::expect_window_accessible(&window, TABS[index])
}

fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    let mut performed = Err("ウィンドウがない".to_owned());
    with_current(|controller| performed = perform(controller, step.action));
    after(SETTLE, move || {
        let result = performed.and_then(|()| {
            read(|controller| with_state(|state| (step.check)(controller, state)))
                .flatten()
                .unwrap_or_else(|| Err("ウィンドウかアプリの状態がない".to_owned()))
        });
        // どの手の後も、設定ウィンドウの表示がアプリの設定と合っているかを見る。
        let result = result.and_then(|()| with_state(expect_shown).unwrap_or(Ok(())));
        if let Err(reason) = &result {
            crate::diag::log!("{}: {reason}", step.name);
        }
        report_check(step.name, result.is_ok());
        run(steps, passed && result.is_ok());
    });
}

fn perform(controller: &WindowController, action: Action) -> Result<(), String> {
    match action {
        Action::Open => {
            if !perform_nested_item(sel!(showPreferences:), 0) {
                return Err("SnipDiff > 設定… を実行できなかった".to_owned());
            }
        }
        Action::Choose(item, value) => choose(item, value)?,
        Action::Press(key) => press(controller, key),
        Action::ThemeMenu(tag) => {
            if !perform_nested_item(sel!(selectTheme:), tag) {
                return Err(format!("表示 > テーマ の項目を実行できなかった: {tag}"));
            }
        }
        Action::Escape => {
            let window = preferences_window()?;
            let event = key_event(&window, "\u{1b}", ESCAPE, NSEventModifierFlags::empty())?;
            window.sendEvent(&event);
        }
        Action::CommandW { preferences } => {
            let window = if preferences {
                preferences_window()?
            } else {
                Retained::from(controller.window())
            };
            let event = key_event(&window, "w", W, NSEventModifierFlags::Command)?;
            KEY_RESULT.set(Some(window.performKeyEquivalent(&event)));
        }
        Action::ChooseThenFlush(item, value) => {
            choose(item, value)?;
            let flushed = with_state(|state| {
                crate::app::will_terminate(state);
                expect_saved(state)
            });
            FLUSHED.set(flushed);
        }
        Action::SelectTab(index) => select_tab(index)?,
        Action::Wait => {}
    }
    Ok(())
}

/// 部品の値を変えてから、利用者が選んだときと同じくアクションを送る。
pub(super) fn choose(item: Item, value: isize) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
    with_state(|state| {
        let preferences = state.preferences().ok_or("設定ウィンドウがない")?;
        let control = preferences
            .control(item)
            .ok_or_else(|| format!("{item:?} の部品がない"))?;
        let object: &AnyObject = control;
        if let Some(popup) = object.downcast_ref::<NSPopUpButton>() {
            if !popup.selectItemWithTag(value) {
                return Err(format!("{item:?} に {value} の項目がない"));
            }
        } else if let Some(button) = object.downcast_ref::<NSButton>() {
            button.setState(if value == 0 {
                NSControlStateValueOff
            } else {
                NSControlStateValueOn
            });
        }
        if ffi::controls::send_action(mtm, control) {
            Ok(())
        } else {
            Err(format!("{item:?} のアクションの受け手がない"))
        }
    })
    .unwrap_or_else(|| Err("アプリの状態がない".to_owned()))
}

pub(super) fn with_state<R>(read: impl FnOnce(&AppState) -> R) -> Option<R> {
    ffi::app_delegate::with_state(MainThreadMarker::new()?, read)
}

pub(super) fn preferences_window() -> Result<Retained<NSWindow>, String> {
    with_state(|state| {
        state
            .preferences()
            .map(|preferences| Retained::from(preferences.window()))
    })
    .flatten()
    .ok_or_else(|| "設定ウィンドウがない".to_owned())
}

fn key_event(
    window: &NSWindow,
    text: &str,
    code: u16,
    modifiers: NSEventModifierFlags,
) -> Result<Retained<NSEvent>, String> {
    let text = NSString::from_str(text);
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown,
        NSPoint::ZERO,
        modifiers,
        0.0,
        window.windowNumber(),
        None,
        &text,
        &text,
        false,
        code,
    )
    .ok_or_else(|| "キーのイベントを作れなかった".to_owned())
}

fn config_file() -> Result<PathBuf, String> {
    std::env::var_os("SNIPDIFF_E2E_CONFIG_DIR")
        .map(|dir| PathBuf::from(dir).join("config.json"))
        .ok_or_else(|| "SNIPDIFF_E2E_CONFIG_DIR を指定していない".to_owned())
}

pub(super) fn expect_setting(ok: bool, what: &str) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(format!("{what} が反映されていない"))
    }
}

/// 起動時に読んだ設定で始まっているか。テーマはアプリの外観、既定値は今のセッションの設定と言語で見る。
/// 置き場が空なら既定値で始まる。
fn expect_loaded(controller: &WindowController, state: &AppState) -> Result<(), String> {
    let settings = state.settings();
    expect_theme(controller, tag_of(&THEMES, &settings.theme))?;
    // 台本は読み込みのデータを貼り付けボタンと同じ道で入れないので、改行コードは起動時の値のまま。
    expect_eols(controller, settings.default_eol.fixed().unwrap_or(Eol::Lf))?;
    let (options, language) = (controller.session_options(), controller.language());
    if options != settings.options || language != settings.default_language {
        return Err(format!(
            "起動時の設定で始まっていない: セッション {options:?} {language:?}、設定 {:?} {:?}",
            settings.options, settings.default_language
        ));
    }
    expect_font_size(controller, settings.options.font_size)?;
    expect_render_whitespace(controller, settings.options.render_whitespace)
}

/// 空白文字の表示が、session と左右の差分ペインの描き方の両方で `expected` か。
fn expect_render_whitespace(
    controller: &WindowController,
    expected: RenderWhitespace,
) -> Result<(), String> {
    let session = controller.session_options().render_whitespace;
    let drawn = SIDES.map(|side| controller.diff_draw_options(side).render_whitespace);
    if session == expected && drawn == [expected; 2] {
        Ok(())
    } else {
        Err(format!(
            "空白文字の表示が違う: 期待 {expected:?}、session {session:?}、差分ペイン {drawn:?}"
        ))
    }
}

fn expect_open(state: &AppState) -> Result<(), String> {
    let preferences = state.preferences().ok_or("設定ウィンドウがない")?;
    expect_setting(preferences.window().isVisible(), "設定ウィンドウの表示")
}

fn expect_closed(controller: &WindowController, state: &AppState) -> Result<(), String> {
    let preferences = state.preferences().ok_or("設定ウィンドウがない")?;
    if preferences.window().isVisible() {
        return Err("設定ウィンドウが閉じていない".to_owned());
    }
    expect_setting(controller.window().isVisible(), "メインのウィンドウ")
}

/// タブが一般・デフォルト・開発者向けの順にあるか。
fn expect_tabs(state: &AppState) -> Result<(), String> {
    let preferences = state.preferences().ok_or("設定ウィンドウがない")?;
    let controller = preferences
        .window()
        .contentViewController()
        .ok_or("設定ウィンドウに中身がない")?;
    let tabs = controller
        .downcast_ref::<NSTabViewController>()
        .ok_or("設定ウィンドウの中身がタブでない")?;
    let labels: Vec<String> = tabs
        .tabViewItems()
        .iter()
        .map(|item| item.label().to_string())
        .collect();
    if labels == TABS {
        Ok(())
    } else {
        Err(format!("タブが違う: {labels:?}"))
    }
}

/// 「今すぐ確認」は、Sparkle を読み込めたときだけ選べる（設計書 12 章）。
fn expect_check_now(state: &AppState) -> Result<(), String> {
    let preferences = state.preferences().ok_or("設定ウィンドウがない")?;
    let (enabled, available) = (preferences.can_check_now(), state.updater_available());
    if enabled == available {
        Ok(())
    } else {
        Err(format!(
            "今すぐ確認の状態が違う: 選べる {enabled}、Sparkle {available}"
        ))
    }
}

/// 設定ウィンドウの部品が、どれもアプリの設定の値を出しているか。部品から読んだ値を設定に当てても
/// 設定が変わらなければ、出している値は設定と同じ。部品の値の読み方は、アプリが変更を受けるときと同じ。
pub(super) fn expect_shown(state: &AppState) -> Result<(), String> {
    let Some(preferences) = state.preferences() else {
        return Ok(());
    };
    let settings = state.settings();
    for item in ITEMS {
        let Some(control) = preferences.control(item) else {
            continue;
        };
        let change = preferences::change_of(control)
            .ok_or_else(|| format!("{item:?} の部品の値を読めない"))?;
        let mut shown = settings.clone();
        drop(shown.change(change));
        if shown != settings {
            return Err(format!(
                "設定ウィンドウの {item:?} が設定と違う: {change:?}"
            ));
        }
    }
    Ok(())
}

pub(super) fn expect_font_size(controller: &WindowController, size: u8) -> Result<(), String> {
    let points = controller.input_font().pointSize();
    let option = controller.session_options().font_size;
    if (points - f64::from(size)).abs() > 0.01 || option != size {
        return Err(format!(
            "文字の大きさが違う: 期待 {size}pt、実際 {points}pt・設定 {option}"
        ));
    }
    Ok(())
}

/// 左右とも、入力ペインと差分ペインのコピーの改行コードが `eol` か。
fn expect_eols(controller: &WindowController, eol: Eol) -> Result<(), String> {
    let eols = [Side::Original, Side::Modified].map(|side| controller.copy_eols(side));
    if eols.iter().flatten().all(|&actual| actual == eol) {
        Ok(())
    } else {
        Err(format!("改行コードが違う: 期待 {eol:?}、実際 {eols:?}"))
    }
}

fn expect_key(handled: bool) -> Result<(), String> {
    match KEY_RESULT.get() {
        Some(actual) if actual == handled => Ok(()),
        actual => Err(format!(
            "キーを受けたかが違う: 期待 {handled}、実際 {actual:?}"
        )),
    }
}

/// 設定ファイルを読み直すと、アプリの設定と同じ内容になるか。
pub(super) fn expect_saved(state: &AppState) -> Result<(), String> {
    let file = config_file()?;
    let dir = file.parent().ok_or("設定ファイルの置き場がない")?;
    let (saved, status) = settings::load(dir);
    match status {
        LoadStatus::Read { invalid_keys } if invalid_keys.is_empty() => {}
        status => return Err(format!("設定ファイルを読めなかった: {status:?}")),
    }
    let expected = state.settings().to_json();
    if saved.to_json() == expected {
        Ok(())
    } else {
        Err(format!(
            "設定ファイルの中身が違う: {}",
            std::fs::read_to_string(&file).unwrap_or_default()
        ))
    }
}

fn finish(passed: bool) {
    metric("SETTINGS_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
