//! `fold` の台本: Unified と折りたたみ（設計書 4 章）。
//!
//! 折りたたむ範囲の決め方・引き継ぎ・Unified の行の並びは core の単体テストで確かめる。ここでは、
//! メニューと帯のクリックが届くか、差分ペインの表示行・帯・行番号が射影のとおりに変わるか、
//! Unified で左のペインを隠すか、折りたたんだ表示で変更箇所へ移れるかを確かめる。

use std::cell::Cell;
use std::collections::VecDeque;

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::sel;
use objc2_app_kit::{NSControlStateValueOn, NSMenu};
use objc2_foundation::MainThreadMarker;
use snipdiff_core::highlight::Language;
use snipdiff_core::session::{Command, DefaultEol, Defaults, Options};
use snipdiff_core::view::{ChangeSign, Layout, Side};

use super::view::{
    MenuKey, click_menu_item, expect_at, find_menu_item, paste, press, read, when_settled,
};
use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::chrome::SIDES;
use crate::window::{WindowController, with_current};

/// 入力の行数と、右で書き換える行（1 始まり）。
const LINES: u32 = 30;
const FIRST_CHANGE: u32 = 15;
/// 引き継ぎを確かめるときに、右で書き換える 2 つ目の行。
const SECOND_CHANGE: u32 = 25;
/// 表示 > Unified / Side by Side の項目のタグ。
pub(super) const UNIFIED_TAG: isize = 0;
pub(super) const SIDE_BY_SIDE_TAG: isize = 1;

thread_local! {
    /// 最後に帯を押したとき、帯の上と判定されたか。
    static BAND_CLICKED: Cell<Option<bool>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 言語を JavaScript にし、左を `LINES` 行、右をその `FIRST_CHANGE` 行目を書き換えたものにする。
    Setup,
    /// 設定の hideUnchangedRegions を変える（設定の画面ができるまでは既定値の反映で変える）。
    HideUnchanged(bool),
    /// 折りたたみを一度やめてからやり直す（開いた範囲を引き継がずに折りたたみ直す）。
    Refold,
    /// 差分ペインの `index` 番目の帯を押す。
    ClickBand(Side, usize),
    /// 表示メニューの項目を、クリックしたときと同じく実行する。
    Menu(Sel),
    /// 表示 > Unified / Side by Side。
    ViewMode(isize),
    /// 右の `SECOND_CHANGE` 行目も書き換える。
    EditSecond,
    Key(MenuKey),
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
    let steps: [(&'static str, Action, Check); 11] = [
        ("FOLD_OFF", Action::Setup, |controller| {
            expect_panes(controller, Layout::SideBySide, &[], LINES)
        }),
        ("FOLD_ON", Action::HideUnchanged(true), |controller| {
            // 変更の前後 3 行を残す（12〜18 行目）。上は 11 行、下は 12 行を隠す。
            expect_panes(controller, Layout::SideBySide, &[11, 12], 7)?;
            expect_numbers(controller, &(12..=18).collect::<Vec<_>>())?;
            expect_menu_enabled(true)
        }),
        (
            "FOLD_CLICK",
            Action::ClickBand(Side::Modified, 0),
            |controller| {
                expect_clicked()?;
                // 上から 3 行と下から 3 行を開く。
                expect_panes(controller, Layout::SideBySide, &[5, 12], 13)
            },
        ),
        (
            "FOLD_EXPAND_ALL",
            Action::Menu(sel!(expandAllFolds:)),
            |controller| {
                expect_panes(controller, Layout::SideBySide, &[], LINES)?;
                expect_menu_enabled(false)
            },
        ),
        ("FOLD_CARRY_OVER", Action::EditSecond, |controller| {
            // 前の世代で見えていた行は、編集の後も見えたまま。
            expect_panes(controller, Layout::SideBySide, &[], LINES)
        }),
        ("FOLD_REFOLD", Action::Refold, |controller| {
            // 上は 11 行、2 つの変更の間（16〜24 行目）は前後 3 行を残して 3 行を隠す。下は 5 行で隠さない。
            expect_panes(controller, Layout::SideBySide, &[11, 3], LINES - 14)
        }),
        (
            "FOLD_UNIFIED",
            Action::ViewMode(UNIFIED_TAG),
            |controller| {
                expect_view_mode_checked(UNIFIED_TAG)?;
                // 見える行は 12〜14・15（削除と追加）・16〜18・22〜24・25（削除と追加）・26〜30。
                expect_panes(controller, Layout::Unified, &[11, 3], 18)?;
                expect_unified_gutter(controller)
            },
        ),
        (
            "FOLD_UNIFIED_CLICK",
            Action::ClickBand(Side::Modified, 1),
            |controller| {
                expect_clicked()?;
                // 3 行の帯は、上下から 3 行ずつ開くと帯ごとなくなる。
                expect_panes(controller, Layout::Unified, &[11], 21)
            },
        ),
        (
            "FOLD_SIDE_BY_SIDE",
            Action::ViewMode(SIDE_BY_SIDE_TAG),
            |controller| {
                expect_view_mode_checked(SIDE_BY_SIDE_TAG)?;
                expect_panes(controller, Layout::SideBySide, &[11], LINES - 11)
            },
        ),
        ("FOLD_NAV", Action::Key(MenuKey::F7), |controller| {
            // 右の表示行は 12 行目から始まるので、15 行目は 4 行目。
            expect_at(
                controller,
                Side::Modified,
                4,
                "変更 1/2: 削除 1 行、追加 1 行",
            )
        }),
        (
            "FOLD_OFF_AGAIN",
            Action::HideUnchanged(false),
            |controller| expect_panes(controller, Layout::SideBySide, &[], LINES),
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
            // 帯と Unified の見た目は画像で目で確かめる（書き出し先があるときだけ）。
            if std::env::var_os("SNIPDIFF_SNAPSHOT_DIR").is_some()
                && let Some(name) = snapshot_name(step.name)
            {
                super::write_snapshot(name);
            }
            run(steps, passed && result.is_ok());
        });
    });
}

