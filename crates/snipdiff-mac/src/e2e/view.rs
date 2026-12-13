//! `view` の台本: 行番号のガター（設計書 5 章）・変更箇所の移動（13 章）・表示メニューの文字の大きさと
//! 差分パネルの畳み方（2.1 章・13 章）。
//!
//! 行番号と印の決め方は core の単体テストで確かめる。ここでは、ガターが本文の行と同じ y に並ぶか、
//! すき間を飛ばすか、行数の桁で幅が変わるか、Enter の直後（同じ実行ループ）に行数が変わるかを確かめる。
//! 移動先と読み上げの文の決め方も core の単体テストで確かめる。ここでは、メニューのキーが届くか、
//! カーソルとフォーカスがどこに移るか、表示の外の変更へスクロールするかを確かめる。文字の大きさの段の決め方も
//! core の単体テストで確かめる。ここでは、4 枚のペインの書式と行の高さがそろって変わるかと、畳み方とメニューの
//! 印が合うかを確かめる。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::sel;
use objc2_app_kit::{
    NSApplication, NSControlStateValueOn, NSDownArrowFunctionKey, NSEvent, NSEventModifierFlags,
    NSEventType, NSF7FunctionKey, NSMenu, NSScrollView, NSUpArrowFunctionKey, NSView,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRange, NSString};
use snipdiff_core::view::{ChangeSign, MIN_GUTTER_DIGITS, Side, gutter_digits};

use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::chrome::SIDES;
use crate::ffi;
use crate::ffi::ruler::GutterRuler;
use crate::gutter::GutterRow;
use crate::text_style;
use crate::window::{DIFF_PANEL_HEIGHT, PanelLayout, WindowController, with_current};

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
/// 本文の左端とガターの右端の差として認める、浮動小数点の誤差（pt）。
const TILE_TOLERANCE: f64 = 0.01;
/// 検査の前に差分の計算が終わるのを待つ回数（`SETTLE` ごと）。
const DIFF_WAIT_TRIES: u32 = 30;
/// `LEFT` と `RIGHT` の変更のまとまりの読み上げ（2 行目の書き換えと、5 行目の追加）。
const FIRST_CHANGE: &str = "変更 1/2: 削除 1 行、追加 1 行";
const SECOND_CHANGE: &str = "変更 2/2: 追加 1 行";
/// 移動のスクロールを確かめる入力の行数と、右で書き換える行（1 始まり）。行は表示の高さより下に置く。
const FAR_LINES: u32 = 300;
const FAR_CHANGED_LINE: u32 = 250;

thread_local! {
    /// Enter を打った直後（同じ実行ループの中）に読んだ左の入力のガターの行数。
    static COUNT_AFTER_ENTER: Cell<Option<u32>> = const { Cell::new(None) };
    /// 最後に読み上げを頼んだ文。
    static ANNOUNCED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// 最後に押したキーを、メインメニューが受けたか。
    static KEY_HANDLED: Cell<Option<bool>> = const { Cell::new(None) };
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
    /// メニューのキーを押す。
    Key(MenuKey),
    /// 左の差分ペインのカーソルを先頭に置き、キーボードの入力を受けさせてから、メニューのキーを押す。
    KeyInOriginalDiff(MenuKey),
    /// 左の入力で ⌘Z と同じ取り消しをする（取り消しの管理はウィンドウで共通）。
    Undo,
    /// 左の入力で ⇧⌘Z と同じやり直しをする。
    Redo,
    /// 表示メニューの項目を、クリックしたときと同じく実行する。
    Menu(MenuAction),
    /// 両側を `FAR_LINES` 行にし、右の `FAR_CHANGED_LINE` 行目だけを書き換える。
    SetupFar,
}

/// 手の後の状態を確かめ、違えば理由を返す。
type Check = fn(&WindowController) -> Result<(), String>;

struct Step {
    name: &'static str,
    action: Action,
    check: Check,
}

/// 手の名前・手・確かめ方。
type Entry = (&'static str, Action, Check);

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let steps = [
        gutter_steps(),
        navigation_steps(),
        font_steps(),
        wide_gutter_steps(),
        panel_steps(),
    ]
    .into_iter()
    .flatten()
    .map(|(name, action, check)| Step {
        name,
        action,
        check,
    })
    .collect();
    run(steps, true);
}

