//! `edit` の台本: 入力ペインの字下げの編集（Tab・⇧Tab・Backspace・Enter）と、検索（⌘F）、折り返し
//! （設計書 9 章・10 章）。
//!
//! キーはウィンドウに渡し、利用者の打鍵と同じく `keyDown:` からキーの割り当て（`doCommandBySelector:`）を
//! 通す。⌘F は「検索…」の項目のキーを確かめてから、そのアクションをファーストレスポンダーに送る。
//! 折り返しはツールバーのボタンをクリックと同じく動かす。
//! 文字列を変える手の後は、左の入力の文字列と選択範囲、差分に送った入力の長さを確かめる。

use std::collections::VecDeque;
use std::ops::Range;

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::sel;
use objc2_app_kit::{
    NSApplication, NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSEventType, NSMenu,
    NSMenuItem, NSTextFinderAction, NSTextFinderBarContainer as _, NSWindow,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRange, NSString};
use snipdiff_core::session::Command;
use snipdiff_core::view::Side;

use super::view::{paste, read, when_settled};
use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::ffi;
use crate::window::{WindowController, with_current};

/// 最初に左の入力に入れる文字列。
const LEFT: &str = "head\n    body\ntail";
/// 折り返しを確かめる文字列。1 行目はどのウィンドウの幅でも折り返す長さにする。
const LONG_LINE_REPEAT: usize = 400;

#[derive(Clone, Copy, Debug)]
enum Key {
    Return,
    Tab,
    Backtab,
    Backspace,
    Char(char),
}

impl Key {
    /// 送る文字、キーコード（US 配列）、修飾キー。⇧Tab は AppKit がバックタブの文字（U+0019）で届ける。
    const fn parts(self) -> (char, u16, NSEventModifierFlags) {
        match self {
            Self::Return => ('\r', 36, NSEventModifierFlags::empty()),
            Self::Tab => ('\t', 48, NSEventModifierFlags::empty()),
            Self::Backtab => ('\u{19}', 48, NSEventModifierFlags::Shift),
            Self::Backspace => ('\u{7f}', 51, NSEventModifierFlags::empty()),
            Self::Char(character) => (character, 7, NSEventModifierFlags::empty()),
        }
    }
}

#[derive(Clone, Debug)]
enum Action {
    /// 左に `LEFT` を入れ、キーボードの入力を左に移して、カーソルを `at` に置く。
    Setup {
        at: usize,
    },
    /// `select` があれば左の選択を先に変えてから、キーを押す。
    Key {
        select: Option<Range<usize>>,
        key: Key,
    },
    Undo,
    SetInsertSpaces(bool),
    /// キーボードの入力を `side` の入力ペイン（`diff` なら差分ペイン）に置いて ⌘F を押す。
    Find {
        side: Side,
        diff: bool,
    },
    /// 左を、長い 1 行と短い 1 行にする。
    LongLine,
    /// ツールバーの折り返しのボタンを押す。
    ToggleWrap,
}

/// 手の後の状態を確かめ、違えば理由を返す。
type Check = fn(&WindowController) -> Result<(), String>;

struct Step {
    name: &'static str,
    action: Action,
    /// 左の入力の文字列。`|` をカーソル、`[` と `]` を選択の端として読む（印がなければ選択は見ない）。
    expected: Option<&'static str>,
    /// 文字列のほかに確かめること。
    check: Option<Check>,
}

const fn step(
    name: &'static str,
    action: Action,
    expected: Option<&'static str>,
    check: Option<Check>,
) -> Step {
    Step {
        name,
        action,
        expected,
        check,
    }
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let steps = editing_steps().into_iter().chain(view_steps()).collect();
    run(steps, true);
}

