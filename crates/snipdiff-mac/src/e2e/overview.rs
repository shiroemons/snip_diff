//! `overview` の台本: overview ruler（差分パネルの右端の、変更の位置を示す帯。設計書 4 章）。
//!
//! 帯の縦の位置・つまみの大きさと位置・重なりのまとめ方の式は core の単体テストで確かめる。ここでは、
//! 帯が差分パネルの右端に置かれるか、帯の位置が実際のレイアウトの行の位置と合うか（段の数から求めた文書の
//! 高さが、全体をレイアウトした高さと合うか）、押す・ドラッグで変更後の側のペインがスクロールし左が
//! 付いてくるか、つまみの色の切り替え、Compact で隠して差分ペインに幅を渡すか、Unified の帯の位置を
//! 確かめる。ホイールはイベントを合成できないので、手で確かめる。

use std::cell::Cell;
use std::collections::VecDeque;

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::sel;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_foundation::{MainThreadMarker, NSPoint};
use snipdiff_core::view::{MIN_ZONE_HEIGHT, OverviewScroll, OverviewZone, Side};

use super::fold::{UNIFIED_TAG, click_view_mode};
use super::view::{click_menu_item, paste, read, when_settled};
use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::overview::OVERVIEW_WIDTH;
use crate::window::{WindowController, with_current};

/// 左の行数。スクロールできる長さにする。
const LINES: u32 = 400;
/// 右で末尾に " x" を足す行。
const CHANGED: u32 = 10;
/// 右で消す左の行。
const REMOVED: u32 = 200;
/// 右でこの行の後に `INSERTED` 行を足す。
const INSERT_AFTER: u32 = 350;
const INSERTED: u32 = 3;
/// つまみをドラッグする量（pt）。
const DRAG: f64 = 40.0;
/// 位置の比べの許容（pt）。つまみの位置は整数に丸めるので 1 まで認める。
const TOLERANCE: f64 = 1.0;