/// 行番号のガター。
fn gutter_steps() -> Vec<Entry> {
    vec![
        ("VIEW_GUTTER_LOADED", Action::Keep, expect_tiled),
        // 読み込んだ入力と差分を描いた後に、表示用のバッファーの形式を確かめる。
        ("VIEW_BACKING_FORMAT", Action::Keep, expect_backing_format),
        ("VIEW_GUTTER", Action::Setup, |controller| {
            for side in SIDES {
                expect_input_rows(controller, side)?;
            }
            expect_diff_rows(controller)?;
            expect_digits(controller, [MIN_GUTTER_DIGITS; 2])?;
            expect_tiled(controller)
        }),
    ]
}

/// 変更箇所の移動。
fn navigation_steps() -> Vec<Entry> {
    vec![
        // 入力ペインにフォーカスがあるときは、右の差分ペインで移る。
        ("VIEW_NAV_F7", Action::Key(MenuKey::F7), |controller| {
            expect_at(controller, Side::Modified, 2, FIRST_CHANGE)
        }),
        (
            "VIEW_NAV_ALT_DOWN",
            Action::Key(MenuKey::OptionCommandDown),
            |controller| expect_at(controller, Side::Modified, 5, SECOND_CHANGE),
        ),
        // 末尾の次は先頭に、先頭の前は末尾に回る。
        ("VIEW_NAV_WRAP", Action::Key(MenuKey::F7), |controller| {
            expect_at(controller, Side::Modified, 2, FIRST_CHANGE)
        }),
        (
            "VIEW_NAV_SHIFT_F7",
            Action::Key(MenuKey::ShiftF7),
            |controller| expect_at(controller, Side::Modified, 5, SECOND_CHANGE),
        ),
        (
            "VIEW_NAV_ALT_UP",
            Action::Key(MenuKey::OptionCommandUp),
            |controller| expect_at(controller, Side::Modified, 2, FIRST_CHANGE),
        ),
        // 左の差分ペインにフォーカスがあれば左で移る。追加のまとまりでは、すき間の直後の行に置く。
        (
            "VIEW_NAV_ORIGINAL",
            Action::KeyInOriginalDiff(MenuKey::F7),
            |controller| expect_at(controller, Side::Original, 2, FIRST_CHANGE),
        ),
        (
            "VIEW_NAV_ORIGINAL_GAP",
            Action::Key(MenuKey::F7),
            |controller| expect_at(controller, Side::Original, 5, SECOND_CHANGE),
        ),
    ]
}

/// 文字の大きさ。
fn font_steps() -> Vec<Entry> {
    vec![
        // 文字の大きさを変えると、4 枚のペインの文字・行の高さ・すき間・行番号がそろって変わる。
        (
            "VIEW_FONT_LARGER",
            Action::Key(MenuKey::CommandPlus),
            |controller| {
                expect_key_handled()?;
                expect_font(controller, 16)
            },
        ),
        // 取り消しとやり直しは、消したときの書式で文字を戻す。戻った文字も今の大きさにそろう。
        ("VIEW_FONT_UNDO", Action::Undo, |controller| {
            if read_inputs(controller) == [LEFT, RIGHT].map(str::to_owned) {
                return Err("取り消しで入力が戻らなかった".to_owned());
            }
            expect_font_size(controller, 16)
        }),
        ("VIEW_FONT_REDO", Action::Redo, |controller| {
            let inputs = read_inputs(controller);
            if inputs != [LEFT, RIGHT].map(str::to_owned) {
                return Err(format!("やり直しで入力が戻らなかった: {inputs:?}"));
            }
            expect_font(controller, 16)
        }),
        (
            "VIEW_FONT_SMALLER",
            Action::Key(MenuKey::CommandMinus),
            |controller| {
                expect_key_handled()?;
                expect_font(controller, 14)
            },
        ),
        // ⇧ なしの + のキーでも大きくなる（US 配列の ⌘=。JIS のキーボードでは AppKit が ⌘; に置き換える）。
        (
            "VIEW_FONT_UNSHIFTED_PLUS",
            Action::Key(MenuKey::UnshiftedPlus),
            |controller| {
                expect_key_handled()?;
                expect_font(controller, 16)
            },
        ),
        (
            "VIEW_FONT_DEFAULT",
            Action::Key(MenuKey::CommandZero),
            |controller| {
                expect_key_handled()?;
                expect_font(controller, 14)
            },
        ),
    ]
}

