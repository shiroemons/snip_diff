//! `commands` の台本: 貼り付けて置換・クリア・左右の入れ替えと、その取り消し（設計書 2.2 節、6 章の 7、
//! 9 章）と、大きな文字列の貼り付けの確認（6 章の 5）・ドロップの型（6 章の 6）・書式付きのコピーの貼り付け
//! （15 章）。
//!
//! メニューの項目と同じ `WindowController` の関数を呼び、1 手ごとに実行ループを挟んで、左右の文字列・
//! コピーの改行コード・差分に送った入力・変換中の文字の有無を確かめる。貼り付けて置換は名前のない
//! ペーストボードから読むので、利用者のクリップボードは書き換えない。

use std::collections::VecDeque;

use objc2_app_kit::NSTextInputClient as _;
use objc2_foundation::{MainThreadMarker, NSRange, NSString};
use snipdiff_core::text::Eol;
use snipdiff_core::view::Side;

use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::ffi;
use crate::window::{WindowController, with_current};

/// 左に貼る文字列。CRLF の方が多いので、左の改行コードが CRLF になる。
const PASTED: &str = "貼り付け 1\r\n貼り付け 2\r\n貼り付け 3\n";
/// 全文を置き換える前に、左の末尾で変換中にしておく文字。
const MARKED: &str = "にほん";
/// 大きな貼り付けの確認を確かめる文字列。台本では確認の上限を `LARGE_LIMIT` に下げて、これを
/// 大きな文字列として扱う（本物の上限の 10 MB を貼ると、計算と描画で台本が遅くなる）。
const LARGE: &str = "大きな貼り付け 1\n大きな貼り付け 2\n";
const LARGE_LIMIT: usize = 16;
/// ほかのアプリの書式付きのコピー（RTF）。36pt の Times・赤・行間 3 倍で、入力の書式と全部違う。
const RICH_RTF: &str = "{\\rtf1\\ansi{\\fonttbl\\f0 Times-Roman;}{\\colortbl;\\red255\\green0\\blue0;}\
     \\f0\\fs72\\cf1\\sl720\\slmult1 rich text\\par}";
/// 同じコピーの書式なしの文字列。
const RICH_PLAIN: &str = "rich text\n";

#[derive(Clone, Copy, Debug)]
enum Action {
    PasteLeft,
    Undo,
    Redo,
    Swap,
    Clear,
    /// 左の末尾で変換中のまま、両側をクリアする。
    ClearWhileMarked,
    /// 右の入力に ⌘V と同じ道で貼り付ける（改行コードは変えない）。
    KeyPasteRight,
    /// 大きな文字列を、左に貼り付けて置換する。値は確認の答え。
    LargePasteLeft(bool),
    /// 右の全文を選んでから、大きな文字列を ⌘V と同じ道で貼る。値は確認の答え。
    LargeKeyPasteRight(bool),
    /// 右の全文を選んでから、書式付きのコピー（RTF と書式なしの文字列）を ⌘V と同じ道で貼る。
    RichKeyPasteRight,
}

/// 確かめる状態。
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    /// 左・右の入力の文字列。
    texts: [Vec<u16>; 2],
    /// 左・右のコピーの改行コード（入力ペイン, 差分ペイン）。
    eols: [[Eol; 2]; 2],
    /// 最後に差分へ送った入力の長さ（左, 右）。入力が変わるたびに送り直していれば、文字列の長さと同じ。
    submitted: (usize, usize),
    /// どちらかの入力に変換中の文字があるか。
    marked: bool,
}

impl State {
    fn new(texts: [Vec<u16>; 2], eols: [Eol; 2]) -> Self {
        Self {
            submitted: (texts[0].len(), texts[1].len()),
            texts,
            eols: eols.map(|eol| [eol; 2]),
            marked: false,
        }
    }
}

#[derive(Debug)]
struct Step {
    name: &'static str,
    action: Action,
    expected: State,
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let Some(initial) = read(current_state) else {
        return;
    };
    let focused = read(|controller| {
        let view = &controller.input_pane(Side::Original).pane.view;
        controller.window().makeFirstResponder(Some(view));
        controller.focused_input()
    });
    report_check(
        "COMMANDS_FOCUSED_INPUT",
        focused == Some(Some(Side::Original)),
    );

