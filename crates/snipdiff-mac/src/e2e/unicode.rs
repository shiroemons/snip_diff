//! `unicode` の台本: 不可視・紛らわしい文字の枠（設計書 5 章の前景、8 章）。
//!
//! 枠を描く文字の正解は、表示中のテキストの中の対象の文字（ゼロ幅スペースとキリル文字の о）の位置と
//! する。打鍵の直後は、次の検出の結果が届く前に（同じ実行ループの中で）確かめ、編集の窓で位置を
//! ずらしていることを見る。

use std::collections::VecDeque;
use std::ops::Range;

use objc2::sel;
use objc2_app_kit::NSApplication;
use objc2_foundation::{MainThreadMarker, NSPoint, NSRange, NSRect, NSSize};
use snipdiff_core::session::{Command, UnicodeHighlight, ViewMode};
use snipdiff_core::unicode::{Crowded, MAX_HIGHLIGHTS};
use snipdiff_core::view::Side;

use super::view::{paste, read, when_settled};
use super::{SETTLE, after, metric, report_check, terminate};
use crate::chrome::SIDES;
use crate::ffi;
use crate::unicode::NO_DESCRIPTION;
use crate::window::{TextPane, WindowController, with_current};

/// ゼロ幅スペース（不可視）。
const ZERO_WIDTH_SPACE: u16 = 0x200B;
/// キリル文字の о（ラテン文字の o と紛らわしい）。
const CYRILLIC_O: u16 = 0x043E;
const BOTH: &[u16] = &[ZERO_WIDTH_SPACE, CYRILLIC_O];

const LEFT: &str = "a\u{200B}b\nx\u{043E}y\nplain";
const RIGHT: &str = "a\u{200B}b\nxoy\nplain\nadded \u{043E}";

/// 検出の結果が届くのを待つ回数の上限（`SETTLE` ごと）。
const UNICODE_WAIT_TRIES: u32 = 50;

#[derive(Clone, Copy, Debug)]
enum Action {
    Setup,
    /// 左の先頭に 2 文字を確定入力する。
    TypeAtStart,
    ViewMode(ViewMode),
    /// 不可視の文字を対象にするか（紛らわしい文字は常に対象）。
    Invisible(bool),
    /// 左を、上限を超える数のゼロ幅スペースにする。
    Crowded,
    /// 左の入力（`diff` なら左の差分ペイン）で、最初の `target` の文字の上にポインタを置く。浮き窓に
    /// `expect` を含む説明が出る（`None` なら閉じる）。
    Hover {
        diff: bool,
        target: u16,
        expect: Option<&'static str>,
    },
    /// 左の入力のカーソルを、最初の `target` の文字の `after` 文字後ろに置き、編集メニューの「カーソル
    /// 位置の文字の説明を表示」を実行する。浮き窓と読み上げに `expect` を含む説明が出る（`None` なら
    /// 浮き窓を閉じ、説明がないことを読み上げる）。
    Caret {
        target: u16,
        after: usize,
        expect: Option<&'static str>,
    },
}

/// 「ふつう」の文字（`plain` の p）。説明がない。
const PLAIN: u16 = b'p' as u16;

/// 手の後の状態を確かめ、違えば理由を返す。
type Check = fn(&WindowController) -> Result<(), String>;

