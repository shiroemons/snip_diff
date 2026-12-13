//! `panel` の台本: 差分パネルのヘッダー・区切りのドラッグの範囲・幅による表示の形の自動切替（設計書 9 章）。
//!
//! 区切りの範囲の式は単体テストで確かめる。ここでは、ヘッダーの部品のアクションが届くか、畳み方と
//! 部品の絵・説明が合うか、分割ビューのデリゲートが範囲を返すか、ウィンドウの幅を変えたときに表示の形・
//! ヘッダー・ステータスバー・メニューの印がそろって変わるかを確かめる。

use std::collections::VecDeque;

use objc2_app_kit::{NSButton, NSControl, NSSplitViewDelegate as _};
use objc2_foundation::{MainThreadMarker, NSSize};
use snipdiff_core::session::ViewMode;
use snipdiff_core::view::Side;

use super::fold::{SIDE_BY_SIDE_TAG, UNIFIED_TAG, expect_view_mode_checked};
use super::view::{read, when_settled};
use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::chrome::{DIFF_HEADER_HEIGHT, NARROW_TEXT};
use crate::ffi;
use crate::window::{DIFF_PANEL_HEIGHT, PanelLayout, WindowController, with_current};

/// 幅による切替の境目（900pt）をまたぐウィンドウの中身の幅。
const NARROW: f64 = 880.0;
const WIDE: f64 = 1400.0;
/// 利用者が区切りをドラッグして決める差分パネルの高さ（初期の高さとも、ドラッグの範囲の端とも違う値）。
const RESIZED: f64 = 280.0;

#[derive(Clone, Copy, Debug)]
enum Action {
    Keep,
    /// ヘッダーの表示の形の切り替えで、`segment` 番目を選ぶ。
    Segment(isize),
    /// ヘッダーの最小化（0）か最大化（1）のボタンを押す。
    PanelButton(usize),
    /// 区切りを動かして、差分パネルの高さを変える（利用者のドラッグと同じく分割ビューの位置を変える）。
    Resize(f64),
    /// ウィンドウの中身の幅を変える。
    Width(f64),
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
    let steps: [(&'static str, Action, Check); 14] = [
        ("PANEL_HEADER", Action::Keep, |controller| {
            expect_layout(controller, ViewMode::SideBySide, ViewMode::SideBySide)?;
            expect_panel(controller, PanelLayout::Split)
        }),
        (
            "PANEL_SEGMENT_UNIFIED",
            Action::Segment(UNIFIED_TAG),
            |controller| expect_layout(controller, ViewMode::Unified, ViewMode::Unified),
        ),
        (
            "PANEL_SEGMENT_SIDE_BY_SIDE",
            Action::Segment(SIDE_BY_SIDE_TAG),
            |controller| expect_layout(controller, ViewMode::SideBySide, ViewMode::SideBySide),
        ),
        ("PANEL_MINIMIZE", Action::PanelButton(0), |controller| {
            expect_panel(controller, PanelLayout::DiffMinimized)
        }),
        (
            "PANEL_MINIMIZE_RESTORE",
            Action::PanelButton(0),
            |controller| expect_panel(controller, PanelLayout::Split),
        ),
        ("PANEL_MAXIMIZE", Action::PanelButton(1), |controller| {
            expect_panel(controller, PanelLayout::DiffMaximized)
        }),
        (
            "PANEL_MAXIMIZE_RESTORE",
            Action::PanelButton(1),
            |controller| expect_panel(controller, PanelLayout::Split),
        ),
        ("PANEL_DRAG_RANGE", Action::Keep, expect_drag_range),
        // ドラッグで変えた高さを、最小化から戻したときにも保つ。
        ("PANEL_RESIZE", Action::Resize(RESIZED), |controller| {
            expect_panel_height(controller, PanelLayout::Split, RESIZED)
        }),
        (
            "PANEL_RESIZE_MINIMIZE",
            Action::PanelButton(0),
            |controller| expect_panel(controller, PanelLayout::DiffMinimized),
        ),
        (
            "PANEL_RESIZE_RESTORE",
            Action::PanelButton(0),
            |controller| expect_panel_height(controller, PanelLayout::Split, RESIZED),
        ),
        ("PANEL_NARROW", Action::Width(NARROW), |controller| {
            expect_layout(controller, ViewMode::SideBySide, ViewMode::Unified)
        }),
        (
            "PANEL_NARROW_SIDE_BY_SIDE",
            Action::Segment(SIDE_BY_SIDE_TAG),
            |controller| {
                // 幅が狭い間は Side by Side を押しても Unified のまま。選択も Unified に戻す。
                expect_layout(controller, ViewMode::SideBySide, ViewMode::Unified)
            },
        ),
        ("PANEL_WIDE", Action::Width(WIDE), |controller| {
            expect_layout(controller, ViewMode::SideBySide, ViewMode::SideBySide)
        }),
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
            run(steps, passed && result.is_ok());
        });
    });
}

