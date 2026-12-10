//! `compact` の台本: Compact（設計書 4・5 章）。
//!
//! Compact の文字範囲の求め方は core のフィクスチャと乱択の試験で確かめる。ここでは、ヘッダーと
//! メニューから切り替えが届くか、差分ペインが Compact の描き方に変わるか（行の背景・すき間の斜線・
//! +/- の印を描かず、文字の範囲だけを Compact の色で塗る）、折りたたむか、切り替えで行の差分を計算し
//! 直さずに使い回すか、Compact のまま表示の形を変えたり編集したりしても Compact で描くか、上限で文字の
//! 強調を粗く塗ったらステータスバーに簡易表示と理由を出すかを確かめる。

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Duration;

use objc2::runtime::Sel;
use objc2::sel;
use objc2_app_kit::NSControlStateValueOn;
use objc2_foundation::MainThreadMarker;
use snipdiff_core::compute::StageTimings;
use snipdiff_core::view::{
    BackgroundCommand, CharRange, CharRangeKind, ColorRole, Side, draw_pane,
};

use super::fold::{SIDE_BY_SIDE_TAG, UNIFIED_TAG, click_view_mode};
use super::view::{click_menu_item, find_menu_item, paste, read, when_settled};
use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::chrome::{COMPACT_SIMPLIFIED_TOOLTIP, SIDES};
use crate::diff_view::DEFAULT_DRAW_OPTIONS;
use crate::ffi;
use crate::window::{WindowController, with_current};

/// 左の行数。
const LINES: u32 = 30;
/// 右で末尾に " x" を足す行。
const APPENDED: u32 = 15;
/// 右でこの行の後に空行を足す。
const BLANK_AFTER: u32 = 20;
/// 右で消す左の行。
const REMOVED: u32 = 25;
/// 編集の手で、右の末尾に " y" を足す行。
const EDITED: u32 = 5;
/// 粗く塗る手の 1 行の文字数。左右で全部の文字が違うので、編集距離（2 倍）が Compact の上限
/// （`CompactLimits::DEFAULT` の 4096）を超える。
const COARSE_COLUMNS: usize = 5_000;

thread_local! {
    /// 最後に差し替えた世代の core の段ごとの時間。行の差分を使い回したかの判定に使う。
    static LAST_CORE: Cell<Option<StageTimings>> = const { Cell::new(None) };
}

/// 世代を差し替えた直後に呼ばれる。
pub(super) fn applied(report: &crate::window::ApplyReport) {
    LAST_CORE.set(Some(report.core));
}

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 左を `LINES` 行、右を `right(false)` にする。
    Setup,
    /// 差分パネルのヘッダーの Compact のチェックボックス。
    Checkbox,
    /// 表示メニューの項目を、クリックしたときと同じく実行する。
    Menu(Sel),
    /// 表示 > Unified / Side by Side。
    ViewMode(isize),
    /// 右を `right(true)` にする。
    Edit,
    /// 左右に、編集距離が Compact の上限を超える 1 行の書き換えを貼る。
    Coarse,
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
    let steps: [(&'static str, Action, Check); 9] = [
        ("COMPACT_OFF", Action::Setup, |controller| {
            expect_compact(controller, false)?;
            expect_line_backgrounds(controller, Side::Modified, true)
        }),
        ("COMPACT_ON", Action::Checkbox, |controller| {
            expect_compact(controller, true)?;
            expect_reused()?;
            if !controller.has_folds() {
                return Err("Compact なのに折りたたんでいない".to_owned());
            }
            expect_ranges(controller, Side::Original, REMOVED, &[text(0, 7)])?;
            expect_ranges(controller, Side::Original, APPENDED, &[])?;
            expect_ranges(controller, Side::Modified, APPENDED, &[text(7, 9)])?;
            expect_ranges(controller, Side::Modified, BLANK_AFTER + 1, &[empty_line()])?;
            expect_line_backgrounds(controller, Side::Modified, false)?;
            expect_compact_roles(controller, Side::Original, &[ColorRole::CompactRemovedText])?;
            expect_compact_roles(
                controller,
                Side::Modified,
                &[
                    ColorRole::CompactInsertedText,
                    ColorRole::CompactInsertedEmptyLine,
                ],
            )
        }),
        (
            "COMPACT_UNIFIED",
            Action::ViewMode(UNIFIED_TAG),
            |controller| {
                if !controller.diff_hidden(Side::Original) {
                    return Err("Unified なのに左の差分ペインが出ている".to_owned());
                }
                expect_compact_pane(controller, Side::Modified, true)?;
                // Unified の 1 枚のペインでも、削除した行は元の側、追加した行は変更後の側の範囲で塗る。
                expect_ranges(controller, Side::Original, REMOVED, &[text(0, 7)])?;
                expect_ranges(controller, Side::Modified, APPENDED, &[text(7, 9)])
            },
        ),
        ("COMPACT_EDIT", Action::Edit, |controller| {
            expect_compact_pane(controller, Side::Modified, true)?;
            expect_ranges(controller, Side::Modified, EDITED, &[text(6, 8)])
        }),
        (
            "COMPACT_SIDE_BY_SIDE",
            Action::ViewMode(SIDE_BY_SIDE_TAG),
            |controller| {
                expect_compact(controller, true)?;
                expect_ranges(controller, Side::Modified, EDITED, &[text(6, 8)])
            },
        ),
        (
            "COMPACT_OFF_AGAIN",
            Action::Menu(sel!(toggleCompact:)),
            |controller| {
                expect_compact(controller, false)?;
                expect_reused()?;
                if controller.has_folds() {
                    return Err("Compact を切ったのに折りたたんだまま".to_owned());
                }
                expect_line_backgrounds(controller, Side::Modified, true)
            },
        ),
        // 上限で文字の強調を粗く塗ったら、ステータスバーに簡易表示と理由を出す（計画書の段階 2）。
        ("COMPACT_COARSE_OFF", Action::Coarse, |controller| {
            expect_compact(controller, false)?;
            expect_status(controller, None)
        }),
        (
            "COMPACT_COARSE_ON",
            Action::Menu(sel!(toggleCompact:)),
            |controller| {
                expect_compact(controller, true)?;
                expect_status(controller, Some(COMPACT_SIMPLIFIED_TOOLTIP))
            },
        ),
        (
            "COMPACT_COARSE_OFF_AGAIN",
            Action::Menu(sel!(toggleCompact:)),
            |controller| {
                expect_compact(controller, false)?;
                expect_status(controller, None)
            },
        ),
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
            let passed = passed && result.is_ok();
            // 角丸と色の見た目は画像で目で確かめる（書き出し先があるときだけ）。
            match snapshot_name(step.name) {
                Some(name) if std::env::var_os("SNIPDIFF_SNAPSHOT_DIR").is_some() => {
                    super::write_snapshots_in_both_appearances(name, move || run(steps, passed));
                }
                _ => run(steps, passed),
            }
        });
    });
}