/// 行数の変化でガターの幅が変わるか。
fn wide_gutter_steps() -> Vec<Entry> {
    vec![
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
        // 横にスクロールできる長い行があるまま Compact を切り替え、文字の大きさを変えても、本文が横に
        // 流れずにガターに接したままでいる（ガターの幅に端数があると、AppKit が原点を寄せ直し続けた）。
        (
            "VIEW_GUTTER_COMPACT_ON",
            Action::Key(MenuKey::CommandDigit(3)),
            expect_tiled,
        ),
        (
            "VIEW_GUTTER_COMPACT_OFF",
            Action::Key(MenuKey::CommandDigit(3)),
            expect_tiled,
        ),
        (
            "VIEW_GUTTER_FONT_LARGER",
            Action::Key(MenuKey::CommandPlus),
            expect_tiled,
        ),
        (
            "VIEW_GUTTER_FONT_DEFAULT",
            Action::Key(MenuKey::CommandZero),
            expect_tiled,
        ),
    ]
}

/// 表示の外の変更への移動と、差分パネルの最小化と最大化。
fn panel_steps() -> Vec<Entry> {
    vec![
        ("VIEW_NAV_FAR_SETUP", Action::SetupFar, |controller| {
            if controller.has_changes() {
                Ok(())
            } else {
                Err("変更のまとまりがない".to_owned())
            }
        }),
        // 表示の外にある変更へ移ると、その行が見える所までスクロールし、左も付いてくる。
        ("VIEW_NAV_REVEAL", Action::Key(MenuKey::F7), expect_revealed),
        // 最小化すると差分パネルを畳み、キーボードの入力を入力ペインへ移す。
        (
            "VIEW_PANEL_MINIMIZE",
            Action::Menu(MenuAction::Minimize),
            |controller| {
                expect_panel(controller, PanelLayout::DiffMinimized)?;
                match controller.focused_diff_pane() {
                    None => Ok(()),
                    Some(side) => Err(format!("畳んだ {side:?} の差分ペインが入力を受けている")),
                }
            },
        ),
        // 最小化したまま変更へ移ると、差分パネルを元の高さに戻してから移る。
        (
            "VIEW_PANEL_NAV_RESTORES",
            Action::Key(MenuKey::F7),
            |controller| {
                expect_panel(controller, PanelLayout::Split)?;
                expect_at(
                    controller,
                    Side::Modified,
                    FAR_CHANGED_LINE,
                    "変更 1/1: 削除 1 行、追加 1 行",
                )
            },
        ),
        // 最大化すると入力側を畳み、キーボードの入力を差分ペインへ移す。もう一度選ぶと元の高さに戻す。
        (
            "VIEW_PANEL_MAXIMIZE",
            Action::Menu(MenuAction::Maximize),
            |controller| {
                expect_panel(controller, PanelLayout::DiffMaximized)?;
                match controller.focused_input() {
                    None => Ok(()),
                    Some(side) => Err(format!("畳んだ {side:?} の入力ペインが入力を受けている")),
                }
            },
        ),
        (
            "VIEW_PANEL_RESTORE",
            Action::Menu(MenuAction::Maximize),
            |controller| expect_panel(controller, PanelLayout::Split),
        ),
    ]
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
pub(super) fn when_settled(tries: u32, then: impl FnOnce() + Send + 'static) {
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
        Action::Key(key) => press(controller, key),
        Action::Undo | Action::Redo => {
            let view = &controller.input_pane(Side::Original).pane.view;
            if let Some(undo) = view.undoManager() {
                if matches!(action, Action::Undo) {
                    undo.undo();
                } else {
                    undo.redo();
                }
            }
        }
        Action::Menu(item) => {
            if !click_menu_item(item.action()) {
                crate::diag::log!("表示メニューの {item:?} を実行できなかった");
            }
        }
        Action::KeyInOriginalDiff(key) => {
            controller.focus_diff(Side::Original);
            press(controller, key);
        }
        Action::SetupFar => {
            let left = (1..=FAR_LINES)
                .map(|line| format!("line {line}\n"))
                .collect::<Vec<_>>()
                .concat();
            let right = left.replace(
                &format!("\nline {FAR_CHANGED_LINE}\n"),
                &format!("\nLINE {FAR_CHANGED_LINE}\n"),
            );
            paste(controller, Side::Original, &left);
            paste(controller, Side::Modified, &right);
        }
    }
}