struct Step {
    name: &'static str,
    action: Action,
    /// 手の直後（同じ実行ループの中、次の検出の結果が届く前）に確かめること。
    immediate: Option<Check>,
    /// 差分と検出の結果が届いた後に確かめること。
    settled: Check,
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let steps = [
        Step {
            name: "UNICODE_SETUP",
            action: Action::Setup,
            immediate: None,
            settled: |controller| {
                expect_panes(controller, BOTH)?;
                expect_no_crowded(controller)?;
                expect_frames(controller)
            },
        },
        hover("UNICODE_HOVER", false, CYRILLIC_O, Some("U+043E")),
        hover(
            "UNICODE_HOVER_ZERO_WIDTH",
            false,
            ZERO_WIDTH_SPACE,
            Some("U+200B"),
        ),
        hover("UNICODE_HOVER_AWAY", false, PLAIN, None),
        hover("UNICODE_HOVER_DIFF", true, CYRILLIC_O, Some("U+043E")),
        hover("UNICODE_HOVER_DIFF_AWAY", true, PLAIN, None),
        // ゼロ幅スペースの後ろ（b の前）では、後ろの b に説明がないので、前のゼロ幅スペースを説明する。
        caret("UNICODE_CARET", ZERO_WIDTH_SPACE, 1, Some("U+200B")),
        caret("UNICODE_CARET_NONE", PLAIN, 0, None),
        Step {
            name: "UNICODE_TYPE",
            action: Action::TypeAtStart,
            immediate: Some(|controller| {
                expect_pane(
                    &controller.input_pane(Side::Original).pane,
                    BOTH,
                    "左の入力",
                )
            }),
            settled: |controller| expect_panes(controller, BOTH),
        },
        Step {
            name: "UNICODE_UNIFIED",
            action: Action::ViewMode(ViewMode::Unified),
            immediate: None,
            settled: |controller| expect_panes(controller, BOTH),
        },
        Step {
            name: "UNICODE_SIDE_BY_SIDE",
            action: Action::ViewMode(ViewMode::SideBySide),
            immediate: None,
            settled: |controller| expect_panes(controller, BOTH),
        },
        Step {
            name: "UNICODE_AMBIGUOUS_ONLY",
            action: Action::Invisible(false),
            immediate: None,
            settled: |controller| expect_panes(controller, &[CYRILLIC_O]),
        },
        Step {
            name: "UNICODE_INVISIBLE_AGAIN",
            action: Action::Invisible(true),
            immediate: None,
            settled: |controller| expect_panes(controller, BOTH),
        },
        Step {
            name: "UNICODE_CROWDED",
            action: Action::Crowded,
            immediate: None,
            settled: expect_crowded,
        },
        Step {
            name: "UNICODE_CROWDED_CLEARED",
            action: Action::Setup,
            immediate: None,
            settled: |controller| {
                expect_panes(controller, BOTH)?;
                expect_no_crowded(controller)
            },
        },
    ];
    run(steps.into(), true);
}

/// 1 手ずつ実行し、差分の計算と検出を待ってから確かめる。
fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    let mut immediate = Ok(());
    with_current(|controller| {
        let performed = perform(controller, step.action);
        immediate = performed
            .and_then(|()| step.immediate.map_or(Ok(()), |check| check(controller)))
            .and_then(|()| expect_shown(step.action))
            .map_err(|reason| format!("直後: {reason}"));
    });
    after(SETTLE, move || {
        when_settled(0, move || {
            when_scanned(0, move || {
                let result = immediate.and_then(|()| {
                    read(step.settled).unwrap_or_else(|| Err("ウィンドウがない".to_owned()))
                });
                if let Err(reason) = &result {
                    crate::diag::log!("{}: {reason}", step.name);
                }
                report_check(step.name, result.is_ok());
                run(steps, passed && result.is_ok());
            });
        });
    });
}

/// 左右とも、今の入力を今の設定で検出した結果が届くまで待つ。
fn when_scanned(tries: u32, then: impl FnOnce() + Send + 'static) {
    let scanned = read(WindowController::unicode_settled).unwrap_or(true);
    if !scanned && tries < UNICODE_WAIT_TRIES {
        after(SETTLE, move || when_scanned(tries + 1, then));
    } else {
        then();
    }
}

/// 文字の上にポインタを置く手。
const fn hover(name: &'static str, diff: bool, target: u16, expect: Option<&'static str>) -> Step {
    Step {
        name,
        action: Action::Hover {
            diff,
            target,
            expect,
        },
        immediate: None,
        settled: |_| Ok(()),
    }
}

/// カーソルを置いて「カーソル位置の文字の説明を表示」を実行する手。
const fn caret(
    name: &'static str,
    target: u16,
    after: usize,
    expect: Option<&'static str>,
) -> Step {
    Step {
        name,
        action: Action::Caret {
            target,
            after,
            expect,
        },
        immediate: None,
        settled: |_| Ok(()),
    }
}