/// 字下げの編集の手。前の手の文字列と選択から続けて打つ。
fn editing_steps() -> [Step; 12] {
    [
        step(
            "EDIT_SETUP",
            Action::Setup { at: 13 },
            Some("head\n    body|\ntail"),
            Some(expect_left_focused),
        ),
        // Enter は字下げを引き継ぐ。
        step(
            "EDIT_ENTER",
            key(Key::Return),
            Some("head\n    body\n    |\ntail"),
            Some(expect_typing_font),
        ),
        // 続けて Enter を押すと、前の Enter で入れた空白だけの行を空にする。
        step(
            "EDIT_ENTER_TRIM",
            key(Key::Return),
            Some("head\n    body\n\n    |\ntail"),
            None,
        ),
        // Tab は字下げにそろった空白だけの行で、次のタブ位置まで進む。キーボードの入力は動かさない。
        step(
            "EDIT_TAB",
            key(Key::Tab),
            Some("head\n    body\n\n        |\ntail"),
            Some(expect_left_focused),
        ),
        // 字下げの中の Backspace は、前のタブ位置まで消す。
        step(
            "EDIT_BACKSPACE",
            key(Key::Backspace),
            Some("head\n    body\n\n    |\ntail"),
            None,
        ),
        step(
            "EDIT_TYPE",
            key(Key::Char('x')),
            Some("head\n    body\n\n    x|\ntail"),
            None,
        ),
        // 複数行の ⇧Tab は各行を 1 段浅くし、字下げのない行と空の行は飛ばす。
        step(
            "EDIT_OUTDENT_LINES",
            Action::Key {
                select: Some(0..20),
                key: Key::Backtab,
            },
            Some("[head\nbody\n\nx]\ntail"),
            Some(expect_left_focused),
        ),
        // 複数行の Tab は空の行を飛ばし、選択は先頭の行の字下げを含めて広がる。
        step(
            "EDIT_INDENT_LINES",
            key(Key::Tab),
            Some("[    head\n    body\n\n    x]\ntail"),
            None,
        ),
        // 字下げは 1 回の取り消しで戻る。
        step(
            "EDIT_UNDO",
            Action::Undo,
            Some("head\nbody\n\nx\ntail"),
            None,
        ),
        step(
            "EDIT_TABS",
            Action::SetInsertSpaces(false),
            Some("head\nbody\n\nx\ntail"),
            None,
        ),
        // 字下げにタブを使う設定では、Tab はタブを入れる。
        step(
            "EDIT_TAB_CHARACTER",
            Action::Key {
                select: Some(13..13),
                key: Key::Tab,
            },
            Some("head\nbody\n\nx\n\t|tail"),
            None,
        ),
        step("EDIT_SPACES", Action::SetInsertSpaces(true), None, None),
    ]
}

/// 検索と折り返しの手。
fn view_steps() -> [Step; 5] {
    [
        step(
            "EDIT_FIND_INPUT",
            Action::Find {
                side: Side::Original,
                diff: false,
            },
            None,
            Some(|controller| expect_find_bar(controller, Side::Original, false)),
        ),
        step(
            "EDIT_FIND_DIFF",
            Action::Find {
                side: Side::Modified,
                diff: true,
            },
            None,
            Some(|controller| expect_find_bar(controller, Side::Modified, true)),
        ),
        step(
            "EDIT_LONG_LINE",
            Action::LongLine,
            None,
            Some(|controller| expect_wrap(controller, false)),
        ),
        step(
            "EDIT_WRAP",
            Action::ToggleWrap,
            None,
            Some(|controller| expect_wrap(controller, true)),
        ),
        step(
            "EDIT_WRAP_OFF",
            Action::ToggleWrap,
            None,
            Some(|controller| expect_wrap(controller, false)),
        ),
    ]
}

const fn key(key: Key) -> Action {
    Action::Key { select: None, key }
}

/// 1 手ずつ実行し、実行ループと差分の計算を待ってから確かめる。
fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    with_current(|controller| perform(controller, &step.action));
    // 取り消しのグループは、AppKit がイベントを処理し終えたときに閉じる（e2e.rs の post_event_boundary）。
    post_event_boundary();
    after(SETTLE, move || {
        when_settled(0, move || {
            let result = read(|controller| {
                if let Some(expected) = step.expected {
                    expect_left(controller, expected)?;
                }
                step.check.map_or(Ok(()), |check| check(controller))
            })
            .unwrap_or_else(|| Err("ウィンドウがない".to_owned()));
            if let Err(reason) = &result {
                crate::diag::log!("{}: {reason}", step.name);
            }
            report_check(step.name, result.is_ok());
            run(steps, passed && result.is_ok());
        });
    });
}