thread_local! {
    /// 最後に押した位置の y（帯の座標）。
    static PRESS_Y: Cell<f64> = const { Cell::new(0.0) };
    /// 最後に押したときのつまみの上端。
    static PRESS_SLIDER_TOP: Cell<f64> = const { Cell::new(0.0) };
}

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 左を `LINES` 行、右を `right()` にする。
    Setup,
    /// 帯の高さの `fraction` の位置を押す（離さない）。
    Press(f64),
    /// つまみの中央を押す（離さない）。
    PressSlider,
    /// 押した位置から `delta` だけドラッグする。
    Drag(f64),
    Release,
    /// ポインタがつまみの上に入る・出る。
    Hover(bool),
    /// 表示メニューの項目を、クリックしたときと同じく実行する。
    Menu(Sel),
    /// 表示 > Unified / Side by Side。
    ViewMode(isize),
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
    let steps: [(&'static str, Action, Check); 13] = [
        ("OVERVIEW_LAYOUT", Action::Setup, |controller| {
            expect_layout(controller)?;
            expect_zones(controller, false)?;
            expect_slider_at_top(controller)
        }),
        ("OVERVIEW_CLICK", Action::Press(0.5), |controller| {
            expect_clicked(controller)?;
            // つまみの外で押したので、押している間の色にはしない（Monaco の :active はつまみの上だけ）。
            expect_tone(controller, "normal")
        }),
        ("OVERVIEW_CLICK_RELEASE", Action::Release, |controller| {
            expect_tone(controller, "normal")
        }),
        ("OVERVIEW_HOLD", Action::PressSlider, |controller| {
            expect_tone(controller, "active")
        }),
        ("OVERVIEW_DRAG", Action::Drag(DRAG), |controller| {
            expect_dragged(controller)?;
            expect_tone(controller, "active")
        }),
        ("OVERVIEW_DRAG_RELEASE", Action::Release, |controller| {
            expect_tone(controller, "normal")
        }),
        ("OVERVIEW_HOVER", Action::Hover(true), |controller| {
            expect_tone(controller, "hover")
        }),
        ("OVERVIEW_HOVER_EXIT", Action::Hover(false), |controller| {
            expect_tone(controller, "normal")
        }),
        ("OVERVIEW_END", Action::Press(1.0), expect_at_end),
        ("OVERVIEW_END_RELEASE", Action::Release, |_| Ok(())),
        (
            "OVERVIEW_COMPACT",
            Action::Menu(sel!(toggleCompact:)),
            expect_hidden,
        ),
        (
            "OVERVIEW_COMPACT_OFF",
            Action::Menu(sel!(toggleCompact:)),
            |controller| {
                expect_layout(controller)?;
                expect_zones(controller, false)
            },
        ),
        (
            "OVERVIEW_UNIFIED",
            Action::ViewMode(UNIFIED_TAG),
            |controller| {
                expect_layout(controller)?;
                expect_zones(controller, true)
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
            // 帯とつまみの色の見た目は画像で目で確かめる（書き出し先があるときだけ）。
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
        "OVERVIEW_DRAG_RELEASE" => Some("overview-side-by-side"),
        "OVERVIEW_UNIFIED" => Some("overview-unified"),
        _ => None,
    }
}

fn perform(controller: &WindowController, action: Action) {
    let height = controller.overview_view().frame().size.height;
    match action {
        Action::Setup => {
            paste(controller, Side::Original, &left());
            paste(controller, Side::Modified, &right());
        }
        Action::Press(fraction) => {
            // 端ちょうどは帯の外になるので、1pt 内側を押す。
            press(controller, (height * fraction).clamp(1.0, height - 1.0));
        }
        Action::PressSlider => {
            let slider = controller.overview_view().overview().slider_frame();
            press(controller, slider.origin.y + slider.size.height / 2.0);
        }
        Action::Drag(delta) => {
            if let Some(event) = mouse(
                controller,
                NSEventType::LeftMouseDragged,
                PRESS_Y.get() + delta,
            ) {
                controller.overview_view().mouseDragged(&event);
            }
        }
        Action::Release => {
            if let Some(event) = mouse(controller, NSEventType::LeftMouseUp, PRESS_Y.get()) {
                controller.overview_view().mouseUp(&event);
            }
        }
        Action::Hover(entered) => {
            let slider = controller.overview_view().overview().slider_frame();
            let y = slider.origin.y + slider.size.height / 2.0;
            if let Some(event) = mouse(controller, NSEventType::MouseMoved, y) {
                let view = controller.overview_view();
                if entered {
                    view.mouseEntered(&event);
                } else {
                    view.mouseExited(&event);
                }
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
    }
}

fn press(controller: &WindowController, y: f64) {
    PRESS_Y.set(y);
    PRESS_SLIDER_TOP.set(
        controller
            .overview_view()
            .overview()
            .slider_frame()
            .origin
            .y,
    );
    if let Some(event) = mouse(controller, NSEventType::LeftMouseDown, y) {
        controller.overview_view().mouseDown(&event);
    }
}

/// 帯の横の中央、帯の座標の `y` のマウスのイベント。
fn mouse(controller: &WindowController, kind: NSEventType, y: f64) -> Option<Retained<NSEvent>> {
    MainThreadMarker::new()?;
    let view = controller.overview_view();
    let point = view.convertPoint_toView(NSPoint::new(OVERVIEW_WIDTH / 2.0, y), None);
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        point,
        NSEventModifierFlags::empty(),
        0.0,
        controller.window().windowNumber(),
        None,
        0,
        1,
        1.0,
    )
}

fn left() -> String {
    (1..=LINES)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 右の入力。`CHANGED` 行目の末尾に " x" を足し、`REMOVED` 行目を消し、`INSERT_AFTER` 行目の後に
/// `INSERTED` 行を足す。
fn right() -> String {
    let mut lines = Vec::new();
    for line in 1..=LINES {
        match line {
            REMOVED => continue,
            CHANGED => lines.push(format!("line {line} x")),
            _ => lines.push(format!("line {line}")),
        }
        if line == INSERT_AFTER {
            lines.extend((1..=INSERTED).map(|n| format!("inserted {n}")));
        }
    }
    lines.join("\n")
}

/// 帯が見えていて、幅 30 で差分ペインの右に、差分パネルの右端まで、差分ペインと同じ高さで置かれるか。
fn expect_layout(controller: &WindowController) -> Result<(), String> {
    let view = controller.overview_view();
    let frame = view.frame();
    let split = controller.diff_split_frame();
    let panel_width = controller.panels_split().frame().size.width;
    let right = frame.origin.x + frame.size.width;
    if view.isHidden()
        || (frame.size.width - OVERVIEW_WIDTH).abs() > 0.5
        || (frame.origin.x - (split.origin.x + split.size.width)).abs() > 0.5
        || (right - panel_width).abs() > 0.5
        || (frame.size.height - split.size.height).abs() > 0.5
    {
        return Err(format!(
            "帯の置き場所が違う: 隠す {} 帯 {frame:?} 差分ペイン {split:?} パネルの幅 {panel_width}",
            view.isHidden()
        ));
    }
    Ok(())
}

/// Compact で帯を隠し、差分ペインが差分パネルの全体の幅を使うか。
fn expect_hidden(controller: &WindowController) -> Result<(), String> {
    let split = controller.diff_split_frame();
    let panel_width = controller.panels_split().frame().size.width;
    if !controller.overview_view().isHidden() || (split.size.width - panel_width).abs() > 0.5 {
        return Err(format!(
            "Compact で帯を隠していない: 隠す {} 差分ペインの幅 {} パネルの幅 {panel_width}",
            controller.overview_view().isHidden(),
            split.size.width
        ));
    }
    Ok(())
}

/// 帯の列・位置が、実際のレイアウトの変更の行の位置から求めた位置と合うか。
///
/// 期待の位置は、変更の行をペインのテキストから文字で探し、その行の実際の上端の y と、全体をレイアウトした
/// 文書の高さから求める（段の数と索引を使わない）。Unified は 1 枚のペインで両方の列を決める。
fn expect_zones(controller: &WindowController, unified: bool) -> Result<(), String> {
    let ruler_height = controller.overview_view().frame().size.height;
    let document = controller.diff_document_height(Side::Modified);
    let content = controller.overview_view().overview().scale().content_height;
    if (document - content).abs() > 0.5 {
        return Err(format!(
            "段から求めた文書の高さ {content} が、レイアウトした高さ {document} と違う"
        ));
    }
    let (removed_side, added_side) = if unified {
        (Side::Modified, Side::Modified)
    } else {
        (Side::Original, Side::Modified)
    };
    let changes = [
        (Side::Original, removed_side, format!("line {CHANGED}"), 1),
        (Side::Original, removed_side, format!("line {REMOVED}"), 1),
        (Side::Modified, added_side, format!("line {CHANGED} x"), 1),
        (
            Side::Modified,
            added_side,
            "inserted 1".to_owned(),
            INSERTED,
        ),
    ];
    let line_height = controller.line_height();
    let ratio = ruler_height / document;
    let mut expected = Vec::new();
    for (lane, side, text, rows) in changes {
        let line = find_line(controller, side, &text)
            .ok_or_else(|| format!("{side:?} のペインに「{text}」の行がない"))?;
        let top = controller
            .diff_line_y(side, line)
            .ok_or("行の位置を読めない")?;
        let (y1, y2) = (
            ratio * top,
            ratio * f64::from(rows).mul_add(line_height, top),
        );
        let half = ((y2 - y1) / 2.0).max(MIN_ZONE_HEIGHT / 2.0);
        let center = f64::midpoint(y1, y2).clamp(half, ruler_height - half);
        expected.push(OverviewZone {
            lane,
            top: center - half,
            bottom: center + half,
        });
    }
    let order = |zone: &OverviewZone| (zone.lane == Side::Modified, zone.top);
    expected.sort_by(|a, b| {
        order(a)
            .partial_cmp(&order(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let actual = controller.overview_view().overview().zones(ruler_height);
    let matches = actual.len() == expected.len()
        && actual.iter().zip(&expected).all(|(a, e)| {
            a.lane == e.lane && (a.top - e.top).abs() <= 0.5 && (a.bottom - e.bottom).abs() <= 0.5
        });
    if !matches {
        return Err(format!("帯が違う: 期待 {expected:?}、実際 {actual:?}"));
    }
    Ok(())
}

/// ペインのテキストで、文字がちょうど `text` の表示行。
fn find_line(controller: &WindowController, side: Side, text: &str) -> Option<u32> {
    let render = controller.diff_render(side);
    let target: Vec<u16> = text.encode_utf16().collect();
    (1..=render.index.line_count()).find(|&line| {
        let range = render.index.line_start(line)..render.index.line_end(line);
        render.text.get(range).is_some_and(|units| units == target)
    })
}

/// 読み込んだ直後は上端にいて、つまみが帯の上端にあり、Monaco と同じ高さか。
fn expect_slider_at_top(controller: &WindowController) -> Result<(), String> {
    let clip = controller.diff_clip(Side::Modified);
    let document = controller.diff_document_height(Side::Modified);
    let slider = controller.overview_view().overview().slider_frame();
    let visible = clip.size.height;
    let expected_height = (visible * visible / document).floor().max(20.0);
    if clip.origin.y.abs() > 0.5
        || slider.origin.y.abs() > 0.5
        || (slider.size.height - expected_height).abs() > TOLERANCE
    {
        return Err(format!(
            "つまみが違う: 期待 上端 0 高さ {expected_height}、実際 {slider:?} スクロール {}",
            clip.origin.y
        ));
    }
    Ok(())
}

/// 押した位置につまみの中心が来るようにスクロールし、左が付いてきたか。
fn expect_clicked(controller: &WindowController) -> Result<(), String> {
    let y = PRESS_Y.get();
    let expected = scroll_state(controller).scroll_top_for_click(y);
    expect_scroll_top(controller, expected)?;
    let slider = controller.overview_view().overview().slider_frame();
    let center = slider.origin.y + slider.size.height / 2.0;
    if (center - y).abs() > TOLERANCE {
        return Err(format!("つまみの中心 {center} が押した位置 {y} にない"));
    }
    Ok(())
}

/// つまみを `DRAG` だけ動かした分スクロールし、つまみも同じだけ動いたか。
fn expect_dragged(controller: &WindowController) -> Result<(), String> {
    let start = PRESS_SLIDER_TOP.get();
    let expected = scroll_state(controller).scroll_top_for_drag(start, DRAG);
    expect_scroll_top(controller, expected)?;
    let top = controller
        .overview_view()
        .overview()
        .slider_frame()
        .origin
        .y;
    if (top - (start + DRAG)).abs() > TOLERANCE {
        return Err(format!("つまみの上端 {top} が {start} + {DRAG} にない"));
    }
    Ok(())
}

/// 帯の下端を押すと末尾までスクロールし、つまみの下端が帯の下端に来るか。
fn expect_at_end(controller: &WindowController) -> Result<(), String> {
    let clip = controller.diff_clip(Side::Modified);
    let document = controller.diff_document_height(Side::Modified);
    expect_scroll_top(controller, document - clip.size.height)?;
    let slider = controller.overview_view().overview().slider_frame();
    let bottom = slider.origin.y + slider.size.height;
    let height = controller.overview_view().frame().size.height;
    if (bottom - height).abs() > TOLERANCE {
        return Err(format!("つまみの下端 {bottom} が帯の下端 {height} にない"));
    }
    Ok(())
}

/// 文書の全体をレイアウトした高さで作った、今のスクロールの状態。
fn scroll_state(controller: &WindowController) -> OverviewScroll {
    let clip = controller.diff_clip(Side::Modified);
    OverviewScroll {
        visible: clip.size.height,
        content: controller.diff_document_height(Side::Modified),
        scroll_top: clip.origin.y,
    }
}

/// 変更後の側のペインの上端が `expected` で、左のペインが同じ段を上端にしているか。
fn expect_scroll_top(controller: &WindowController, expected: f64) -> Result<(), String> {
    let actual = controller.diff_clip(Side::Modified).origin.y;
    if (actual - expected).abs() > TOLERANCE {
        return Err(format!(
            "スクロールの位置が違う: 期待 {expected}、実際 {actual}"
        ));
    }
    let rows = [Side::Original, Side::Modified].map(|side| controller.diff_top_row(side));
    if let [Some(left), Some(right)] = rows
        && (left - right).abs() > 0.01
    {
        return Err(format!("左右の上端の段がずれた: 左 {left} 右 {right}"));
    }
    Ok(())
}

fn expect_tone(controller: &WindowController, expected: &str) -> Result<(), String> {
    let tone = controller.overview_view().overview().slider_tone();
    if tone != expected {
        return Err(format!("つまみの色が違う: 期待 {expected}、実際 {tone}"));
    }
    Ok(())
}

fn finish(passed: bool) {
    metric("OVERVIEW_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
