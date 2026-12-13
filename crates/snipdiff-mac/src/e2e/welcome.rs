//! `welcome` の台本: Electron 版から更新した起動の後始末と案内のシート（設計書 9 章・13 章）。
//!
//! 1 回の起動では 1 つの場面しか見られないので、`scripts/bench/welcome.sh` が同じ置き場で起動を重ね、
//! `SNIPDIFF_WELCOME_EXPECT` で場面を伝える。置き場（`SNIPDIFF_E2E_CONFIG_DIR`）が Application Support、
//! その下の `Caches` が Caches の代わりになる。
//!
//! - `first`: Electron 版の残りを置いた最初の起動。案内のシートが出て、Sparkle は閉じるまで始めない。
//!   Application Support の残りは消し、Caches の残りは残す。「変更点を見る」で変更点のパネルが開き、
//!   Sparkle が始まる。
//! - `second`: `first` に続く起動。案内は出さず、Caches の残りも消す。
//! - `new`: Electron 版の残りのない置き場（新しい利用者）。Caches に同じ名前があっても消さず、案内も
//!   出さない。
//! - `deferral`: Electron 版の残りを置いた最初の起動で、シートを開いたままにする。遅らせる上限
//!   （`SNIPDIFF_E2E_UPDATER_DEFERRAL_MS`）を過ぎたら、シートを開いたままでも Sparkle が始まる。
//! - `relaunch`: Electron 版の残りを置いた最初の起動で、シートを開いたまま、Sparkle が再起動の直前に
//!   するのと同じくデリゲートに知らせる。シートが閉じ、閉じたことは記録しない。最後は、Sparkle と同じく
//!   終了の Apple Event で終わる（シートが残っていると AppKit が断るので、終了しない）。
//!
//! どの名前を消すか、シンボリックリンクを辿らないかなどの後始末の規則は、core の単体テスト
//! （`cleanup::tests`・`migration::tests`）で確かめる。

use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use objc2_app_kit::NSRunningApplication;
use objc2_foundation::MainThreadMarker;
use snipdiff_core::cleanup::{APP_SUPPORT_LEFTOVERS, CACHE_LEFTOVERS};

use super::reset::{sheet_button, sheet_texts};
use super::settings::{expect_setting, with_state};
use super::{SETTLE, access, after, metric, report_check, terminate};
use crate::app::AppState;
use crate::ffi;
use crate::migration::{self, WELCOME_BUTTONS, WELCOME_TITLE};
use crate::window::{WindowController, with_current};

/// 台本の置き場に、利用者のファイルとして置くもの（後始末で消さない）。
const USER_FILES: [&str; 2] = ["config.json", "keep.txt"];

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 何もせずに `0` だけ待つ。
    Wait(Duration),
    /// 案内のシートの、名前が `0` のボタンを押す。
    Answer(&'static str),
    /// Sparkle が更新を入れて再起動する直前と同じく、更新のデリゲートに知らせる。
    Relaunch,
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
    let steps = match std::env::var("SNIPDIFF_WELCOME_EXPECT").as_deref() {
        Ok("first") => first_steps().into(),
        Ok("second") => second_steps().into(),
        Ok("new") => new_user_steps().into(),
        Ok("deferral") => deferral_steps().into(),
        Ok("relaunch") => relaunch_steps().into(),
        other => {
            crate::diag::log!("SNIPDIFF_WELCOME_EXPECT が不正: {other:?}");
            VecDeque::new()
        }
    };
    let passed = !steps.is_empty();
    run(steps, passed);
}

fn first_steps() -> [Step; 3] {
    [
        step(
            "WELCOME_SHOWN",
            Action::Wait(SETTLE),
            |controller, state| {
                expect_welcome(controller)?;
                expect_setting(!state.updater_started(), "シートの間は Sparkle を始めない")
            },
        ),
        // 後始末はバックグラウンドで進むので、記録はシートを確かめた後にもう 1 拍置いてから見る。
        step("WELCOME_CLEANED", Action::Wait(SETTLE), |_, _| {
            expect_app_support_cleaned(true)?;
            expect_caches_cleaned(false)?;
            expect_record(true, 1, false)
        }),
        step(
            "WELCOME_DETAILS",
            Action::Answer(WELCOME_BUTTONS[1]),
            |controller, state| {
                expect_no_sheet(controller)?;
                let shown = crate::whats_new::shown_text().unwrap_or_default();
                expect_setting(shown.contains("なくなった機能"), "変更点のパネル")?;
                expect_setting(state.updater_started(), "閉じたら Sparkle を始める")?;
                expect_record(true, 1, true)
            },
        ),
    ]
}