/// 手の後に書き出す画像の名前（`snapshot-<名前>.png`）。
fn snapshot_name(step: &str) -> Option<&'static str> {
    match step {
        "FOLD_ON" => Some("fold-side-by-side"),
        "FOLD_UNIFIED" => Some("fold-unified"),
        _ => None,
    }
}

fn perform(controller: &WindowController, action: Action) {
    match action {
        Action::Setup => {
            controller.set_language(Some(Language::JavaScript));
            paste(controller, Side::Original, &lines(&[]));
            paste(controller, Side::Modified, &lines(&[FIRST_CHANGE]));
        }
        Action::HideUnchanged(hide) => set_hide_unchanged(controller, hide),
        Action::Refold => {
            set_hide_unchanged(controller, false);
            set_hide_unchanged(controller, true);
        }
        Action::ClickBand(side, index) => {
            let clicked = controller
                .fold_band_point(side, index)
                .map(|point| controller.fold_band_clicked(controller.diff_view(side), point));
            BAND_CLICKED.set(clicked);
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
        Action::EditSecond => {
            paste(
                controller,
                Side::Modified,
                &lines(&[FIRST_CHANGE, SECOND_CHANGE]),
            );
        }
        Action::Key(key) => press(controller, key),
    }
}

/// 1 行目から `LINES` 行目まで、`changed` の行だけを大文字にした文字列。
fn lines(changed: &[u32]) -> String {
    (1..=LINES)
        .map(|line| {
            if changed.contains(&line) {
                format!("LINE {line}")
            } else {
                format!("line {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn set_hide_unchanged(controller: &WindowController, hide: bool) {
    let options = Options {
        hide_unchanged_regions: hide,
        ..controller.session_options()
    };
    controller.run_command(Command::ApplyDefaults(Defaults {
        options,
        language: controller.language(),
        eol: DefaultEol::Auto,
    }));
}

/// 差分パネルが `layout` で、出しているペインの帯の隠した行の数が `folds`、表示行の数が `lines` か。
/// Unified は右のペインだけを見る（左は隠す）。
fn expect_panes(
    controller: &WindowController,
    layout: Layout,
    folds: &[u32],
    lines: u32,
) -> Result<(), String> {
    let unified = layout == Layout::Unified;
    if controller.diff_hidden(Side::Original) != unified {
        return Err(format!("左の差分ペインの表示が違う: Unified {unified}"));
    }
    let shown: &[Side] = if unified { &[Side::Modified] } else { &SIDES };
    for &side in shown {
        let render = controller.diff_render(side);
        let hidden: Vec<u32> = render.model.folds().map(|(_, fold)| fold.hidden).collect();
        let count = render.index.line_count();
        if render.layout != layout || hidden != folds || count != lines {
            return Err(format!(
                "{side:?} の差分ペインが違う: 期待 {layout:?} 帯 {folds:?} {lines} 行、実際 {:?} 帯 \
                 {hidden:?} {count} 行",
                render.layout
            ));
        }
    }
    let has_folds = !folds.is_empty();
    if controller.has_folds() != has_folds {
        return Err(format!("帯の有無の判定が違う: 期待 {has_folds}"));
    }
    Ok(())
}

/// 左の差分ペインの見えている行番号が `numbers` か（帯には行番号を出さない）。
fn expect_numbers(controller: &WindowController, numbers: &[u32]) -> Result<(), String> {
    let rows = controller.diff_gutter(Side::Original).visible_rows();
    let shown: Vec<u32> = rows.iter().map(|row| row.number).collect();
    if shown == numbers {
        Ok(())
    } else {
        Err(format!("行番号が違う: 期待 {numbers:?}、実際 {shown:?}"))
    }
}

/// Unified のガターが、変更のない行に左右の行番号、削除の行に左の行番号、追加の行に右の行番号を出すか。
fn expect_unified_gutter(controller: &WindowController) -> Result<(), String> {
    let rows = controller.diff_gutter(Side::Modified).visible_rows();
    let shown: Vec<_> = rows
        .iter()
        .take(5)
        .map(|row| (row.columns, row.sign))
        .collect();
    let removed = Some(ChangeSign::Removed);
    let inserted = Some(ChangeSign::Inserted);
    let expected = vec![
        (Some((Some(12), Some(12))), None),
        (Some((Some(13), Some(13))), None),
        (Some((Some(14), Some(14))), None),
        (Some((Some(FIRST_CHANGE), None)), removed),
        (Some((None, Some(FIRST_CHANGE))), inserted),
    ];
    if shown == expected {
        Ok(())
    } else {
        Err(format!(
            "Unified の行番号が違う: 期待 {expected:?}、実際 {shown:?}"
        ))
    }
}

fn expect_clicked() -> Result<(), String> {
    match BAND_CLICKED.get() {
        Some(true) => Ok(()),
        other => Err(format!("帯を押せなかった: {other:?}")),
    }
}

/// 表示 > 折りたたみを展開 / すべて展開 を選べるか。
fn expect_menu_enabled(enabled: bool) -> Result<(), String> {
    let states = [sel!(expandFold:), sel!(expandAllFolds:)].map(|action| {
        let (menu, index) = find_menu_item(action)?;
        menu.update();
        Some(menu.itemAtIndex(index)?.isEnabled())
    });
    if states == [Some(enabled); 2] {
        Ok(())
    } else {
        Err(format!(
            "展開の項目の状態が違う: 期待 {enabled}、実際 {states:?}"
        ))
    }
}

/// 表示 > Unified / Side by Side の `tag` の項目と、それを含むメニュー。
fn view_mode_item(tag: isize) -> Option<(Retained<NSMenu>, isize)> {
    let action = sel!(selectViewMode:);
    let (menu, _) = find_menu_item(action)?;
    let index = menu
        .itemArray()
        .iter()
        .position(|item| item.action() == Some(action) && item.tag() == tag)?;
    Some((menu, isize::try_from(index).ok()?))
}

pub(super) fn click_view_mode(tag: isize) -> bool {
    let Some((menu, index)) = view_mode_item(tag) else {
        return false;
    };
    menu.update();
    menu.performActionForItemAtIndex(index);
    true
}

/// 表示の形の項目のうち、`tag` だけに印が付いているか。
pub(super) fn expect_view_mode_checked(tag: isize) -> Result<(), String> {
    let checked = [UNIFIED_TAG, SIDE_BY_SIDE_TAG].map(|item| {
        let (menu, index) = view_mode_item(item)?;
        menu.update();
        Some(menu.itemAtIndex(index)?.state() == NSControlStateValueOn)
    });
    let expected = [UNIFIED_TAG, SIDE_BY_SIDE_TAG].map(|item| Some(item == tag));
    if checked == expected {
        Ok(())
    } else {
        Err(format!(
            "表示の形の印が違う: 期待 {expected:?}、実際 {checked:?}"
        ))
    }
}

fn finish(passed: bool) {
    metric("FOLD_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
