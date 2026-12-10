//! `view` の台本: 行番号のガター（設計書 5 章）。
//!
//! 行番号と印の決め方は core の単体テストで確かめる。ここでは、ガターが本文の行と同じ y に並ぶか、
//! すき間を飛ばすか、行数の桁で幅が変わるか、Enter の直後（同じ実行ループ）に行数が変わるかを確かめる。

use std::cell::Cell;
use std::collections::VecDeque;

use objc2_app_kit::NSScrollView;
use objc2_foundation::{MainThreadMarker, NSPoint, NSRange, NSString};
use snipdiff_core::view::{ChangeSign, MIN_GUTTER_DIGITS, Side, gutter_digits};

use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::chrome::SIDES;
use crate::ffi;
use crate::ffi::ruler::GutterRuler;
use crate::gutter::GutterRow;
use crate::window::{WindowController, with_current};

/// 左に貼る文字列（5 行目は末尾の空の行）。
const LEFT: &str = "a\nb\nc\nd\n";
/// 右に貼る文字列。2 行目の書き換えと、5 行目の追加（左は 5 行目の前がすき間になる）。
const RIGHT: &str = "a\nB\nc\nd\ne\n";
/// 右の行数を 4 桁にする文字列の行数。
const WIDE_LINES: usize = 1_000;
/// その 1 行の文字数。ペインより広くして横にスクロールできるようにする。行が短いと、AppKit が横の位置を
/// 左端に寄せるので、ガターの幅の違いによる横のずれが起きず、確かめられない。
const WIDE_COLUMNS: usize = 400;
/// スクロール同期を確かめるときに動かす段数。
const SCROLL_ROWS: f64 = 10.0;
/// 検査の前に差分の計算が終わるのを待つ回数（`SETTLE` ごと）。
const DIFF_WAIT_TRIES: u32 = 30;

thread_local! {
    /// Enter を打った直後（同じ実行ループの中）に読んだ左の入力のガターの行数。
    static COUNT_AFTER_ENTER: Cell<Option<u32>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 何もしない（起動時に読み込んだ入力のまま確かめる）。
    Keep,
    /// 両側を名前のないペーストボードから置き換える。
    Setup,
    /// 左の入力の末尾で Enter を打つ。
    Enter,
    /// 右を、`RIGHT` の後に `WIDE_COLUMNS` 文字の行を `WIDE_LINES` 行足したものに置き換える。足した行は
    /// 挿入になるので、差分の計算は軽い。
    Widen,
    /// 左の差分ペインを縦にスクロールする（右はスクロール同期で付いてくる）。
    ScrollDiff,
}

/// 手の後の状態を確かめ、違えば理由を返す。
type Check = fn(&WindowController) -> Result<(), String>;

struct Step {
    name: &'static str,
    action: Action,
    check: Check,
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let steps: [(&'static str, Action, Check); 5] = [
        ("VIEW_GUTTER_LOADED", Action::Keep, expect_tiled),
        ("VIEW_GUTTER", Action::Setup, |controller| {
            for side in SIDES {
                expect_input_rows(controller, side)?;
            }
            expect_diff_rows(controller)?;
            expect_digits(controller, [MIN_GUTTER_DIGITS; 2])?;
            expect_tiled(controller)
        }),
        ("VIEW_GUTTER_ENTER", Action::Enter, |controller| {
            // 前の行数（末尾の空の行を含めて 5 行）から 1 行増えている。
            let expected = Some(6);
            let at_once = COUNT_AFTER_ENTER.get();
            let now = controller.input_pane(Side::Original).gutter.line_count();
            if at_once != expected || now != expected {
                return Err(format!(
                    "Enter の後の行数が違う: 期待 {expected:?}、直後 {at_once:?}、後 {now:?}"
                ));
            }
            expect_input_rows(controller, Side::Original)
        }),
        ("VIEW_GUTTER_WIDE", Action::Widen, |controller| {
            // 末尾の空の行を含めた右の行数。
            let lines = RIGHT.lines().count() + WIDE_LINES + 1;
            let wide = gutter_digits(u32::try_from(lines).unwrap_or(u32::MAX));
            expect_digits(controller, [MIN_GUTTER_DIGITS, wide])?;
            let [narrow, wide] = SIDES.map(|side| controller.diff_gutter(side).ruleThickness());
            if wide <= narrow {
                return Err(format!(
                    "右のガターが広がっていない: 左 {narrow}、右 {wide}"
                ));
            }
            expect_tiled(controller)
        }),
        // 左右でガターの幅が違うまま、左のスクロールに右を合わせても、右の本文がガターに隠れない。
        ("VIEW_GUTTER_SYNC", Action::ScrollDiff, expect_tiled),
    ];
    let steps = steps
        .into_iter()
        .map(|(name, action, check)| Step {
            name,
            action,
            check,
        })
        .collect();
    run(steps, true);
}

/// 1 手ずつ実行し、実行ループを挟んでから確かめる。
fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    with_current(|controller| perform(controller, step.action));
    post_event_boundary();
    after(SETTLE, move || {
        when_settled(0, move || {
            let result = read(step.check).unwrap_or_else(|| Err("ウィンドウがない".to_owned()));
            if let Err(reason) = &result {
                crate::diag::log!("{}: {reason}", step.name);
            }
            report_check(step.name, result.is_ok());
            run(steps, passed && result.is_ok());
        });
    });
}