/// 台本が押すメニューのキー。
#[derive(Clone, Copy, Debug)]
pub(super) enum MenuKey {
    F7,
    ShiftF7,
    OptionCommandDown,
    OptionCommandUp,
    /// US 配列の ⌘+（⇧⌘=）。
    CommandPlus,
    /// ⇧ なしの + のキー。押すキーは、メニューに出さない項目に AppKit が割り当てたもの。
    UnshiftedPlus,
    CommandMinus,
    CommandZero,
    /// ⌥⌘1〜⌥⌘3（ウィンドウメニューの移動）。値は数字。
    OptionCommandDigit(u8),
    /// ⌘1〜⌘3（表示メニューの Unified・Side by Side・Compact）。値は数字。
    CommandDigit(u8),
    /// 修飾キーのない 1〜3。メニューが受けないことを確かめる。値は数字。
    Digit(u8),
    /// ⌘K（クリア）。
    CommandK,
    /// ⇧⌘K（左右を入れ替え）。
    ShiftCommandK,
}

impl MenuKey {
    /// キーの文字（ファンクションキーと矢印キーは AppKit の私用領域）・US 配列のキーコード・修飾キー。
    /// 実際の打鍵と同じく、ファンクションキーと矢印キーには Function の印を、矢印キーにはテンキーの印も
    /// 付ける。メニューの照合がこれらの印を無視することも、ここで確かめる。
    fn parts(self) -> (u32, u16, NSEventModifierFlags) {
        const F7: u16 = 0x62;
        const DOWN: u16 = 0x7D;
        const UP: u16 = 0x7E;
        const EQUAL: u16 = 0x18;
        const MINUS: u16 = 0x1B;
        const ZERO: u16 = 0x1D;
        const K: u16 = 0x28;
        let command = NSEventModifierFlags::Command;
        let function = NSEventModifierFlags::Function;
        let arrow = NSEventModifierFlags::Option
            | NSEventModifierFlags::Command
            | NSEventModifierFlags::NumericPad
            | function;
        match self {
            Self::F7 => (NSF7FunctionKey, F7, function),
            Self::ShiftF7 => (NSF7FunctionKey, F7, function | NSEventModifierFlags::Shift),
            Self::OptionCommandDown => (NSDownArrowFunctionKey, DOWN, arrow),
            Self::OptionCommandUp => (NSUpArrowFunctionKey, UP, arrow),
            Self::CommandPlus => (u32::from('+'), EQUAL, command | NSEventModifierFlags::Shift),
            Self::UnshiftedPlus => {
                let (character, code) = unshifted_plus_key();
                (character, code, command)
            }
            Self::CommandMinus => (u32::from('-'), MINUS, command),
            Self::CommandZero => (u32::from('0'), ZERO, command),
            Self::OptionCommandDigit(digit) => (
                u32::from(b'0' + digit),
                digit_code(digit),
                NSEventModifierFlags::Option | command,
            ),
            Self::CommandDigit(digit) => (u32::from(b'0' + digit), digit_code(digit), command),
            Self::Digit(digit) => (
                u32::from(b'0' + digit),
                digit_code(digit),
                NSEventModifierFlags::empty(),
            ),
            Self::CommandK => (u32::from('k'), K, command),
            // 大文字のキーの項目は ⇧ を含めて照合する。実際の打鍵と同じく、文字も大文字で渡す。
            Self::ShiftCommandK => (u32::from('K'), K, command | NSEventModifierFlags::Shift),
        }
    }
}