    let [left, right] = initial.texts.clone();
    let [left_eol, right_eol] = initial.eols.map(|[input, _]| input);
    let pasted: Vec<u16> = PASTED.replace("\r\n", "\n").encode_utf16().collect();
    let large: Vec<u16> = LARGE.encode_utf16().collect();
    let after_paste = State::new([pasted.clone(), right.clone()], [Eol::Crlf, right_eol]);
    let steps = [
        (
            "COMMANDS_PASTE_REPLACE",
            Action::PasteLeft,
            after_paste.clone(),
        ),
        ("COMMANDS_PASTE_UNDO", Action::Undo, initial),
        ("COMMANDS_PASTE_REDO", Action::Redo, after_paste.clone()),
        (
            "COMMANDS_SWAP",
            Action::Swap,
            State::new([right, pasted.clone()], [right_eol, Eol::Crlf]),
        ),
        ("COMMANDS_SWAP_UNDO", Action::Undo, after_paste.clone()),
        (
            "COMMANDS_CLEAR",
            Action::Clear,
            State::new([Vec::new(), Vec::new()], [Eol::Crlf, right_eol]),
        ),
        ("COMMANDS_CLEAR_UNDO", Action::Undo, after_paste),
        (
            "COMMANDS_CLEAR_WHILE_MARKED",
            Action::ClearWhileMarked,
            State::new([Vec::new(), Vec::new()], [Eol::Crlf, right_eol]),
        ),
        // 空のペインには引き継ぐ属性がないので、書式を付けて入れているかをここで確かめる。
        (
            "COMMANDS_PASTE_INTO_EMPTY",
            Action::PasteLeft,
            State::new([pasted.clone(), Vec::new()], [Eol::Crlf, right_eol]),
        ),
        // ⌘V で CR を含む文字列を貼ると、デリゲートが LF に直して自分で書き込む。空のペインでも同じく。
        (
            "COMMANDS_KEY_PASTE_INTO_EMPTY",
            Action::KeyPasteRight,
            State::new([pasted.clone(), pasted.clone()], [Eol::Crlf, right_eol]),
        ),
        // 大きな文字列は確かめてから貼る。キャンセルしたら何も変えない。
        (
            "COMMANDS_LARGE_PASTE_CANCEL",
            Action::LargePasteLeft(false),
            State::new([pasted.clone(), pasted.clone()], [Eol::Crlf, right_eol]),
        ),
        (
            "COMMANDS_LARGE_KEY_PASTE_CANCEL",
            Action::LargeKeyPasteRight(false),
            State::new([pasted.clone(), pasted.clone()], [Eol::Crlf, right_eol]),
        ),
        (
            "COMMANDS_LARGE_PASTE_ACCEPT",
            Action::LargePasteLeft(true),
            State::new([large.clone(), pasted], [Eol::Lf, right_eol]),
        ),
        (
            "COMMANDS_LARGE_KEY_PASTE_ACCEPT",
            Action::LargeKeyPasteRight(true),
            State::new([large.clone(), large.clone()], [Eol::Lf, right_eol]),
        ),
        // 書式付きのコピーを貼っても、文字だけが入り、フォント・色・行の高さは入力のまま（設計書 15 章）。
        (
            "COMMANDS_RICH_KEY_PASTE",
            Action::RichKeyPasteRight,
            State::new(
                [large, RICH_PLAIN.encode_utf16().collect()],
                [Eol::Lf, right_eol],
            ),
        ),
    ];
    // 最初の左の改行コードは LF の想定。CRLF だと、貼り付けで改行コードが変わったかを確かめられない。
    report_check(
        "COMMANDS_INITIAL_LF",
        left_eol == Eol::Lf && !left.is_empty(),
    );
    let steps = steps
        .into_iter()
        .map(|(name, action, expected)| Step {
            name,
            action,
            expected,
        })
        .collect();
    run(
        steps,
        focused == Some(Some(Side::Original)) && left_eol == Eol::Lf,
    );
}