/// 差分の計算が終わってから `then` を呼ぶ。`DIFF_WAIT_TRIES` 回待っても終わらなければ、そのまま呼ぶ
/// （古い差分を見た検査が落ちる）。
fn when_settled(tries: u32, then: impl FnOnce() + Send + 'static) {
    let busy = read(WindowController::diff_in_flight).unwrap_or(false);
    if busy && tries < DIFF_WAIT_TRIES {
        after(SETTLE, move || when_settled(tries + 1, then));
    } else {
        then();
    }
}

fn perform(controller: &WindowController, action: Action) {
    match action {
        Action::Keep => {}
        Action::Setup => {
            paste(controller, Side::Original, LEFT);
            paste(controller, Side::Modified, RIGHT);
        }
        Action::Enter => {
            let input = controller.input_pane(Side::Original);
            let view = &input.pane.view;
            controller.window().makeFirstResponder(Some(view));
            view.setSelectedRange(NSRange::new(view.string().length(), 0));
            ffi::ime::commit_text(view, "\n");
            COUNT_AFTER_ENTER.set(input.gutter.line_count());
        }
        Action::Widen => {
            let line = format!("{}\n", "x".repeat(WIDE_COLUMNS));
            let text = format!("{RIGHT}{}", line.repeat(WIDE_LINES));
            paste(controller, Side::Modified, &text);
        }
        Action::ScrollDiff => {
            if !controller.scroll_diff_by_rows(SCROLL_ROWS) {
                crate::diag::log!("差分ペインがスクロールしなかった");
            }
        }
    }
}

fn paste(controller: &WindowController, side: Side, text: &str) {
    let pasted = ffi::pasteboard::with_private_string(&NSString::from_str(text), |pasteboard| {
        controller.paste_replace(side, pasteboard);
    });
    if pasted.is_none() {
        crate::diag::log!("名前のないペーストボードに載せられなかった");
    }
}

/// 入力ペインのガターが、1 行目から行数まで、行の高さずつ下に並ぶか。
fn expect_input_rows(controller: &WindowController, side: Side) -> Result<(), String> {
    let input = controller.input_pane(side);
    let rows = input.gutter.visible_rows();
    let count = input.gutter.line_count().unwrap_or(0);
    let numbers: Vec<u32> = rows.iter().map(|row| row.number).collect();
    if numbers != (1..=count).collect::<Vec<_>>() || rows.iter().any(|row| row.sign.is_some()) {
        return Err(format!(
            "{side:?} の入力の行番号が違う: {numbers:?}（行数 {count}）"
        ));
    }
    expect_evenly_spaced(controller, &rows)
}