/// 手の後に書き出す画像の名前（`snapshot-<名前>-light.png` と `snapshot-<名前>-dark.png`）。
fn snapshot_name(step: &str) -> Option<&'static str> {
    match step {
        "COMPACT_ON" => Some("compact-side-by-side"),
        "COMPACT_UNIFIED" => Some("compact-unified"),
        _ => None,
    }
}

fn perform(controller: &WindowController, action: Action) {
    match action {
        Action::Setup => {
            paste(controller, Side::Original, &left());
            paste(controller, Side::Modified, &right(false));
        }
        Action::Checkbox => {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            if !ffi::controls::send_action(mtm, controller.diff_header().compact_checkbox()) {
                crate::diag::log!("Compact のチェックボックスのアクションが届かなかった");
            }
        }
        Action::Menu(action) => {
            if !click_menu_item(action) {
                crate::diag::log!("メニューの項目を実行できなかった: {action}");
            }
        }
        Action::ViewMode(tag) => {
            if !click_view_mode(tag) {
                crate::diag::log!("表示の形の項目を実行できなかった: {tag}");
            }
        }
        Action::Edit => paste(controller, Side::Modified, &right(true)),
        Action::Coarse => {
            let line = |unit: &str| format!("before\n{}\nafter\n", unit.repeat(COARSE_COLUMNS));
            paste(controller, Side::Original, &line("a"));
            paste(controller, Side::Modified, &line("b"));
        }
    }
}

/// ステータスバーの状態が、出さない（`None`）か、簡易表示でツールチップが `tooltip` か。
fn expect_status(controller: &WindowController, tooltip: Option<&str>) -> Result<(), String> {
    let texts = controller.status_bar().texts();
    let expected = tooltip.map(|tooltip| (Some("簡易表示"), Some(tooltip)));
    let actual = (texts.status.as_deref(), texts.status_tooltip.as_deref());
    match expected {
        None if actual.0.is_none() => Ok(()),
        Some(expected) if actual == expected => Ok(()),
        _ => Err(format!(
            "ステータスバーの状態が違う: 期待 {expected:?}、実際 {actual:?}"
        )),
    }
}