fn second_steps() -> [Step; 1] {
    [step(
        "WELCOME_SECOND_LAUNCH",
        Action::Wait(SETTLE),
        |controller, state| {
            expect_no_sheet(controller)?;
            expect_setting(state.updater_started(), "Sparkle をすぐに始める")?;
            expect_app_support_cleaned(true)?;
            expect_caches_cleaned(true)?;
            expect_record(true, 2, true)
        },
    )]
}

fn new_user_steps() -> [Step; 1] {
    [step(
        "WELCOME_NEW_USER",
        Action::Wait(SETTLE),
        |controller, state| {
            expect_no_sheet(controller)?;
            expect_setting(state.updater_started(), "Sparkle をすぐに始める")?;
            expect_user_files()?;
            expect_caches_cleaned(false)?;
            expect_record(false, 0, false)
        },
    )]
}

fn deferral_steps() -> [Step; 3] {
    [
        step(
            "WELCOME_DEFERRED",
            Action::Wait(SETTLE),
            |controller, state| {
                expect_welcome(controller)?;
                expect_setting(!state.updater_started(), "上限までは Sparkle を始めない")
            },
        ),
        // 台本は上限を 3 秒にする。最初の確かめは読み込みの約 1 秒後で上限より前、次の確かめはさらに
        // 3 秒後で上限より後になる。
        step(
            "WELCOME_DEFERRAL_ENDS",
            Action::Wait(Duration::from_secs(3)),
            |controller, state| {
                expect_welcome(controller)?;
                expect_setting(state.updater_started(), "上限を過ぎたら Sparkle を始める")
            },
        ),
        step(
            "WELCOME_OK",
            Action::Answer(WELCOME_BUTTONS[0]),
            |controller, _| {
                expect_no_sheet(controller)?;
                expect_setting(
                    crate::whats_new::shown_text().is_none(),
                    "OK では変更点のパネルを開かない",
                )?;
                expect_record(true, 1, true)
            },
        ),
    ]
}

fn relaunch_steps() -> [Step; 2] {
    [
        // 後始末はバックグラウンドで進むので、記録はシートを確かめた後に見る。
        step(
            "WELCOME_RELAUNCH_SHOWN",
            Action::Wait(SETTLE),
            |controller, _| {
                expect_welcome(controller)?;
                expect_record(true, 1, false)
            },
        ),
        step("WELCOME_RELAUNCH", Action::Relaunch, |controller, _| {
            expect_no_sheet(controller)?;
            expect_setting(
                crate::whats_new::shown_text().is_none(),
                "変更点のパネルを開かない",
            )?;
            expect_record(true, 1, false)
        }),
    ]
}

fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    let mut performed = Err("ウィンドウがない".to_owned());
    with_current(|controller| performed = perform(controller, step.action));
    let delay = match step.action {
        Action::Wait(delay) => delay,
        Action::Answer(_) | Action::Relaunch => SETTLE,
    };
    after(delay, move || {
        let result = performed.and_then(|()| {
            super::view::read(|controller| with_state(|state| (step.check)(controller, state)))
                .flatten()
                .unwrap_or_else(|| Err("ウィンドウかアプリの状態がない".to_owned()))
        });
        if let Err(reason) = &result {
            crate::diag::log!("{}: {reason}", step.name);
        }
        report_check(step.name, result.is_ok());
        run(steps, passed && result.is_ok());
    });
}