/// 差分ペインのガターの行番号と印が、`LEFT` と `RIGHT` の差分のとおりか。左の末尾の空の行の前の
/// すき間を飛ばし、右の同じ段の行と同じ高さに並ぶか。
fn expect_diff_rows(controller: &WindowController) -> Result<(), String> {
    let [left, right] = SIDES.map(|side| controller.diff_gutter(side).visible_rows());
    let signs = |rows: &[GutterRow]| -> Vec<(u32, Option<ChangeSign>)> {
        rows.iter().map(|row| (row.number, row.sign)).collect()
    };
    let removed = Some(ChangeSign::Removed);
    let inserted = Some(ChangeSign::Inserted);
    let expected_left = vec![(1, None), (2, removed), (3, None), (4, None), (5, None)];
    let expected_right = vec![
        (1, None),
        (2, inserted),
        (3, None),
        (4, None),
        (5, inserted),
        (6, None),
    ];
    if signs(&left) != expected_left || signs(&right) != expected_right {
        return Err(format!(
            "差分の行番号と印が違う: 左 {:?}、右 {:?}",
            signs(&left),
            signs(&right)
        ));
    }
    // 左右は同じ段が同じ高さに並ぶ。左の 5 行目は右の 6 行目と同じ段（間に 1 段のすき間）。
    let offset = |rows: &[GutterRow], number: u32| {
        let top = |number| {
            rows.iter()
                .find(|row| row.number == number)
                .map(|row| row.top)
        };
        Some(top(number)? - top(1)?)
    };
    let pairs = [(2, 2), (4, 4), (5, 6)];
    for (left_number, right_number) in pairs {
        let (Some(a), Some(b)) = (offset(&left, left_number), offset(&right, right_number)) else {
            return Err(format!("行 {left_number} / {right_number} がない"));
        };
        if (a - b).abs() > 0.5 {
            return Err(format!(
                "左の {left_number} 行目と右の {right_number} 行目の高さが違う: {a} と {b}"
            ));
        }
    }
    let gap = offset(&left, 5).unwrap_or(0.0) - offset(&left, 4).unwrap_or(0.0);
    if 2.0f64.mul_add(-controller.line_height(), gap).abs() > 0.5 {
        return Err(format!(
            "左の 4 行目と 5 行目の間がすき間 1 段分でない: {gap}"
        ));
    }
    Ok(())
}

fn expect_evenly_spaced(controller: &WindowController, rows: &[GutterRow]) -> Result<(), String> {
    let height = controller.line_height();
    let uneven = rows
        .windows(2)
        .find(|pair| ((pair[1].top - pair[0].top) - height).abs() > 0.5);
    match uneven {
        Some(pair) => Err(format!("行の間隔が行の高さと違う: {pair:?}")),
        None => Ok(()),
    }
}

/// 4 枚のペインで、本文の表示領域がガターの右に並び、ガターに隠れていないか（ガターの幅が変わった後も）。
pub(super) fn expect_tiled(controller: &WindowController) -> Result<(), String> {
    for side in SIDES {
        let input = controller.input_pane(side);
        let panes: [(&str, &NSScrollView, &GutterRuler); 2] = [
            ("入力", &input.pane.scroll, &input.gutter),
            (
                "差分",
                controller.diff_scroll(side),
                controller.diff_gutter(side),
            ),
        ];
        for (kind, scroll, gutter) in panes {
            let Some(document) = scroll.documentView() else {
                return Err(format!("{side:?} の{kind}ペインに本文のビューがない"));
            };
            // 本文の左端（文書の x = 0）とガターの右端を、どちらもスクロールビューの座標で比べる。
            let left = scroll
                .convertPoint_fromView(NSPoint::ZERO, Some(&document))
                .x;
            let ruler = gutter.frame();
            let ruler_right = ruler.origin.x + ruler.size.width;
            // 余白は、ガターの幅を整数に切り上げた分（1 未満）まで認める。
            if !(-0.5..1.0).contains(&(left - ruler_right)) {
                let clip = scroll.contentView();
                return Err(format!(
                    "{side:?} の{kind}ペインの本文がガターとずれている: 本文の左端 {left}、ガターの右端 \
                     {ruler_right}、クリップの左端 {}、クリップの原点 {}、内側の余白 {}",
                    clip.frame().origin.x,
                    clip.bounds().origin.x,
                    clip.contentInsets().left,
                ));
            }
        }
    }
    Ok(())
}

/// 入力ペインと差分ペインのガターの桁数が、左右それぞれ `expected` か。
fn expect_digits(controller: &WindowController, expected: [u32; 2]) -> Result<(), String> {
    let digits = |count: Option<u32>| count.map(gutter_digits);
    let input = SIDES.map(|side| digits(controller.input_pane(side).gutter.line_count()));
    let diff = SIDES.map(|side| digits(controller.diff_gutter(side).line_count()));
    let expected = expected.map(Some);
    if input == expected && diff == expected {
        Ok(())
    } else {
        Err(format!(
            "ガターの桁数が違う: 期待 {expected:?}、入力 {input:?}、差分 {diff:?}"
        ))
    }
}

/// 最後の手まで済んだら終了する。
fn finish(passed: bool) {
    metric("VIEW_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}

/// メインスレッドのウィンドウから値を読む。
fn read<R>(read: impl FnOnce(&WindowController) -> R) -> Option<R> {
    let mut value = None;
    with_current(|controller| value = Some(read(controller)));
    value
}