fn perform(controller: &WindowController, action: Action) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let click = |control: &NSControl| {
        if !ffi::controls::send_action(mtm, control) {
            crate::diag::log!("部品のアクションが受け手に届かなかった");
        }
    };
    match action {
        Action::Keep => {}
        Action::Segment(segment) => {
            let control = controller.diff_header().layout_control();
            control.setSelectedSegment(segment);
            click(control);
        }
        Action::PanelButton(index) => {
            let button: &NSButton = controller.diff_header().panel_buttons()[index];
            click(button);
        }
        Action::Resize(height) => {
            let split = controller.panels_split();
            let available = split.frame().size.height - split.dividerThickness();
            split.setPosition_ofDividerAtIndex(available - height, 0);
        }
        Action::Width(width) => {
            let window = controller.window();
            let height = window
                .contentView()
                .map_or(0.0, |content| content.frame().size.height);
            window.setContentSize(NSSize::new(width, height));
        }
    }
}

/// 利用者が選んだ表示の形が `chosen`、実際の表示の形が `shown` で、左の差分ペイン・ヘッダーの選択と
/// 説明・ステータスバー・表示メニューの印がそれに合うか。
fn expect_layout(
    controller: &WindowController,
    chosen: ViewMode,
    shown: ViewMode,
) -> Result<(), String> {
    let unified = shown == ViewMode::Unified;
    let narrow = chosen != shown;
    let control = controller.diff_header().layout_control();
    let segment = control.selectedSegment();
    let tooltip = control.toolTip().map(|tip| tip.to_string());
    let status = controller.status_bar().texts().status;
    let expected_segment = if unified {
        UNIFIED_TAG
    } else {
        SIDE_BY_SIDE_TAG
    };
    let expected_text = narrow.then(|| NARROW_TEXT.to_owned());
    if controller.view_mode() != chosen
        || controller.displayed_view_mode() != shown
        || controller.diff_hidden(Side::Original) != unified
        || segment != expected_segment
        || tooltip != expected_text
        || status != expected_text
    {
        return Err(format!(
            "表示の形が違う: 期待 選択 {chosen:?} 表示 {shown:?}、実際 選択 {:?} 表示 {:?} 左を隠す {} \
             区切り {segment} 説明 {tooltip:?} ステータス {status:?}",
            controller.view_mode(),
            controller.displayed_view_mode(),
            controller.diff_hidden(Side::Original),
        ));
    }
    expect_view_mode_checked(expected_segment)
}

/// 差分パネルの畳み方が `expected` で、ヘッダーが見えたまま、ボタンの説明がそれに合うか。分割しているときの
/// 高さは初期の高さ。
fn expect_panel(controller: &WindowController, expected: PanelLayout) -> Result<(), String> {
    expect_panel_height(controller, expected, DIFF_PANEL_HEIGHT)
}

/// `expect_panel` と同じで、分割しているときの差分パネルの高さが `split_height` か。
fn expect_panel_height(
    controller: &WindowController,
    expected: PanelLayout,
    split_height: f64,
) -> Result<(), String> {
    let layout = controller.panel_layout();
    let height = controller.diff_panel_frame_height();
    let header = controller.diff_header().view.frame().size.height;
    let tips: Vec<Option<String>> = controller
        .diff_header()
        .panel_buttons()
        .iter()
        .map(|button| button.toolTip().map(|tip| tip.to_string()))
        .collect();
    let expected_tips = match expected {
        PanelLayout::Split => ["パネルを最小化", "差分を最大化"],
        PanelLayout::DiffMinimized => ["パネルを復元", "差分を最大化"],
        PanelLayout::DiffMaximized => ["パネルを最小化", "元のサイズに戻す"],
    }
    .map(|tip| Some(tip.to_owned()));
    let expected_height = match expected {
        PanelLayout::Split => Some(split_height),
        PanelLayout::DiffMinimized => Some(DIFF_HEADER_HEIGHT),
        PanelLayout::DiffMaximized => None,
    };
    let height_ok = expected_height.is_none_or(|expected| (height - expected).abs() <= 1.0);
    if layout != expected
        || tips != expected_tips
        || !height_ok
        || (header - DIFF_HEADER_HEIGHT).abs() > 0.5
    {
        return Err(format!(
            "畳み方が違う: 期待 {expected:?}、実際 {layout:?} 高さ {height} ヘッダー {header} \
             説明 {tips:?}"
        ));
    }
    Ok(())
}

/// 上下の分割のデリゲートが、差分パネルの高さを 200 から（中身の高さ − 100）× 0.8 までに収めるか。
fn expect_drag_range(controller: &WindowController) -> Result<(), String> {
    let split = controller.panels_split();
    let delegate = split.delegate().ok_or("上下の分割にデリゲートがない")?;
    let content = controller
        .window()
        .contentView()
        .map_or(0.0, |content| content.frame().size.height);
    let available = split.frame().size.height - split.dividerThickness();
    let min = delegate.splitView_constrainMinCoordinate_ofSubviewAt(split, 0.0, 0);
    let max = delegate.splitView_constrainMaxCoordinate_ofSubviewAt(split, available, 0);
    let tallest = available - min;
    let shortest = available - max;
    let expected_tallest = (content - 100.0) * 0.8;
    if (tallest - expected_tallest).abs() > 0.5 || (shortest - 200.0).abs() > 0.5 {
        return Err(format!(
            "ドラッグの範囲が違う: 期待 200〜{expected_tallest}、実際 {shortest}〜{tallest}"
        ));
    }
    Ok(())
}

fn finish(passed: bool) {
    metric("PANEL_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
