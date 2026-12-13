//! `reset` の台本: 設定ウィンドウの「デフォルトに戻す…」と確認のシート（設計書 9 章・11 章）。
//!
//! 3 つのタブの項目を既定値から変えてから、タブごとにボタンを押す。確認のシートが出るか、キャンセルで
//! 何も変えないか、戻すとそのタブの項目だけが既定値になり、今のセッション・アプリ・設定ファイルに反映
//! されるかを見る。どのタブで何を戻すかの規則そのものは、core の単体テスト（`settings::tests`）で
//! 確かめる。
//!
//! 設定ファイルは `SNIPDIFF_E2E_CONFIG_DIR` の置き場に書く。空のディレクトリを渡す。

use std::cell::RefCell;
use std::collections::VecDeque;

use objc2::Message as _;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::sel;
use objc2_app_kit::{NSButton, NSTextField, NSView, NSWindow};
use objc2_foundation::MainThreadMarker;
use snipdiff_core::highlight::Language;
use snipdiff_core::session::{Command, Options};
use snipdiff_core::settings::{ResetScope, Settings, Theme};

use super::menus::{expect_theme, perform_nested_item};
use super::settings::{
    choose, expect_font_size, expect_saved, expect_setting, expect_shown, preferences_window,
    with_state,
};
use super::{SETTLE, access, after, metric, report_check, terminate};
use crate::app::AppState;
use crate::chrome::{LANGUAGES, THEMES, tag_of};
use crate::ffi;
use crate::preferences::Item;
use crate::window::{WindowController, with_current};

/// 確認のシートのボタン（追加した順）。
const PROCEED: &str = "デフォルトに戻す";
const CANCEL: &str = "キャンセル";

thread_local! {
    /// 既定値から変えた後の設定。キャンセルの後にこのままかを見る。
    static CHANGED: RefCell<Option<Settings>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 設定ウィンドウを開き、3 つのタブの項目と今の比較の折り返しを既定値から変える。
    Setup,
    /// `scope` のタブの「デフォルトに戻す…」を押す。
    Reset(ResetScope),
    /// 確認のシートの、名前が `0` のボタンを押す。
    Answer(&'static str),
    /// 何もしない（まとめ書きを待つ）。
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
    let steps = confirm_steps().into_iter().chain(reset_steps()).collect();
    run(steps, true);
}

/// 変えて、確認のシートを出し、キャンセルする手。
fn confirm_steps() -> [Step; 3] {
    [
        step("RESET_SETUP", Action::Setup, |_, state| {
            let settings = state.settings();
            let changed = settings.theme == Theme::Dark
                && !settings.auto_update
                && settings.options.font_size == 20
                && settings.options.compact
                && settings.default_language == Some(Language::JavaScript)
                && settings.dev_mode;
            CHANGED.set(Some(settings));
            expect_setting(changed, "既定値から変えた設定")
        }),
        // 押しただけでは戻さず、どのタブを戻すかを書いたシートで確かめる。esc でキャンセルできる。
        step(
            "RESET_CONFIRM_SHOWN",
            Action::Reset(ResetScope::General),
            |_, state| {
                expect_sheet("「一般」")?;
                expect_unchanged(state)
            },
        ),
        step(
            "RESET_CANCEL_KEEPS",
            Action::Answer(CANCEL),
            |controller, state| {
                expect_no_sheet()?;
                expect_unchanged(state)?;
                expect_font_size(controller, 20)
            },
        ),
    ]
}

/// タブごとに戻す手。どの手でも、ほかのタブの項目は変えない。
fn reset_steps() -> [Step; 7] {
    [
        step(
            "RESET_GENERAL_ASK",
            Action::Reset(ResetScope::General),
            |_, _| expect_sheet("「一般」"),
        ),
        step(
            "RESET_GENERAL",
            Action::Answer(PROCEED),
            |controller, state| {
                expect_no_sheet()?;
                let settings = state.settings();
                expect_setting(settings.theme == Theme::Auto, "テーマ")?;
                expect_setting(settings.auto_update, "自動確認")?;
                expect_theme(controller, tag_of(&THEMES, &Theme::Auto))?;
                expect_setting(settings.options.font_size == 20, "デフォルトタブを残す")?;
                expect_setting(settings.dev_mode, "開発者向けタブを残す")
            },
        ),
        step(
            "RESET_DEFAULTS_ASK",
            Action::Reset(ResetScope::Defaults),
            |_, _| expect_sheet("「デフォルト」"),
        ),
        // 今の比較にも反映する。ツールバーで変えた折り返しも既定値の項目なので戻る。
        step(
            "RESET_DEFAULTS",
            Action::Answer(PROCEED),
            |controller, state| {
                expect_no_sheet()?;
                let settings = state.settings();
                expect_setting(settings.options == Options::default(), "既定値の表示")?;
                expect_setting(settings.default_language.is_none(), "既定値の言語")?;
                let session = controller.session_options();
                expect_setting(session == Options::default(), "今の比較の表示")?;
                expect_setting(controller.language().is_none(), "今の比較の言語")?;
                expect_font_size(controller, Options::default().font_size)?;
                expect_setting(settings.dev_mode, "開発者向けタブを残す")
            },
        ),
        step(
            "RESET_DEVELOPER_ASK",
            Action::Reset(ResetScope::Developer),
            |_, _| expect_sheet("「開発者向け」"),
        ),
        step("RESET_DEVELOPER", Action::Answer(PROCEED), |_, state| {
            expect_no_sheet()?;
            expect_setting(!state.settings().dev_mode, "開発者モード")
        }),
        step("RESET_SAVED", Action::Wait, |_, state| expect_saved(state)),
    ]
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
            super::view::read(|controller| with_state(|state| (step.check)(controller, state)))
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
        Action::Setup => {
            if !perform_nested_item(sel!(showPreferences:), 0) {
                return Err("SnipDiff > 設定… を実行できなかった".to_owned());
            }
            choose(Item::Theme, tag_of(&THEMES, &Theme::Dark))?;
            choose(Item::AutoUpdate, 0)?;
            choose(Item::FontSize, 20)?;
            choose(Item::Compact, 1)?;
            choose(
                Item::Language,
                tag_of(&LANGUAGES, &Some(Language::JavaScript)),
            )?;
            choose(Item::DevMode, 1)?;
            controller.run_command(Command::SetWordWrap(true));
        }
        Action::Reset(scope) => {
            let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
            let sent = with_state(|state| {
                let button = state
                    .preferences()
                    .and_then(|preferences| preferences.reset_button(scope))
                    .ok_or_else(|| format!("{scope:?} の「デフォルトに戻す…」がない"))?;
                Ok::<_, String>(ffi::controls::send_action(mtm, button))
            })
            .ok_or("アプリの状態がない")??;
            if !sent {
                return Err(format!("{scope:?} の「デフォルトに戻す…」の受け手がない"));
            }
        }
        Action::Answer(title) => {
            let window = preferences_window()?;
            ffi::controls::click(&*sheet_button(&window, title)?);
        }
        Action::Wait => {}
    }
    Ok(())
}