/// 1 手ずつ実行し、実行ループを挟んでから確かめる。
fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    with_current(|controller| perform(controller, step.action));
    // 取り消しのグループは、AppKit がイベントを処理し終えたときに閉じる（e2e.rs の post_event_boundary）。
    post_event_boundary();
    after(SETTLE, move || {
        let actual = read(current_state);
        let mut ok = actual.as_ref() == Some(&step.expected);
        if !ok {
            crate::diag::log!("{}: 期待 {:?}、実際 {:?}", step.name, step.expected, actual);
        }
        match step.action {
            Action::PasteLeft => ok &= check_pasted(Side::Original, true),
            Action::KeyPasteRight => ok &= check_pasted(Side::Modified, false),
            Action::RichKeyPasteRight => ok &= check_plain_attributes(Side::Modified),
            Action::LargePasteLeft(_) | Action::LargeKeyPasteRight(_) => {
                let asked = crate::large_paste::script::asked();
                if asked != 1 {
                    crate::diag::log!("{}: 確かめた回数が 1 回でない: {asked}", step.name);
                    ok = false;
                }
            }
            _ => {}
        }
        report_check(step.name, ok);
        run(steps, passed && ok);
    });
}

fn perform(controller: &WindowController, action: Action) {
    let undo = || {
        controller
            .input_pane(Side::Original)
            .pane
            .view
            .undoManager()
    };
    match action {
        Action::PasteLeft => {
            let pasted = ffi::pasteboard::with_private_string(&NSString::from_str(PASTED), |pb| {
                controller.paste_replace(Side::Original, pb);
            });
            if pasted.is_none() {
                crate::diag::log!("名前のないペーストボードに載せられなかった");
            }
        }
        Action::Undo => {
            if let Some(undo) = undo() {
                undo.undo();
            }
        }
        Action::Redo => {
            if let Some(undo) = undo() {
                undo.redo();
            }
        }
        Action::Swap => controller.swap(),
        Action::Clear => controller.clear(None),
        Action::ClearWhileMarked => {
            let view = &controller.input_pane(Side::Original).pane.view;
            controller.window().makeFirstResponder(Some(view));
            view.setSelectedRange(NSRange::new(view.string().length(), 0));
            ffi::ime::set_marked_text(view, MARKED);
            if !view.hasMarkedText() {
                crate::diag::log!("変換中の文字を置けなかった");
            }
            controller.clear(None);
        }
        Action::KeyPasteRight => {
            let view = &controller.input_pane(Side::Modified).pane.view;
            controller.window().makeFirstResponder(Some(view));
            if !ffi::pasteboard::paste_string(view, &NSString::from_str(PASTED)) {
                crate::diag::log!("⌘V と同じ道で貼り付けられなかった");
            }
        }
        Action::LargePasteLeft(answer) => {
            crate::large_paste::script::set(LARGE_LIMIT, answer);
            let pasted = ffi::pasteboard::with_private_string(&NSString::from_str(LARGE), |pb| {
                controller.paste_replace(Side::Original, pb);
            });
            crate::large_paste::script::clear();
            if pasted.is_none() {
                crate::diag::log!("名前のないペーストボードに載せられなかった");
            }
        }
        Action::LargeKeyPasteRight(answer) => {
            let view = &controller.input_pane(Side::Modified).pane.view;
            controller.window().makeFirstResponder(Some(view));
            view.setSelectedRange(NSRange::new(0, view.string().length()));
            crate::large_paste::script::set(LARGE_LIMIT, answer);
            // 貼らなかったときは false が返るので、結果は状態で確かめる。
            ffi::pasteboard::paste_string(view, &NSString::from_str(LARGE));
            crate::large_paste::script::clear();
        }
        Action::RichKeyPasteRight => {
            let view = &controller.input_pane(Side::Modified).pane.view;
            controller.window().makeFirstResponder(Some(view));
            view.setSelectedRange(NSRange::new(0, view.string().length()));
            let rtf = NSString::from_str(RICH_RTF);
            if !ffi::pasteboard::paste_rich_text(view, &rtf, &NSString::from_str(RICH_PLAIN)) {
                crate::diag::log!("書式付きのコピーを ⌘V と同じ道で貼り付けられなかった");
            }
        }
    }
}