/// US 配列の 1〜3 のキーコード（`kVK_ANSI_1`〜`kVK_ANSI_3`）。
fn digit_code(digit: u8) -> u16 {
    const DIGIT_CODES: [u16; 3] = [0x12, 0x13, 0x14];
    DIGIT_CODES
        .get(usize::from(digit.saturating_sub(1)))
        .copied()
        .unwrap_or(0x12)
}

/// ⇧ なしの + のキーの文字とキーコード。AppKit はキーボードの配列に合わせて項目のキーを置き換える
/// （「=」は JIS のキーボードで「;」になる）ので、置き換えた後のキーを読む。
fn unshifted_plus_key() -> (u32, u16) {
    let action = sel!(largerFontSize:);
    let key = find_menu_item(action)
        .and_then(|(menu, _)| {
            menu.itemArray()
                .iter()
                .find(|item| item.action() == Some(action) && item.isHidden())
        })
        .map(|item| item.keyEquivalent().to_string());
    let character = key.and_then(|key| key.chars().next()).unwrap_or('=');
    // US と JIS で同じ位置のキーコード（kVK_ANSI_Semicolon・kVK_ANSI_Equal）。
    let code = if character == ';' { 0x29 } else { 0x18 };
    (u32::from(character), code)
}

/// キーを、利用者が押したときと同じくメインメニューのキーの照合に渡す。メニューが受けたかを残す。
///
/// ウィンドウに直接渡すとメニューの照合を通らないので、メインメニューに渡す。照合の後の項目の検証と
/// アクションの送り先（レスポンダーチェーン）は、実際の打鍵と同じ経路を通る。
pub(super) fn press(controller: &WindowController, key: MenuKey) {
    ANNOUNCED.set(None);
    let (character, code, modifiers) = key.parts();
    let text =
        NSString::from_str(&char::from_u32(character).map_or_else(String::new, String::from));
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown,
        NSPoint::ZERO,
        modifiers,
        0.0,
        controller.window().windowNumber(),
        None,
        &text,
        &text,
        false,
        code,
    );
    let handled = event.is_some_and(|event| {
        MainThreadMarker::new()
            .and_then(|mtm| NSApplication::sharedApplication(mtm).mainMenu())
            .is_some_and(|menu| menu.performKeyEquivalent(&event))
    });
    KEY_HANDLED.set(Some(handled));
}

/// 台本が実行する表示メニューの項目。
#[derive(Clone, Copy, Debug)]
enum MenuAction {
    Minimize,
    Maximize,
}

impl MenuAction {
    fn action(self) -> Sel {
        match self {
            Self::Minimize => sel!(toggleDiffMinimized:),
            Self::Maximize => sel!(toggleDiffMaximized:),
        }
    }
}

/// `action` を送るメニューの項目と、それを含むメニュー。
pub(super) fn find_menu_item(action: Sel) -> Option<(Retained<NSMenu>, isize)> {
    let mtm = MainThreadMarker::new()?;
    let main = NSApplication::sharedApplication(mtm).mainMenu()?;
    main.itemArray()
        .iter()
        .filter_map(|top| top.submenu())
        .find_map(|menu| {
            let index = menu
                .itemArray()
                .iter()
                .position(|item| item.action() == Some(action))?;
            Some((menu, isize::try_from(index).ok()?))
        })
}

/// メニューの項目を、クリックしたときと同じく実行する。先に項目の検証を走らせ、選べなければ実行しない。
pub(super) fn click_menu_item(action: Sel) -> bool {
    let Some((menu, index)) = find_menu_item(action) else {
        return false;
    };
    menu.update();
    if !menu.itemAtIndex(index).is_some_and(|item| item.isEnabled()) {
        return false;
    }
    menu.performActionForItemAtIndex(index);
    true
}

/// メニューの項目に印が付いているか。メニューを開いたときと同じく、先に項目の検証を走らせる。
fn menu_checked(action: Sel) -> Option<bool> {
    let (menu, index) = find_menu_item(action)?;
    menu.update();
    Some(menu.itemAtIndex(index)?.state() == NSControlStateValueOn)
}