/// 手を実行する。手の前提（探す文字がある、メニューの項目がある）が崩れていれば理由を返す。
fn perform(controller: &WindowController, action: Action) -> Result<(), String> {
    match action {
        Action::Hover { diff, target, .. } => {
            let pane = if diff {
                controller.diff_text_pane(Side::Original)
            } else {
                &controller.input_pane(Side::Original).pane
            };
            let at = position(pane, target)?;
            let rect = pane.char_rect(at..at + 1);
            let point = NSPoint::new(
                rect.origin.x + rect.size.width / 2.0,
                rect.origin.y + rect.size.height / 2.0,
            );
            crate::unicode::pointer_moved(&pane.view, point);
            return Ok(());
        }
        Action::Caret { target, after, .. } => {
            let pane = &controller.input_pane(Side::Original).pane;
            let at = position(pane, target)? + after;
            controller.window().makeFirstResponder(Some(&pane.view));
            pane.view.setSelectedRange(NSRange::new(at, 0));
            return show_description_from_menu(controller);
        }
        _ => {}
    }
    match action {
        Action::Setup => {
            paste(controller, Side::Original, LEFT);
            paste(controller, Side::Modified, RIGHT);
        }
        Action::TypeAtStart => {
            let view = &controller.input_pane(Side::Original).pane.view;
            controller.window().makeFirstResponder(Some(view));
            view.setSelectedRange(NSRange::new(0, 0));
            ffi::ime::commit_text(view, "zz");
        }
        Action::ViewMode(mode) => controller.run_command(Command::SetViewMode(mode)),
        Action::Invisible(invisible) => {
            let highlight = UnicodeHighlight {
                invisible_characters: invisible,
                ..controller.session_options().unicode_highlight
            };
            controller.run_command(Command::SetUnicodeHighlight(highlight));
        }
        Action::Crowded => {
            let text = "\u{200B}".repeat(MAX_HIGHLIGHTS + 1);
            paste(controller, Side::Original, &text);
        }
        Action::Hover { .. } | Action::Caret { .. } => {}
    }
    Ok(())
}

/// ペインのテキストで、最初の `target` の位置。
fn position(pane: &TextPane, target: u16) -> Result<usize, String> {
    ffi::appkit::copy_utf16(&pane.storage.string())
        .iter()
        .position(|&unit| unit == target)
        .ok_or_else(|| format!("U+{target:04X} がない"))
}

/// 編集メニューの「カーソル位置の文字の説明を表示」の項目を探し、そのアクションをキーボードの入力を
/// 受けているビューに送る（透明なウィンドウにはキーウィンドウがないため。edit の `press_find` と同じ）。
fn show_description_from_menu(controller: &WindowController) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
    let menu = NSApplication::sharedApplication(mtm)
        .mainMenu()
        .ok_or("メインメニューがない")?;
    let item = super::edit::find_item(&menu, sel!(showCharacterDescription:), 0)
        .ok_or("「カーソル位置の文字の説明を表示」の項目がない")?;
    let responder = controller
        .window()
        .firstResponder()
        .ok_or("ファーストレスポンダーがない")?;
    if ffi::controls::send_item_action_to(mtm, &item, &responder) {
        Ok(())
    } else {
        Err("アクションが受け手に届かなかった".to_owned())
    }
}

/// ポインタとカーソルの手の後の、浮き窓と読み上げ。
fn expect_shown(action: Action) -> Result<(), String> {
    let (panel, announced) = crate::unicode::shown_description();
    match action {
        Action::Hover { expect, .. } => expect_panel(panel.as_deref(), expect),
        Action::Caret { expect, .. } => {
            expect_panel(panel.as_deref(), expect)?;
            let announced = announced.unwrap_or_default();
            let ok = expect.map_or(announced == NO_DESCRIPTION, |expect| {
                announced.contains(expect)
            });
            if ok {
                Ok(())
            } else {
                Err(format!(
                    "読み上げが違う: 期待 {expect:?}、実際 {announced:?}"
                ))
            }
        }
        _ => Ok(()),
    }
}

/// 浮き窓が `expect` を含む説明を出している（`None` なら閉じている）。
fn expect_panel(panel: Option<&str>, expect: Option<&str>) -> Result<(), String> {
    let ok = match (panel, expect) {
        (None, None) => true,
        (Some(panel), Some(expect)) => panel.contains(expect),
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("浮き窓が違う: 期待 {expect:?}、実際 {panel:?}"))
    }
}

/// 入力ペインと、出している差分ペインのすべてで、枠が `targets` の文字の位置と一致する。
fn expect_panes(controller: &WindowController, targets: &[u16]) -> Result<(), String> {
    for side in SIDES {
        expect_pane(
            &controller.input_pane(side).pane,
            targets,
            &format!("{side:?} の入力"),
        )?;
        if !controller.diff_hidden(side) {
            expect_pane(
                controller.diff_text_pane(side),
                targets,
                &format!("{side:?} の差分"),
            )?;
        }
    }
    Ok(())
}

