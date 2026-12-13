//! `remap` の台本: 差分を計算し直したときに、差分ペインの選択と表示の上端を保つ（設計書 4 章）。
//!
//! 写し方は core の単体テストで確かめる。ここでは、表示より上に行を足しても見えていた行が押し下がらない
//! こと、選択した行を書き換えても選択がその行の同じ列に残ること、左右の上端がそろうことを、Side by Side
//! と Unified で確かめる。選択は、置き換えた範囲に掛からなければ `NSTextView` もずらすので、掛かる手
//! （選択した行の書き換え）で写し直しを確かめる。先頭を表示しているときに先頭へ行を足すと、写さずに
//! 先頭のままにする（足した行が見える）ことも確かめる。

use std::cell::RefCell;
use std::collections::VecDeque;

use objc2_foundation::{MainThreadMarker, NSRange};
use snipdiff_core::session::{Command, ViewMode};
use snipdiff_core::view::{RowHit, Side};

use super::view::{paste, read, when_settled};
use super::{SETTLE, after, metric, report_check, terminate};
use crate::ffi;
use crate::window::{WindowController, with_current};

/// 入力の行数。
const LINES: u32 = 200;
/// 表示の上端に置く段（小数部は段の中の位置を保つかを見るため）。
const TOP_ROW: f64 = 100.4;
/// 選択する行（表示より下の、変更のない行）。
const SELECTED: u32 = 120;
/// 選択する行の書き換え後の末尾。
const EDITED_SUFFIX: &str = " を変えた";
/// 確かめる差分ペイン（Unified でも残る右）。
const SIDE: Side = Side::Modified;
/// 段の小数部の許容差。
const FRACTION_TOLERANCE: f64 = 0.05;

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 左右に貼る。
    Setup,
    /// 先頭を表示したまま、右の先頭に行を足す。
    InsertAtTop,
    /// 表示の上端を `TOP_ROW` にし、`SELECTED` 行を選ぶ。見えている行と選択を控える。
    ScrollAndSelect,
    /// 右の先頭に行を足す。
    InsertAboveRight,
    /// 右の選択した行を書き換える。
    EditSelectedLine,
    /// 左の先頭に行を足す。
    InsertAboveLeft,
    /// Unified にする。
    Unified,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    name: &'static str,
    action: Action,
    /// 控えた上端の行と選択を保っているかを確かめるか。
    keeps: bool,
}

/// 控えた上端の行（テキストと段の小数部）と、選択した文字列。
#[derive(Clone, Debug, Default)]
struct Recorded {
    top_line: String,
    fraction: f64,
    selected: String,
}

/// 入力の版（足した行の数）。手ごとに書き換え、貼る文字列を作る。
#[derive(Clone, Copy, Debug, Default)]
struct Inputs {
    left_added: u32,
    right_added: u32,
    edited: bool,
}

thread_local! {
    static RECORDED: RefCell<Recorded> = RefCell::default();
    static INPUTS: RefCell<Inputs> = RefCell::default();
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let steps = [
        ("REMAP_SETUP", Action::Setup, false),
        ("REMAP_INSERT_AT_TOP", Action::InsertAtTop, false),
        ("REMAP_SCROLL_AND_SELECT", Action::ScrollAndSelect, false),
        ("REMAP_INSERT_ABOVE_RIGHT", Action::InsertAboveRight, true),
        ("REMAP_EDIT_SELECTED_LINE", Action::EditSelectedLine, true),
        ("REMAP_INSERT_ABOVE_LEFT", Action::InsertAboveLeft, true),
        ("REMAP_UNIFIED", Action::Unified, false),
        (
            "REMAP_UNIFIED_SCROLL_AND_SELECT",
            Action::ScrollAndSelect,
            false,
        ),
        ("REMAP_UNIFIED_INSERT_ABOVE", Action::InsertAboveRight, true),
    ]
    .map(|(name, action, keeps)| Step {
        name,
        action,
        keeps,
    });
    run(steps.into(), true);
}

fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    with_current(|controller| perform(controller, step.action));
    after(SETTLE, move || {
        when_settled(0, move || {
            let result = read(move |controller| check(controller, step))
                .unwrap_or_else(|| Err("ウィンドウがない".to_owned()));
            if let Err(reason) = &result {
                crate::diag::log!("{}: {reason}", step.name);
            }
            report_check(step.name, result.is_ok());
            run(steps, passed && result.is_ok());
        });
    });
}

fn perform(controller: &WindowController, action: Action) {
    let mut inputs = INPUTS.with_borrow(|inputs| *inputs);
    match action {
        Action::Setup => {}
        Action::InsertAtTop => inputs.right_added += 2,
        Action::ScrollAndSelect => {
            controller.scroll_diff_to_row(SIDE, TOP_ROW);
            select_line(controller);
            return;
        }
        Action::InsertAboveRight => inputs.right_added += 5,
        Action::EditSelectedLine => inputs.edited = true,
        Action::InsertAboveLeft => inputs.left_added += 3,
        Action::Unified => {
            controller.run_command(Command::SetViewMode(ViewMode::Unified));
            return;
        }
    }
    INPUTS.set(inputs);
    paste(controller, Side::Original, &left_text(inputs));
    paste(controller, Side::Modified, &right_text(inputs));
}

/// 左の入力。`行 1`〜`行 200` の前に、足した行を置く。
fn left_text(inputs: Inputs) -> String {
    let added = (1..=inputs.left_added).map(|n| format!("左に足した行 {n}\n"));
    let lines = (1..=LINES).map(|n| format!("行 {n}\n"));
    added.chain(lines).collect()
}

/// 右の入力。左と同じ行の 190 行目を書き換え（表示より下に変更を置く）、前に足した行を置く。
fn right_text(inputs: Inputs) -> String {
    let added = (1..=inputs.right_added).map(|n| format!("右に足した行 {n}\n"));
    let lines = (1..=LINES).map(|n| match n {
        190 => format!("行 {n} の変更\n"),
        SELECTED if inputs.edited => format!("行 {n}{EDITED_SUFFIX}\n"),
        _ => format!("行 {n}\n"),
    });
    added.chain(lines).collect()
}

/// `SELECTED` 行の文字列（`行 120`）を、右の差分ペインで選ぶ。Unified では最初の `行 120`（消した側の
/// 行があればそれ）を選ぶ。
fn select_line(controller: &WindowController) {
    let render = controller.diff_render(SIDE);
    let wanted: Vec<u16> = format!("行 {SELECTED}").encode_utf16().collect();
    let found = (1..=render.index.line_count())
        .find(|&line| render.index.line_text(&render.text, line) == wanted.as_slice());
    let Some(line) = found else {
        crate::diag::log!("選ぶ行が差分ペインにない");
        return;
    };
    let range = render.index.line_range(line);
    controller
        .diff_view(SIDE)
        .setSelectedRange(NSRange::from(range));
}

fn check(controller: &WindowController, step: Step) -> Result<(), String> {
    expect_aligned(controller)?;
    if matches!(step.action, Action::InsertAtTop) {
        return expect_first_row_added(controller);
    }
    let now = observe(controller)?;
    if !step.keeps {
        if matches!(step.action, Action::ScrollAndSelect) {
            if now.selected != format!("行 {SELECTED}") {
                return Err(format!("選べなかった: {:?}", now.selected));
            }
            RECORDED.set(now);
        }
        return Ok(());
    }
    let recorded = RECORDED.with_borrow(Clone::clone);
    if now.top_line != recorded.top_line {
        return Err(format!(
            "上端の行が変わった: 前 {:?}、後 {:?}",
            recorded.top_line, now.top_line
        ));
    }
    if (now.fraction - recorded.fraction).abs() > FRACTION_TOLERANCE {
        return Err(format!(
            "段の中の位置が変わった: 前 {}、後 {}",
            recorded.fraction, now.fraction
        ));
    }
    if now.selected != recorded.selected {
        return Err(format!(
            "選択が変わった: 前 {:?}、後 {:?}",
            recorded.selected, now.selected
        ));
    }
    // 書き換えた行が選択に掛かるのはこの手だけ（Unified では消した側の `行 120` を選ぶ）。
    if matches!(step.action, Action::EditSelectedLine) {
        expect_selection_on_edited_line(controller)?;
    }
    Ok(())
}