/// 差分パネルの畳み方が `expected` で、表示メニューの印もそのとおりか。両方を出しているときは、差分
/// パネルが畳む前の高さに戻っているか。
fn expect_panel(controller: &WindowController, expected: PanelLayout) -> Result<(), String> {
    let layout = controller.panel_layout();
    let checks =
        [MenuAction::Minimize, MenuAction::Maximize].map(|item| menu_checked(item.action()));
    let expected_checks = [
        Some(expected == PanelLayout::DiffMinimized),
        Some(expected == PanelLayout::DiffMaximized),
    ];
    if layout != expected || checks != expected_checks {
        return Err(format!(
            "差分パネルの畳み方が違う: 期待 {expected:?}、実際 {layout:?}、メニューの印 {checks:?}"
        ));
    }
    let height = controller.diff_panel_frame_height();
    if expected == PanelLayout::Split && (height - DIFF_PANEL_HEIGHT).abs() > 1.0 {
        return Err(format!("差分パネルの高さが戻っていない: {height}"));
    }
    Ok(())
}

/// 直前に押したキーを、メインメニューが受けたか。
pub(super) fn expect_key_handled() -> Result<(), String> {
    if KEY_HANDLED.get() == Some(true) {
        Ok(())
    } else {
        Err("メインメニューがキーを受けなかった".to_owned())
    }
}

/// メインメニューがキーを受けなかったか（修飾キーのない打鍵が、メニューの操作にならないこと）。
pub(super) fn expect_key_unhandled() -> Result<(), String> {
    if KEY_HANDLED.get() == Some(false) {
        Ok(())
    } else {
        Err("メインメニューが修飾キーのないキーを受けた".to_owned())
    }
}

/// 左右の入力の文字列。
pub(super) fn read_inputs(controller: &WindowController) -> [String; 2] {
    SIDES.map(|side| controller.input_pane(side).pane.view.string().to_string())
}

/// 文字の大きさが `size` で、4 枚のペインの文字・行の高さ・行番号の書式がその大きさにそろっているか。
fn expect_font_size(controller: &WindowController, size: u8) -> Result<(), String> {
    let font = controller.input_font();
    let points = f64::from(size);
    let height = text_style::line_height(points);
    if (font.pointSize() - points).abs() > 0.01 || (controller.line_height() - height).abs() > 0.01
    {
        return Err(format!(
            "文字の大きさが違う: 期待 {size}pt、実際 {}pt・行の高さ {}",
            font.pointSize(),
            controller.line_height()
        ));
    }
    let digit = font.maximumAdvancement().width;
    for side in SIDES {
        let storages = [
            ("入力", &*controller.input_pane(side).pane.storage),
            ("差分", controller.diff_storage(side)),
        ];
        for (name, storage) in storages {
            let length = storage.length();
            let samples = [0, length / 2, length.saturating_sub(1)];
            if length > 0
                && let Some(at) = samples
                    .into_iter()
                    .find(|&at| ffi::appkit::font_at(storage, at).as_ref() != Some(&font))
            {
                return Err(format!(
                    "{side:?} の{name}の {at} 文字目が今の大きさでない: {:?}",
                    ffi::appkit::font_at(storage, at).map(|font| font.pointSize())
                ));
            }
        }
        let rulers = [
            ("入力", &*controller.input_pane(side).gutter),
            ("差分", controller.diff_gutter(side)),
        ];
        for (name, ruler) in rulers {
            let (ruler_digit, ruler_height) = ruler.style_metrics();
            if (ruler_digit - digit).abs() > 0.01 || (ruler_height - height).abs() > 0.01 {
                return Err(format!(
                    "{side:?} の{name}の行番号の書式が古い: 桁 {ruler_digit}・行 {ruler_height}"
                ));
            }
        }
        expect_input_rows(controller, side)?;
    }
    expect_tiled(controller)
}

/// `expect_font_size` に加えて、`LEFT` と `RIGHT` の差分の行番号・印・すき間がその大きさで並んでいるか。
fn expect_font(controller: &WindowController, size: u8) -> Result<(), String> {
    expect_font_size(controller, size)?;
    expect_diff_rows(controller)
}