fn perform(controller: &WindowController, action: &Action) {
    let left = &controller.input_pane(Side::Original).pane.view;
    match action {
        Action::Setup { at } => {
            paste(controller, Side::Original, LEFT);
            controller.window().makeFirstResponder(Some(left));
            left.setSelectedRange(NSRange::new(*at, 0));
        }
        Action::Key { select, key } => {
            if let Some(range) = select {
                left.setSelectedRange(NSRange::new(range.start, range.len()));
            }
            send_key(controller.window(), *key);
        }
        Action::Undo => {
            if let Some(undo) = left.undoManager() {
                undo.undo();
            }
        }
        Action::SetInsertSpaces(spaces) => {
            controller.run_command(Command::SetInsertSpaces(*spaces));
        }
        Action::Find { side, diff } => {
            let view = if *diff {
                controller.diff_view(*side)
            } else {
                &controller.input_pane(*side).pane.view
            };
            controller.window().makeFirstResponder(Some(view));
            if let Err(reason) = press_find(controller.window()) {
                crate::diag::log!("⌘F を送れなかった: {reason}");
            }
        }
        Action::LongLine => {
            let text = format!("{}\nshort", "x".repeat(LONG_LINE_REPEAT));
            paste(controller, Side::Original, &text);
        }
        Action::ToggleWrap => {
            let sent = MainThreadMarker::new().is_some_and(|mtm| {
                ffi::controls::send_action(mtm, controller.toolbar().word_wrap_button())
            });
            if !sent {
                crate::diag::log!("折り返しのボタンのアクションが受け手に届かなかった");
            }
        }
    }
}

/// キーを押して離す。ウィンドウに直接渡す（前面にないアプリでもキーウィンドウのファーストレスポンダーに
/// 届く。e2e.rs の `send_key` と同じ理由）。
fn send_key(window: &NSWindow, key: Key) {
    let (character, code, modifiers) = key.parts();
    let text = NSString::from_str(character.encode_utf8(&mut [0; 4]));
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        match key_event(window, kind, &text, code, modifiers) {
            Some(event) => window.sendEvent(&event),
            None => crate::diag::log!("キーのイベントを作れなかった: {key:?}"),
        }
    }
}

/// 編集 > 検索 > 「検索…」の項目が ⌘F に割り当たっていることを確かめ、そのアクションを、キーウィンドウのときに
/// AppKit が選ぶ受け手（ファーストレスポンダー）へ送る。透明なウィンドウのモードではキーウィンドウがなく、
/// メニューのキーの照合からは宛先のないアクションがテキストビューに届かないため。
fn press_find(window: &NSWindow) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
    let menu = NSApplication::sharedApplication(mtm)
        .mainMenu()
        .ok_or("メインメニューがない")?;
    let item = find_item(
        &menu,
        sel!(performTextFinderAction:),
        NSTextFinderAction::ShowFindInterface.0,
    )
    .ok_or("「検索…」の項目がない")?;
    let key = item.keyEquivalent().to_string();
    let modifiers = item.keyEquivalentModifierMask();
    if key != "f" || modifiers != NSEventModifierFlags::Command {
        return Err(format!(
            "「検索…」のキーが ⌘F でない: {key:?} {modifiers:?}"
        ));
    }
    let responder = window
        .firstResponder()
        .ok_or("ファーストレスポンダーがない")?;
    if ffi::controls::send_item_action_to(mtm, &item, &responder) {
        Ok(())
    } else {
        Err("アクションが受け手に届かなかった".to_owned())
    }
}

/// `action` と `tag` を持つ項目を、サブメニューもたどって探す。
pub(super) fn find_item(menu: &NSMenu, action: Sel, tag: isize) -> Option<Retained<NSMenuItem>> {
    menu.itemArray().iter().find_map(|item| {
        if item.action() == Some(action) && item.tag() == tag {
            Some(item)
        } else {
            item.submenu()
                .and_then(|submenu| find_item(&submenu, action, tag))
        }
    })
}

fn key_event(
    window: &NSWindow,
    kind: NSEventType,
    text: &NSString,
    code: u16,
    modifiers: NSEventModifierFlags,
) -> Option<Retained<NSEvent>> {
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        kind,
        NSPoint::ZERO,
        modifiers,
        0.0,
        window.windowNumber(),
        None,
        text,
        text,
        false,
        code,
    )
}

/// 左の入力の文字列と選択範囲が `expected`（印の付いた文字列）のとおりで、差分に今の文字列を送ったか。
fn expect_left(controller: &WindowController, expected: &str) -> Result<(), String> {
    let (text, selection) = parse(expected);
    let pane = &controller.input_pane(Side::Original).pane;
    let actual = ffi::appkit::copy_utf16(&pane.storage.string());
    if actual != text {
        return Err(format!(
            "文字列が違う: 期待 {expected:?}、実際 {:?}",
            String::from_utf16_lossy(&actual)
        ));
    }
    let selected = pane.view.selectedRange();
    if let Some(selection) = selection
        && (selected.location, selected.end()) != (selection.start, selection.end)
    {
        return Err(format!(
            "選択が違う: 期待 {selection:?}、実際 {}..{}",
            selected.location,
            selected.end()
        ));
    }
    let submitted = controller.input_lengths().0;
    if submitted != text.len() {
        return Err(format!(
            "差分に送った長さが違う: {submitted}（文字列は {}）",
            text.len()
        ));
    }
    Ok(())
}