/// 差分ペインの今の上端の行と選択。
fn observe(controller: &WindowController) -> Result<Recorded, String> {
    let top = controller
        .diff_top_row(SIDE)
        .ok_or("上端の段を読めない")?
        .max(0.0);
    let whole = top.floor();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0 以上に丸めた段の小数部を捨てる。段の数は u32 に収まる"
    )]
    let row = whole as u32;
    let render = controller.diff_render(SIDE);
    let RowHit::Line(line) = render.model.hit_row(row) else {
        return Err(format!("上端の段 {row} が行でない（すき間）"));
    };
    let top_line = String::from_utf16_lossy(render.index.line_text(&render.text, line));
    let selection = controller.diff_view(SIDE).selectedRange();
    let text = ffi::appkit::copy_utf16(&controller.diff_storage(SIDE).string());
    let selected = text
        .get(selection.location..selection.end())
        .map(String::from_utf16_lossy)
        .ok_or("選択がテキストの外にある")?;
    Ok(Recorded {
        top_line,
        fraction: top - whole,
        selected,
    })
}

/// 選択が、書き換えた行の先頭にある（行の同じ列に残っている）か。
fn expect_selection_on_edited_line(controller: &WindowController) -> Result<(), String> {
    let render = controller.diff_render(SIDE);
    let selection = controller.diff_view(SIDE).selectedRange();
    let line = render.index.line_of_offset(selection.location);
    let text = String::from_utf16_lossy(render.index.line_text(&render.text, line));
    let start = render.index.line_start(line);
    if text == format!("行 {SELECTED}{EDITED_SUFFIX}") && selection.location == start {
        Ok(())
    } else {
        Err(format!(
            "選択が書き換えた行の先頭にない: 行 {text:?}、選択の位置 {}（行頭 {start}）",
            selection.location
        ))
    }
}

/// 表示が先頭のままで、右の差分ペインの最初の段が、足した行の 1 行目である。
fn expect_first_row_added(controller: &WindowController) -> Result<(), String> {
    let top = controller.diff_top_row(SIDE).ok_or("上端の段を読めない")?;
    if top.abs() > FRACTION_TOLERANCE {
        return Err(format!("先頭に足したら、上端が段 {top} に動いた"));
    }
    let render = controller.diff_render(SIDE);
    let RowHit::Line(line) = render.model.hit_row(0) else {
        return Err("右の最初の段が行でない（すき間）".to_owned());
    };
    let first = String::from_utf16_lossy(render.index.line_text(&render.text, line));
    if first == "右に足した行 1" {
        Ok(())
    } else {
        Err(format!("右の最初の段が足した行でない: {first:?}"))
    }
}

/// Side by Side では左右の上端の段がそろう。
fn expect_aligned(controller: &WindowController) -> Result<(), String> {
    if controller.diff_hidden(Side::Original) {
        return Ok(());
    }
    let [left, right] = [Side::Original, Side::Modified].map(|side| controller.diff_top_row(side));
    match (left, right) {
        (Some(left), Some(right)) if (left - right).abs() < FRACTION_TOLERANCE => Ok(()),
        _ => Err(format!("左右の上端がそろわない: 左 {left:?}、右 {right:?}")),
    }
}

fn finish(passed: bool) {
    metric("REMAP_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