/// `window` に付いているシートの、名前が `title` のボタン。
pub(super) fn sheet_button(window: &NSWindow, title: &str) -> Result<Retained<NSButton>, String> {
    let content = sheet_content(window)?;
    let mut found = None;
    visit(&content, &mut |view| {
        let object: &AnyObject = view;
        if let Some(button) = object.downcast_ref::<NSButton>()
            && button.title().to_string() == title
        {
            found = Some(button.retain());
        }
    });
    found.ok_or_else(|| format!("シートに「{title}」のボタンがない"))
}

/// `window` に付いているシートの、文の欄の文字列。
pub(super) fn sheet_texts(window: &NSWindow) -> Result<Vec<String>, String> {
    let content = sheet_content(window)?;
    let mut texts = Vec::new();
    visit(&content, &mut |view| {
        let object: &AnyObject = view;
        if let Some(field) = object.downcast_ref::<NSTextField>() {
            texts.push(field.stringValue().to_string());
        }
    });
    Ok(texts)
}

fn sheet_content(window: &NSWindow) -> Result<Retained<NSView>, String> {
    window
        .attachedSheet()
        .ok_or("シートが出ていない")?
        .contentView()
        .ok_or_else(|| "シートに中身がない".to_owned())
}

/// `view` とその子孫を順に `each` に渡す。
fn visit(view: &NSView, each: &mut impl FnMut(&NSView)) {
    each(view);
    for child in view.subviews() {
        visit(&child, each);
    }
}

/// 確認のシートが出ていて、文に戻すタブの名前 `tab` があり、2 つのボタンがそろっているか。
/// キャンセルは esc でも押せる。
fn expect_sheet(tab: &str) -> Result<(), String> {
    let window = preferences_window()?;
    let texts = sheet_texts(&window)?;
    if !texts.iter().any(|text| text.contains(tab)) {
        return Err(format!("確認の文に {tab} がない: {texts:?}"));
    }
    sheet_button(&window, PROCEED)?;
    let cancel = sheet_button(&window, CANCEL)?.keyEquivalent().to_string();
    expect_setting(cancel == "\u{1b}", "キャンセルの esc")?;
    let sheet = window.attachedSheet().ok_or("シートが出ていない")?;
    access::expect_window_accessible(&sheet, "確認のシート")
}

fn expect_no_sheet() -> Result<(), String> {
    match preferences_window()?.attachedSheet() {
        None => Ok(()),
        Some(_) => Err("確認のシートが閉じていない".to_owned()),
    }
}

/// 既定値から変えた後の設定のままか。
fn expect_unchanged(state: &AppState) -> Result<(), String> {
    let changed = CHANGED
        .with_borrow(Clone::clone)
        .ok_or("変えた後の設定がない")?;
    expect_setting(state.settings() == changed, "キャンセルで変えないこと")
}

fn finish(passed: bool) {
    metric("RESET_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