fn perform(controller: &WindowController, action: Action) -> Result<(), String> {
    match action {
        Action::Wait(_) => {}
        Action::Answer(title) => ffi::controls::click(&*sheet_button(controller.window(), title)?),
        Action::Relaunch => {
            let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
            if !ffi::sparkle::send_will_relaunch(mtm) {
                return Err(
                    "更新のデリゲートが updaterWillRelaunchApplication: に応答しない".to_owned(),
                );
            }
        }
    }
    Ok(())
}

/// 案内のシートが出ていて、題と 2 つのボタンがそろっているか。
fn expect_welcome(controller: &WindowController) -> Result<(), String> {
    let window = controller.window();
    let texts = sheet_texts(window)?;
    if !texts.iter().any(|text| text == WELCOME_TITLE) {
        return Err(format!("案内の題がない: {texts:?}"));
    }
    for title in WELCOME_BUTTONS {
        sheet_button(window, title)?;
    }
    let sheet = window.attachedSheet().ok_or("シートが出ていない")?;
    access::expect_window_accessible(&sheet, "案内のシート")
}

fn expect_no_sheet(controller: &WindowController) -> Result<(), String> {
    match controller.window().attachedSheet() {
        None => Ok(()),
        Some(_) => Err("シートが出ている".to_owned()),
    }
}

fn expect_record(from_electron: bool, cleanups: u8, welcomed: bool) -> Result<(), String> {
    let record = migration::record().ok_or("記録がない")?;
    let expected = (from_electron, cleanups, welcomed);
    let actual = (record.from_electron, record.cleanups, record.welcomed);
    if actual == expected {
        Ok(())
    } else {
        Err(format!("記録が {actual:?}（期待は {expected:?}）"))
    }
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Application Support の残りがすべて消え、利用者のファイルは残っているか（`cleaned` が偽なら逆に、
/// 置いた残りがまだあるか）。
fn expect_app_support_cleaned(cleaned: bool) -> Result<(), String> {
    let dir = migration::app_support().ok_or("置き場がない")?;
    let left: Vec<&str> = APP_SUPPORT_LEFTOVERS
        .into_iter()
        .filter(|name| exists(&dir.join(name)))
        .collect();
    expect_setting(left.is_empty() == cleaned, &format!("残り {left:?}"))?;
    expect_user_files()
}

fn expect_caches_cleaned(cleaned: bool) -> Result<(), String> {
    let dir = migration::caches().ok_or("置き場がない")?;
    let left: Vec<&str> = CACHE_LEFTOVERS
        .into_iter()
        .filter(|name| exists(&dir.join(name)))
        .collect();
    let expected = if cleaned { 0 } else { CACHE_LEFTOVERS.len() };
    expect_setting(left.len() == expected, &format!("Caches の残り {left:?}"))
}

fn expect_user_files() -> Result<(), String> {
    let dir = migration::app_support().ok_or("置き場がない")?;
    let missing: Vec<&str> = USER_FILES
        .into_iter()
        .filter(|name| !exists(&dir.join(name)))
        .collect();
    expect_setting(
        missing.is_empty(),
        &format!("消えた利用者のファイル {missing:?}"),
    )
}

fn finish(passed: bool) {
    metric("WELCOME_SCENARIO", f64::from(u8::from(passed)));
    // シートが開いている間は、終了の命令が効かない。台本が失敗してシートが残ったときも終われるよう、
    // 閉じてから、閉じ終わるのを待って終える。
    let mut sheet_open = false;
    with_current(|controller| {
        let window = controller.window();
        if let Some(sheet) = window.attachedSheet() {
            window.endSheet(&sheet);
            sheet_open = true;
        }
    });
    let delay = if sheet_open { SETTLE } else { Duration::ZERO };
    // `relaunch` は、Sparkle と同じく終了の Apple Event で終える。断られると終了せず、welcome.sh が
    // 時間の上限で止めて失敗にする。
    let by_apple_event = std::env::var("SNIPDIFF_WELCOME_EXPECT").as_deref() == Ok("relaunch");
    after(delay, move || {
        if by_apple_event {
            NSRunningApplication::currentApplication().terminate();
        } else if let Some(mtm) = MainThreadMarker::new() {
            terminate(mtm);
        }
    });
}