/// `side` の入力の文字に付いた属性が、どの文字でも入力の書式（フォント・色・段落の書式）だけか。
fn check_plain_attributes(side: Side) -> bool {
    read(|controller| {
        let storage = &controller.input_pane(side).pane.storage;
        let expected = controller.input_attributes();
        let wrong = (0..storage.length()).find(|&index| {
            !ffi::appkit::attributes_at(storage, index).isEqualToDictionary(&expected)
        });
        if let Some(index) = wrong {
            crate::diag::log!(
                "{index} 文字目の書式が入力の書式と違う: {:?}、期待 {expected:?}",
                ffi::appkit::attributes_at(storage, index)
            );
        }
        storage.length() > 0 && wrong.is_none()
    })
    .unwrap_or(false)
}

/// `side` に貼り付けた文字が入力のフォント（等幅）で入ったか。`caret_at_start` なら、カーソルが先頭に
/// あるかも確かめる（全文の置き換えは Monaco の `setValue` と同じく先頭に置く）。
///
/// 比べるのは最初の ASCII の英数字。漢字やかなは、等幅フォントにない文字としてヒラギノに置き換わる。
fn check_pasted(side: Side, caret_at_start: bool) -> bool {
    read(|controller| {
        let pane = &controller.input_pane(side).pane;
        let font = ffi::appkit::copy_utf16(&pane.storage.string())
            .iter()
            .position(|&unit| u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric()))
            .and_then(|index| ffi::appkit::font_at(&pane.storage, index));
        let caret = pane.view.selectedRange();
        let font_ok = font == Some(controller.input_font());
        let caret_ok = !caret_at_start || (caret.location == 0 && caret.length == 0);
        if !font_ok || !caret_ok {
            crate::diag::log!(
                "貼り付けの書式かカーソルが違う: フォント {font:?}、カーソル {caret:?}"
            );
        }
        font_ok && caret_ok
    })
    .unwrap_or(false)
}

fn current_state(controller: &WindowController) -> State {
    let sides = [Side::Original, Side::Modified];
    State {
        texts: sides.map(|side| {
            ffi::appkit::copy_utf16(&controller.input_pane(side).pane.storage.string())
        }),
        eols: sides.map(|side| controller.copy_eols(side)),
        submitted: controller.input_lengths(),
        marked: sides
            .into_iter()
            .any(|side| controller.input_pane(side).pane.view.hasMarkedText()),
    }
}

/// 最後の手の差分が描かれ、計算中の差分が残っていないことを確かめて終了する。
fn finish(passed: bool) {
    let settled = read(|controller| !controller.diff_in_flight()).unwrap_or(false);
    report_check("COMMANDS_DIFF_SETTLED", settled);
    let drop = read(check_drop).unwrap_or(false);
    report_check("COMMANDS_DROP_ONLY_TEXT", drop);
    metric(
        "COMMANDS_SCENARIO",
        f64::from(u8::from(passed && settled && drop)),
    );
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}

/// 入力ペインがドロップで受け付ける型が文字列だけで、ファイルのドラッグを断ること（設計書 6 章の 6）。
/// ドラッグそのものは台本から作れないので、ビューに登録された型と、断るときの判定を確かめる。
/// 受け付ける型は、`NSTextView` が読める型と同じ名前でないとドロップを型で断り、選んだ文字列のドラッグでの
/// 移動もできなくなるので、それも確かめる。
fn check_drop(controller: &WindowController) -> bool {
    let droppable = ffi::pasteboard::droppable_types();
    let views =
        [Side::Original, Side::Modified].map(|side| controller.input_pane(side).pane.view.clone());
    let registered = views.each_ref().map(|view| view.registeredDraggedTypes());
    let types_ok = registered
        .iter()
        .all(|types| !types.is_empty() && types.iter().all(|kind| droppable.containsObject(&kind)));
    if !types_ok {
        crate::diag::log!("入力ペインのドロップの型が文字列だけでない: {registered:?}");
    }
    let readable_ok = views.iter().all(|view| ffi::pasteboard::droppable_by(view));
    if !readable_ok {
        crate::diag::log!("入力ペインのドロップの型が、テキストビューの読める型と一致しない");
    }
    let files_ok = ffi::pasteboard::detects_file_drags();
    if !files_ok {
        crate::diag::log!("ファイルのドラッグをファイルと判定できなかった");
    }
    types_ok && readable_ok && files_ok
}

/// メインスレッドのウィンドウから値を読む。
fn read<R>(read: impl FnOnce(&WindowController) -> R) -> Option<R> {
    let mut value = None;
    with_current(|controller| value = Some(read(controller)));
    value
}
