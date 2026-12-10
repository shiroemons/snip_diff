//! `unicode` の台本: 不可視・紛らわしい文字の枠（設計書 5 章の前景、8 章）。
//!
//! 枠を描く文字の正解は、表示中のテキストの中の対象の文字（ゼロ幅スペースとキリル文字の о）の位置と
//! する。打鍵の直後は、次の検出の結果が届く前に（同じ実行ループの中で）確かめ、編集の窓で位置を
//! ずらしていることを見る。

use std::collections::VecDeque;
use std::ops::Range;

use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize};
use snipdiff_core::session::{Command, UnicodeHighlight, ViewMode};
use snipdiff_core::unicode::{Crowded, MAX_HIGHLIGHTS};
use snipdiff_core::view::Side;

use super::view::{paste, read, when_settled};
use super::{SETTLE, after, metric, report_check, terminate};
use crate::chrome::SIDES;
use crate::ffi;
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
}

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
        perform(controller, step.action);
        if let Some(check) = step.immediate {
            immediate = check(controller).map_err(|reason| format!("直後: {reason}"));
        }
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

fn perform(controller: &WindowController, action: Action) {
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
    if let Some(mtm) = objc2_foundation::MainThreadMarker::new() {
        terminate(mtm);
    }
}