/// VoiceOver に頼んだ読み上げの文を残す（`crate::e2e::announced` から呼ばれる）。
pub(super) fn announced(text: &str) {
    ANNOUNCED.set(Some(text.to_owned()));
}

/// 移動の後、`side` の差分ペインがキーボードの入力を受け、カーソルが `line` 行目の先頭にあり、`text` を
/// 読み上げたか。
pub(super) fn expect_at(
    controller: &WindowController,
    side: Side,
    line: u32,
    text: &str,
) -> Result<(), String> {
    if KEY_HANDLED.get() != Some(true) {
        return Err("メインメニューがキーを受けなかった".to_owned());
    }
    let focused = controller.focused_diff_pane();
    let caret = controller.diff_caret_line(side);
    let announced = ANNOUNCED.with_borrow(Clone::clone);
    if focused == Some(side) && caret == Some(line) && announced.as_deref() == Some(text) {
        return Ok(());
    }
    Err(format!(
        "移動の先が違う: 期待 {side:?} の {line} 行目「{text}」、実際 {focused:?} の {caret:?} 行目 \
         {announced:?}"
    ))
}

/// 表示の外の変更へ移った後、その行が左右の差分ペインの表示に入っているか。
fn expect_revealed(controller: &WindowController) -> Result<(), String> {
    expect_at(
        controller,
        Side::Modified,
        FAR_CHANGED_LINE,
        "変更 1/1: 削除 1 行、追加 1 行",
    )?;
    // 書き換えだけなのですき間はなく、段は行番号 − 1。
    let row = f64::from(FAR_CHANGED_LINE - 1);
    let rows = controller.diff_visible_rows().unwrap_or(0.0);
    let tops = SIDES.map(|side| controller.diff_top_row(side));
    if let [Some(left), Some(right)] = tops
        && (left - right).abs() < 0.01
        && left <= row
        && row + 1.0 <= left + rows
    {
        return Ok(());
    }
    Err(format!(
        "変更の行が表示に入っていない: 段 {row}、上端 {tops:?}、表示の段数 {rows}"
    ))
}

pub(super) fn paste(controller: &WindowController, side: Side, text: &str) {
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
    // 全行が表示に入るなら 1 行目から最終行まで、入らなければ表示の高さの分の行が続けて並ぶ。
    let capacity =
        (input.pane.scroll.contentView().bounds().size.height / controller.line_height()).floor();
    let shown = f64::from(u32::try_from(numbers.len()).unwrap_or(u32::MAX));
    let expected = if f64::from(count) <= capacity {
        numbers == (1..=count).collect::<Vec<_>>()
    } else {
        numbers.windows(2).all(|pair| pair[1] == pair[0] + 1)
            && numbers.last().is_some_and(|&last| last <= count)
            && shown >= capacity
    };
    if !expected || rows.iter().any(|row| row.sign.is_some()) {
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

/// 4 枚のテキストのビューの表示範囲を描く内部のレイヤーが、AppKit の自動の形式のまま残っていないか。
/// 描く前に 1 画素 4 バイトの形式にしている（`ffi::text_view` の `limit_backing_format`）。自動の形式のまま
/// だと、HDR の画面では表示用のバッファーが倍になる（設計書 16 章）。
fn expect_backing_format(controller: &WindowController) -> Result<(), String> {
    for side in SIDES {
        let views: [(&str, &NSView); 2] = [
            ("入力", &controller.input_pane(side).pane.view),
            ("差分", controller.diff_text_view(side)),
        ];
        for (kind, view) in views {
            let left = ffi::text_view::automatic_backing_layers(view).len();
            if left > 0 {
                return Err(format!(
                    "{side:?} の{kind}ペインに、自動の形式のレイヤーが {left} 枚残っている"
                ));
            }
        }
    }
    Ok(())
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
            // ガターの幅は整数の pt にしているので、ぴったり接する。端数のずれは、本文が横に流れる元に
            // なる（gutter.rs の `thickness`）。
            if (left - ruler_right).abs() > TILE_TOLERANCE {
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
pub(super) fn read<R>(read: impl FnOnce(&WindowController) -> R) -> Option<R> {
    let mut value = None;
    with_current(|controller| value = Some(read(controller)));
    value
}