/// `|` をカーソル、`[` と `]` を選択の端として読む。印がなければ選択は `None`。
fn parse(marked: &str) -> (Vec<u16>, Option<Range<usize>>) {
    let mut text = Vec::new();
    let (mut start, mut end) = (None, None);
    for unit in marked.encode_utf16() {
        match unit {
            0x7C => {
                start = Some(text.len());
                end = Some(text.len());
            }
            0x5B => start = Some(text.len()),
            0x5D => end = Some(text.len()),
            _ => text.push(unit),
        }
    }
    let selection = start.zip(end).map(|(start, end)| start..end);
    (text, selection)
}

/// キーボードの入力が左の入力にある（Tab と ⇧Tab がフォーカスを次の部品へ移さない）。
fn expect_left_focused(controller: &WindowController) -> Result<(), String> {
    match controller.focused_input() {
        Some(Side::Original) => Ok(()),
        other => Err(format!("キーボードの入力が左の入力にない: {other:?}")),
    }
}

/// Enter で入れた字下げが、入力の書式（等幅フォント）で入った。
fn expect_typing_font(controller: &WindowController) -> Result<(), String> {
    let pane = &controller.input_pane(Side::Original).pane;
    let caret = pane.view.selectedRange().location;
    let font = caret
        .checked_sub(1)
        .and_then(|index| ffi::appkit::font_at(&pane.storage, index));
    if font == Some(controller.input_font()) {
        Ok(())
    } else {
        Err(format!("入れた字下げのフォントが違う: {font:?}"))
    }
}

/// `side` の入力ペイン（`diff` なら差分ペイン）のスクロールビューに find bar が出ている。
fn expect_find_bar(controller: &WindowController, side: Side, diff: bool) -> Result<(), String> {
    let view = if diff {
        controller.diff_view(side)
    } else {
        &controller.input_pane(side).pane.view
    };
    let scroll = view
        .enclosingScrollView()
        .ok_or_else(|| "スクロールビューがない".to_owned())?;
    if scroll.isFindBarVisible() {
        Ok(())
    } else {
        Err(format!("find bar が出ていない: {side:?}、差分 {diff}"))
    }
}

/// 折り返しが `on` のとおりか。設定・ボタンの状態・レイアウト（長い 1 行目が何段を占めるか）を見る。
fn expect_wrap(controller: &WindowController, on: bool) -> Result<(), String> {
    let option = controller.session_options().word_wrap;
    let button = controller.toolbar().word_wrap_button().state() == NSControlStateValueOn;
    let [_, filled] = controller.toolbar().toggles_filled();
    let input = controller.input_pane(Side::Original);
    let pane = &input.pane;
    let tracks = input.wraps();
    let scroller = pane.scroll.hasHorizontalScroller();
    if option != on || button != on || filled != on || tracks != on || scroller == on {
        return Err(format!(
            "折り返しの状態が違う: 設定 {option}、ボタン {button}、塗りつぶしの画像 {filled}、幅の追従 {tracks}、横のスクローラー {scroller}"
        ));
    }
    let rows = input.gutter.visible_rows();
    let numbers: Vec<u32> = rows.iter().map(|row| row.number).collect();
    let top = |number: u32| {
        rows.iter()
            .find(|row| row.number == number)
            .map(|row| row.top)
    };
    let (Some(first), Some(second)) = (top(1), top(2)) else {
        return Err(format!("1 行目と 2 行目の行番号がない: {numbers:?}"));
    };
    let line_height = controller.line_height();
    let rows_of_first = (second - first) / line_height;
    // 折り返すと 1 行目が何段も占め、2 行目の行番号はその下に 1 つだけ出る。
    let expected_ok = if on {
        rows_of_first >= 2.0
    } else {
        (rows_of_first - 1.0).abs() < 0.01
    };
    if !expected_ok || numbers.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(format!(
            "1 行目の段数が違う: {rows_of_first}（折り返し {on}）、行番号 {numbers:?}"
        ));
    }
    let width = pane.view.frame().size.width;
    let clip = pane.scroll.contentSize().width;
    if on && width > clip + 0.5 {
        return Err(format!(
            "折り返しているのに本文がクリップビューより広い: {width} > {clip}"
        ));
    }
    if !on && width <= clip {
        return Err(format!(
            "折り返していないのに本文が長い行より狭い: {width} <= {clip}"
        ));
    }
    Ok(())
}

fn finish(passed: bool) {
    metric("EDIT_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