fn expect_pane(pane: &TextPane, targets: &[u16], name: &str) -> Result<(), String> {
    let text = ffi::appkit::copy_utf16(&pane.storage.string());
    let expected: Vec<(Range<usize>, u32)> = text
        .iter()
        .enumerate()
        .filter(|(_, unit)| targets.contains(unit))
        .map(|(at, &unit)| (at..at + 1, u32::from(unit)))
        .collect();
    let actual = pane
        .view
        .unicode_mark_ranges()
        .ok_or_else(|| format!("{name}: 枠の元がない"))?;
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "{name}: 枠が違う: 期待 {expected:?}、実際 {actual:?}（{:?}）",
            String::from_utf16_lossy(&text)
        ))
    }
}

/// 左は多すぎて枠を省き、バーで知らせる。右はそのまま。
fn expect_crowded(controller: &WindowController) -> Result<(), String> {
    let left = controller.input_pane(Side::Original);
    let marks = left.pane.view.unicode_mark_ranges();
    if marks != Some(Vec::new()) {
        return Err(format!("左の入力に枠が残っている: {marks:?}"));
    }
    let message = left.bar.crowded_text();
    if message.as_deref() != Some(Crowded::Invisible.message()) {
        return Err(format!("左のバーの知らせが違う: {message:?}"));
    }
    let right = controller.input_pane(Side::Modified);
    if let Some(message) = right.bar.crowded_text() {
        return Err(format!("右のバーに知らせが出ている: {message:?}"));
    }
    expect_pane(&right.pane, BOTH, "右の入力")
}

fn expect_no_crowded(controller: &WindowController) -> Result<(), String> {
    for side in SIDES {
        if let Some(message) = controller.input_pane(side).bar.crowded_text() {
            return Err(format!("{side:?} のバーに知らせが出ている: {message:?}"));
        }
    }
    Ok(())
}

/// 左の入力で、枠の色の画素が対象の文字の上にあり、ふつうの文字の上にない。
fn expect_frames(controller: &WindowController) -> Result<(), String> {
    let pane = &controller.input_pane(Side::Original).pane;
    let text = ffi::appkit::copy_utf16(&pane.storage.string());
    let find = |unit: u16| {
        text.iter()
            .position(|&found| found == unit)
            .ok_or_else(|| format!("U+{unit:04X} がない"))
    };
    // ゼロ幅の文字は幅のない矩形なので、左右に広げて枠の線を含める。
    let invisible = widen(
        pane.char_rect(find(ZERO_WIDTH_SPACE)?..find(ZERO_WIDTH_SPACE)? + 1),
        3.0,
    );
    let ambiguous = pane.char_rect(find(CYRILLIC_O)?..find(CYRILLIC_O)? + 1);
    let plain_start = find(u16::from(b'p'))?;
    let plain = pane.char_rect(plain_start..plain_start + 5);
    let counts = [invisible, ambiguous, plain]
        .map(|rect| ffi::snapshot::count_pixels(&pane.view, rect, is_frame_color));
    if counts[0] > 0 && counts[1] > 0 && counts[2] == 0 {
        Ok(())
    } else {
        Err(format!(
            "枠の色の画素の数が違う: 不可視 {}、紛らわしい {}、ふつう {}",
            counts[0], counts[1], counts[2]
        ))
    }
}

fn widen(rect: NSRect, by: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.origin.x - by, rect.origin.y),
        NSSize::new(rect.size.width + by + by, rect.size.height),
    )
}

/// editorWarning.foreground（ライト #BF8803、ダーク #CCA700）の系統の、青が弱い黄土色。ビットマップの
/// 色空間を経ると成分が変わる（ダークの #CCA700 は sRGB で (0.78, 0.67, 0.22) と読めた）ので、色相で
/// 見る。文字の黒・白・灰色と、差分の行の背景（薄い赤・緑）には当たらない。
fn is_frame_color([red, green, blue]: [f64; 3]) -> bool {
    red >= green && red - blue > 0.4 && green - blue > 0.3
}

fn finish(passed: bool) {
    metric("UNICODE_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