fn left() -> String {
    (1..=LINES)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 右の入力。`APPENDED` 行目の末尾に " x" を足し、`BLANK_AFTER` 行目の後に空行を足し、`REMOVED` 行目を
/// 消す。`edited` なら `EDITED` 行目の末尾にも " y" を足す。
fn right(edited: bool) -> String {
    let mut lines = Vec::new();
    for line in 1..=LINES {
        match line {
            REMOVED => continue,
            APPENDED => lines.push(format!("line {line} x")),
            EDITED if edited => lines.push(format!("line {line} y")),
            _ => lines.push(format!("line {line}")),
        }
        if line == BLANK_AFTER {
            lines.push(String::new());
        }
    }
    lines.join("\n")
}

const fn text(start: u32, end: u32) -> CharRange {
    CharRange {
        start,
        end,
        kind: CharRangeKind::Compact,
    }
}

const fn empty_line() -> CharRange {
    CharRange {
        start: 0,
        end: 0,
        kind: CharRangeKind::CompactEmptyLine,
    }
}

/// 出しているペインが Compact で描くか、ヘッダーのチェックボックスとメニューの印が `on` か。
/// Compact なら +/- の印を出さず、Compact でなければ変更の行に印を出す。
fn expect_compact(controller: &WindowController, on: bool) -> Result<(), String> {
    let sides: &[Side] = if controller.diff_hidden(Side::Original) {
        &[Side::Modified]
    } else {
        &SIDES
    };
    for &side in sides {
        expect_compact_pane(controller, side, on)?;
    }
    let checkbox = controller.diff_header().compact_checkbox().state() == NSControlStateValueOn;
    if checkbox != on {
        return Err(format!("Compact のチェックボックスが違う: 期待 {on}"));
    }
    let checked = find_menu_item(sel!(toggleCompact:)).and_then(|(menu, index)| {
        menu.update();
        Some(menu.itemAtIndex(index)?.state() == NSControlStateValueOn)
    });
    if checked != Some(on) {
        return Err(format!(
            "表示 > Compact の印が違う: 期待 {on}、実際 {checked:?}"
        ));
    }
    Ok(())
}

/// `side` の差分ペインの表示モデルが Compact か、ガターの +/- の印の有無が Compact と合っているか。
fn expect_compact_pane(controller: &WindowController, side: Side, on: bool) -> Result<(), String> {
    let render = controller.diff_render(side);
    if render.model.compact() != on {
        return Err(format!("{side:?} の差分ペインの Compact が違う: 期待 {on}"));
    }
    let signs = controller
        .diff_gutter(side)
        .visible_rows()
        .iter()
        .any(|row| row.sign.is_some());
    // Compact でないときは、どちらのペインにも変更の行が見えている。
    if signs == on {
        return Err(format!(
            "{side:?} のガターの +/- の印が違う: Compact {on} で印 {signs}"
        ));
    }
    Ok(())
}

/// 差分を計算し直さずに使い回したか（索引と差分の段の時間が 0）。
fn expect_reused() -> Result<(), String> {
    match LAST_CORE.get() {
        Some(core) if core.index == Duration::ZERO && core.diff == Duration::ZERO => Ok(()),
        other => Err(format!("行の差分を計算し直した: {other:?}")),
    }
}

/// 出しているペインのうち、`side` の側の行 `line` を表示している行の文字範囲が `expected` か。
fn expect_ranges(
    controller: &WindowController,
    side: Side,
    line: u32,
    expected: &[CharRange],
) -> Result<(), String> {
    let pane = if controller.diff_hidden(Side::Original) {
        Side::Modified
    } else {
        side
    };
    let render = controller.diff_render(pane);
    let Some(view_line) = render
        .model
        .lines()
        .iter()
        .find(|view_line| view_line.source == side && view_line.line == line)
    else {
        return Err(format!("{side:?} の {line} 行目が表示されていない"));
    };
    if view_line.char_ranges == expected {
        Ok(())
    } else {
        Err(format!(
            "{side:?} の {line} 行目の文字範囲が違う: 期待 {expected:?}、実際 {:?}",
            view_line.char_ranges
        ))
    }
}

/// `side` の差分ペインの全行の背景の命令。
fn backgrounds(controller: &WindowController, side: Side) -> Vec<BackgroundCommand> {
    let render = controller.diff_render(side);
    let lines = 1..render.index.line_count() + 2;
    draw_pane(
        &render.model,
        render.pane_text(),
        lines,
        &[],
        DEFAULT_DRAW_OPTIONS,
    )
    .backgrounds
}

/// 行の背景とすき間の斜線を描くか。
fn expect_line_backgrounds(
    controller: &WindowController,
    side: Side,
    drawn: bool,
) -> Result<(), String> {
    let found = backgrounds(controller, side).iter().any(|command| {
        matches!(
            command,
            BackgroundCommand::LineBackground { .. } | BackgroundCommand::GapFill { .. }
        )
    });
    if found == drawn {
        Ok(())
    } else {
        Err(format!(
            "{side:?} の行の背景とすき間の斜線が違う: 期待 {drawn}、実際 {found}"
        ))
    }
}

/// Compact の範囲を塗る命令の色の役割が、上から順に `roles` か。
fn expect_compact_roles(
    controller: &WindowController,
    side: Side,
    roles: &[ColorRole],
) -> Result<(), String> {
    let found: Vec<ColorRole> = backgrounds(controller, side)
        .iter()
        .filter_map(|command| match command {
            BackgroundCommand::CompactBackground { role, .. } => Some(*role),
            _ => None,
        })
        .collect();
    if found == roles {
        Ok(())
    } else {
        Err(format!(
            "{side:?} の Compact の色が違う: 期待 {roles:?}、実際 {found:?}"
        ))
    }
}

fn finish(passed: bool) {
    metric("COMPACT_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
