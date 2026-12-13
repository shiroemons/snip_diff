//! `controls` の台本: 制御文字の記号（設計書 2.1・5 章）。
//!
//! U+2028 で改行しないこと（4 枚のペインとも、前後の文字が同じ行に載る）、記号の箱の幅（C0 制御文字は
//! 1 桁、双方向の書式制御文字は名札の 8 桁、U+2028 は U+FFFD の 1 桁）、記号の背景の画素が記号の上にだけ
//! あることを、設定の切り替えの前後で確かめる。

use std::collections::VecDeque;

use objc2_foundation::MainThreadMarker;
use snipdiff_core::session::Command;
use snipdiff_core::view::Side;

use super::view::{paste, read, when_settled};
use super::{SETTLE, after, metric, report_check, terminate};
use crate::chrome::SIDES;
use crate::ffi;
use crate::window::{TextPane, WindowController, with_current};

/// C0 制御文字（␁ で描く）。
const START_OF_HEADING: u16 = 0x0001;
/// 行区切り（改行させず、U+FFFD で描く）。
const LINE_SEPARATOR: u16 = 0x2028;
/// 右から左の上書き（[U+202E] の名札で描く）。
const RIGHT_TO_LEFT_OVERRIDE: u16 = 0x202E;

const LEFT: &str = "a\u{0001}b\nc\u{2028}d\ne\u{202E}f\nplain";
const RIGHT: &str = "a\u{0001}b\nc\u{2028}d\ne\u{202E}f\nplain\nadded";

#[derive(Clone, Copy, Debug)]
enum Action {
    Setup,
    /// 設定の renderControlCharacters を切り替える。
    Render(bool),
}

struct Step {
    name: &'static str,
    action: Action,
    /// 記号を描く設定か（確かめる幅と画素が変わる）。
    render: bool,
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let steps = [
        Step {
            name: "CONTROLS_SETUP",
            action: Action::Setup,
            render: true,
        },
        Step {
            name: "CONTROLS_OFF",
            action: Action::Render(false),
            render: false,
        },
        Step {
            name: "CONTROLS_ON",
            action: Action::Render(true),
            render: true,
        },
    ];
    run(steps.into(), true);
}

fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    with_current(|controller| match step.action {
        Action::Setup => {
            paste(controller, Side::Original, LEFT);
            paste(controller, Side::Modified, RIGHT);
        }
        Action::Render(on) => controller.run_command(Command::SetRenderControlCharacters(on)),
    });
    after(SETTLE, move || {
        when_settled(0, move || {
            let render = step.render;
            let result = read(move |controller| expect_panes(controller, render))
                .unwrap_or_else(|| Err("ウィンドウがない".to_owned()));
            if let Err(reason) = &result {
                crate::diag::log!("{}: {reason}", step.name);
            }
            report_check(step.name, result.is_ok());
            run(steps, passed && result.is_ok());
        });
    });
}

/// 4 枚のペインで、記号の箱と画素が `render` の設定どおりか。
fn expect_panes(controller: &WindowController, render: bool) -> Result<(), String> {
    for side in SIDES {
        expect_pane(&controller.input_pane(side).pane, render)
            .map_err(|reason| format!("{side:?} の入力: {reason}"))?;
        expect_pane(controller.diff_text_pane(side), render)
            .map_err(|reason| format!("{side:?} の差分: {reason}"))?;
    }
    Ok(())
}

fn expect_pane(pane: &TextPane, render: bool) -> Result<(), String> {
    let text = ffi::appkit::copy_utf16(&pane.storage.string());
    let find = |unit: u16| {
        text.iter()
            .position(|&found| found == unit)
            .ok_or_else(|| format!("U+{unit:04X} がない"))
    };
    let column = pane
        .view
        .font()
        .map_or(0.0, |font| font.maximumAdvancement().width);
    let separator = find(LINE_SEPARATOR)?;
    // U+2028 の前後の文字が同じ行に載る。
    let before = pane.char_rect(separator - 1..separator);
    let after = pane.char_rect(separator + 1..separator + 2);
    if (before.origin.y - after.origin.y).abs() > 0.5 {
        return Err(format!(
            "U+2028 で改行した: 前 y={}、後 y={}",
            before.origin.y, after.origin.y
        ));
    }
    let expected = [
        (START_OF_HEADING, if render { 1.0 } else { 0.0 }),
        (LINE_SEPARATOR, 1.0),
        (RIGHT_TO_LEFT_OVERRIDE, if render { 8.0 } else { 0.0 }),
    ];
    for (unit, columns) in expected {
        let at = find(unit)?;
        let width = pane.char_rect(at..at + 1).size.width;
        let expected = columns * column;
        if (width - expected).abs() > 0.5 {
            return Err(format!(
                "U+{unit:04X} の幅が違う: 期待 {columns} 桁（{expected}pt）、実際 {width}pt"
            ));
        }
    }
    // 記号の背景は C0 制御文字と名札の上にだけある（U+FFFD は本文と同じ色で、背景なし）。
    let plain = find(u16::from(b'p'))?;
    let counts = [
        (START_OF_HEADING, render),
        (RIGHT_TO_LEFT_OVERRIDE, render),
        (LINE_SEPARATOR, false),
    ]
    .into_iter()
    .map(|(unit, drawn)| {
        let at = find(unit)?;
        let rect = pane.char_rect(at..at + 1);
        let count = ffi::snapshot::count_pixels(&pane.view, rect, is_control_background);
        Ok((unit, drawn, count))
    })
    .collect::<Result<Vec<_>, String>>()?;
    let plain_count = ffi::snapshot::count_pixels(
        &pane.view,
        pane.char_rect(plain..plain + 5),
        is_control_background,
    );
    let wrong: Vec<String> = counts
        .iter()
        .filter(|&&(_, drawn, count)| (count > 0) != drawn)
        .map(|(unit, drawn, count)| format!("U+{unit:04X}（描く {drawn}）{count} 画素"))
        .chain((plain_count > 0).then(|| format!("ふつうの文字 {plain_count} 画素")))
        .collect();
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(format!("記号の背景の画素が違う: {}", wrong.join("、")))
    }
}

/// Monaco の `mtkcontrol` の背景（rgb(150, 0, 0)）の系統の、暗い赤。ビットマップの色空間を経ると成分が
/// 変わる（(0.53, 0.17, 0.03) と読めた）ので、赤が緑と青より十分に強いかで見る。文字の黒・白・灰色、枠の
/// 黄土色（緑も強い）、差分の行の背景（薄い赤・緑）には当たらない。
fn is_control_background([red, green, blue]: [f64; 3]) -> bool {
    red > 0.45 && red - green > 0.25 && blue < 0.1
}

fn finish(passed: bool) {
    metric("CONTROLS_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
