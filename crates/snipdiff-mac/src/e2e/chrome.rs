//! `chrome` の台本: 入力ペインの上のバー・ステータスバー・ツールバー（設計書 9 章）。
//!
//! 部品は、利用者がクリックしたときと同じくアクションをレスポンダーチェーンに送って動かす。部品の
//! アクションとタグの組から、アプリのデリゲートの処理までをまとめて確かめるため。貼り付けのボタンは
//! 利用者のクリップボードを読むので押さず、受け手に届くかとタグだけを確かめる。
//!
//! 統計は、同じ入力と設定で core が数えた値と比べる（数え方の正しさは core の単体テストで確かめる）。

use std::collections::VecDeque;
use std::sync::Arc;

use objc2::sel;
use objc2_app_kit::NSTextInputClient as _;
use objc2_foundation::{MainThreadMarker, NSRange, NSString};
use snipdiff_core::compute::{DiffStats, ViewSpec, compute_diff};
use snipdiff_core::diff::{DiffOptions, InfiniteTimeout};
use snipdiff_core::highlight::Language;
use snipdiff_core::text::Eol;
use snipdiff_core::view::Side;

use super::{SETTLE, after, metric, post_event_boundary, report_check, terminate};
use crate::chrome::{EOL_HELP, EOLS, LANGUAGES, SIDES, tag_of};
use crate::ffi;
use crate::window::{WindowController, with_current};

/// 左に貼る文字列。CRLF なので、左の改行コードが CRLF になる。
const LEFT: &str = "a\r\nb\r\nc\r\nd\r\n";
/// 右に貼る文字列。3 行目の行末の空白は、空白無視で統計が変わるように入れてある。
const RIGHT: &str = "a\nB\nc  \nd\ne\n";
/// 最後に左の末尾で変換中にする文字。
const MARKED: &str = "にほん";

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 両側を名前のないペーストボードから置き換える。
    Setup,
    /// 左の改行コードのポップアップで LF を選ぶ。
    SelectLeftLf,
    Undo,
    /// ツールバーの空白無視を押す。
    ToggleIgnoreWhitespace,
    /// ツールバーの両側のクリアを押す。
    ClearBoth,
    /// 右の上のバーのクリアを押す。
    ClearRight,
    /// ステータスバーの言語で JavaScript を選ぶ。
    SelectJavaScript,
    /// メニューと同じ道で Plain Text に戻す。
    MenuPlainText,
    /// 左の末尾で変換中にする。
    Compose,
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
    let steps: [(&'static str, Action, Check); 12] = [
        ("CHROME_SETUP", Action::Setup, |controller| {
            expect_texts(controller, [LEFT, RIGHT])?;
            expect_eols(controller, [Eol::Crlf, Eol::Lf])?;
            expect_status(controller, None)?;
            expect_initial_window(controller)?;
            expect_no_stats_before_load()?;
            expect_stats(controller)
        }),
        ("CHROME_EOL_SELECT", Action::SelectLeftLf, |controller| {
            expect_eols(controller, [Eol::Lf, Eol::Lf])
        }),
        ("CHROME_EOL_UNDO", Action::Undo, |controller| {
            expect_eols(controller, [Eol::Crlf, Eol::Lf])
        }),
        (
            "CHROME_IGNORE_WHITESPACE_ON",
            Action::ToggleIgnoreWhitespace,
            |controller| expect_ignore_whitespace(controller, true),
        ),
        (
            "CHROME_IGNORE_WHITESPACE_OFF",
            Action::ToggleIgnoreWhitespace,
            |controller| expect_ignore_whitespace(controller, false),
        ),
        ("CHROME_CLEAR_SIDE", Action::ClearRight, |controller| {
            expect_texts(controller, [LEFT, ""])?;
            expect_stats(controller)
        }),
        ("CHROME_CLEAR_SIDE_UNDO", Action::Undo, |controller| {
            expect_texts(controller, [LEFT, RIGHT])?;
            expect_stats(controller)
        }),
        // 差分が 0 件でも、統計は隠さずに 0 を出す（隠すのは最初の差分の前だけ）。
        ("CHROME_STATS_ZERO", Action::ClearBoth, |controller| {
            expect_texts(controller, ["", ""])?;
            expect_stats_texts(controller, ["+0", "-0", "0 hunks"])
        }),
        ("CHROME_STATS_ZERO_UNDO", Action::Undo, |controller| {
            expect_texts(controller, [LEFT, RIGHT])?;
            expect_stats(controller)
        }),
        (
            "CHROME_LANGUAGE_POPUP",
            Action::SelectJavaScript,
            |controller| expect_language(controller, Some(Language::JavaScript)),
        ),
        (
            "CHROME_LANGUAGE_MENU",
            Action::MenuPlainText,
            |controller| expect_language(controller, None),
        ),
        ("CHROME_STATUS_COMPOSING", Action::Compose, |controller| {
            expect_status(controller, Some("変換中…"))
        }),
    ];
    let wired = read(check_wiring).unwrap_or(false);
    let steps = steps
        .into_iter()
        .map(|(name, action, check)| Step {
            name,
            action,
            check,
        })
        .collect();
    run(steps, wired);
}

/// 押さない部品（貼り付けのボタン）とツールバーの組み立てを確かめる。
fn check_wiring(controller: &WindowController) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let paste_wired = SIDES.into_iter().all(|side| {
        let button = controller.input_pane(side).bar.paste_button();
        button.action() == Some(sel!(pasteReplaceSide:))
            && button.tag() == tag_of(&SIDES, &side)
            && ffi::controls::has_responder(mtm, button)
    });
    report_check("CHROME_PASTE_BUTTONS", paste_wired);
    // 伸縮するスペースと、テーマ・空白無視・折り返し・入替・クリアの 5 つ。
    let toolbar_items = controller
        .window()
        .toolbar()
        .map(|toolbar| toolbar.items().len());
    let toolbar_ok = toolbar_items == Some(6);
    if !toolbar_ok {
        crate::diag::log!("ツールバーの項目の数が違う: {toolbar_items:?}");
    }
    report_check("CHROME_TOOLBAR", toolbar_ok);
    paste_wired && toolbar_ok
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
        let result = read(step.check).unwrap_or_else(|| Err("ウィンドウがない".to_owned()));
        if let Err(reason) = &result {
            crate::diag::log!("{}: {reason}", step.name);
        }
        report_check(step.name, result.is_ok());
        run(steps, passed && result.is_ok());
    });
}

fn perform(controller: &WindowController, action: Action) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let click = |control: &objc2_app_kit::NSControl| {
        if !ffi::controls::send_action(mtm, control) {
            crate::diag::log!("部品のアクションが受け手に届かなかった");
        }
    };
    match action {
        Action::Setup => {
            for (side, text) in SIDES.into_iter().zip([LEFT, RIGHT]) {
                let pasted =
                    ffi::pasteboard::with_private_string(&NSString::from_str(text), |pasteboard| {
                        controller.paste_replace(side, pasteboard);
                    });
                if pasted.is_none() {
                    crate::diag::log!("名前のないペーストボードに載せられなかった");
                }
            }
        }
        Action::SelectLeftLf => {
            let popup = controller.input_pane(Side::Original).bar.eol_popup();
            popup.selectItemWithTag(tag_of(&EOLS, &Eol::Lf));
            click(popup);
        }
        Action::Undo => {
            if let Some(undo) = controller
                .input_pane(Side::Original)
                .pane
                .view
                .undoManager()
            {
                undo.undo();
            }
        }
        Action::ToggleIgnoreWhitespace => click(controller.toolbar().ignore_whitespace_button()),
        Action::ClearBoth => {
            let item = controller.window().toolbar().and_then(|toolbar| {
                toolbar
                    .items()
                    .into_iter()
                    .find(|item| item.itemIdentifier().to_string() == "clear")
            });
            let sent = item
                .zip(MainThreadMarker::new())
                .is_some_and(|(item, mtm)| ffi::controls::send_item_action(mtm, &item));
            if !sent {
                crate::diag::log!("ツールバーのクリアを押せなかった");
            }
        }
        Action::ClearRight => click(controller.input_pane(Side::Modified).bar.clear_button()),
        Action::SelectJavaScript => {
            let popup = controller.status_bar().language_popup();
            popup.selectItemWithTag(tag_of(&LANGUAGES, &Some(Language::JavaScript)));
            click(popup);
        }
        Action::MenuPlainText => controller.set_language(None),
        Action::Compose => {
            let view = &controller.input_pane(Side::Original).pane.view;
            controller.window().makeFirstResponder(Some(view));
            view.setSelectedRange(NSRange::new(view.string().length(), 0));
            ffi::ime::set_marked_text(view, MARKED);
            if !view.hasMarkedText() {
                crate::diag::log!("変換中の文字を置けなかった");
            }
        }
    }
}

fn expect_texts(controller: &WindowController, expected: [&str; 2]) -> Result<(), String> {
    let actual = SIDES.map(|side| input_text(controller, side));
    let expected = expected.map(|text| text.replace("\r\n", "\n"));
    if actual == expected {
        Ok(())
    } else {
        Err(format!("入力が違う: 期待 {expected:?}、実際 {actual:?}"))
    }
}

/// 改行コードが、session（コピーの改行）と上のバーのポップアップの両方で `expected` か。
fn expect_eols(controller: &WindowController, expected: [Eol; 2]) -> Result<(), String> {
    let copy = SIDES.map(|side| controller.copy_eols(side));
    let shown = SIDES.map(|side| controller.input_pane(side).bar.eol_popup().selectedTag());
    let expected_shown = expected.map(|eol| tag_of(&EOLS, &eol));
    if copy == expected.map(|eol| [eol; 2]) && shown == expected_shown {
        Ok(())
    } else {
        Err(format!(
            "改行コードが違う: 期待 {expected:?}、コピー {copy:?}、ポップアップのタグ {shown:?}"
        ))
    }
}

fn expect_ignore_whitespace(controller: &WindowController, on: bool) -> Result<(), String> {
    let [filled, _] = controller.toolbar().toggles_filled();
    let button_on = controller.toolbar().ignore_whitespace_button().state()
        == objc2_app_kit::NSControlStateValueOn;
    if controller.ignore_whitespace() != on || button_on != on || filled != on {
        return Err(format!(
            "空白無視が違う: 期待 {on}、session {}、ボタン {button_on}、塗りつぶしの画像 {filled}",
            controller.ignore_whitespace()
        ));
    }
    // 入力の空白の違いで統計が変わらないと、切り替えが計算に届いたかを確かめられない。
    let options = controller.diff_options();
    let toggled = DiffOptions {
        ignore_trim_whitespace: !options.ignore_trim_whitespace,
        ..options
    };
    if core_stats(controller, &options)? == core_stats(controller, &toggled)? {
        return Err("空白無視で統計が変わらない入力になっている".to_owned());
    }
    expect_stats(controller)
}

/// 今の入力を `options` で計算したときの統計。
fn core_stats(controller: &WindowController, options: &DiffOptions) -> Result<DiffStats, String> {
    let [left, right] = SIDES.map(|side| {
        Arc::<[u16]>::from(ffi::appkit::copy_utf16(
            &controller.input_pane(side).pane.storage.string(),
        ))
    });
    compute_diff(left, right, options, &ViewSpec::default(), &InfiniteTimeout)
        .map(|diff| diff.stats)
        .map_err(|_| "core の計算が取り消された".to_owned())
}

/// ステータスバーの統計が、今の入力と設定で core が数えた値と同じか。
/// 起動した直後のウィンドウのタイトルと、ツールバーの切り替えのボタン（空白無視・折り返し）が
/// どちらも押されていないこと。
fn expect_initial_window(controller: &WindowController) -> Result<(), String> {
    let title = controller.window().title().to_string();
    let toolbar = controller.toolbar();
    let pressed = [
        toolbar.ignore_whitespace_button(),
        toolbar.word_wrap_button(),
    ]
    .map(|button| button.state() == objc2_app_kit::NSControlStateValueOn);
    if title != "SnipDiff" || pressed != [false, false] {
        return Err(format!(
            "起動した直後のウィンドウが違う: タイトル {title:?}、空白無視と折り返しのボタン {pressed:?}"
        ));
    }
    // 改行コードの扱いの説明（設計書 6 章で決めた文言）がツールチップにあるか。
    for side in SIDES {
        let tip = controller
            .input_pane(side)
            .bar
            .eol_popup()
            .toolTip()
            .map_or_else(String::new, |tip| tip.to_string());
        if !tip.ends_with(EOL_HELP) {
            return Err(format!(
                "{side:?} の改行コードのツールチップが違う: {tip:?}"
            ));
        }
    }
    Ok(())
}

fn expect_stats(controller: &WindowController) -> Result<(), String> {
    let stats = core_stats(controller, &controller.diff_options())?;
    expect_stats_texts(
        controller,
        [
            format!("+{}", stats.added),
            format!("-{}", stats.removed),
            format!("{} hunks", stats.hunks),
        ],
    )
}

fn expect_stats_texts(
    controller: &WindowController,
    expected: [impl Into<String>; 3],
) -> Result<(), String> {
    let expected = expected.map(|text| Some(text.into()));
    let actual = controller.status_bar().texts().stats;
    if actual == expected {
        Ok(())
    } else {
        Err(format!("統計が違う: 期待 {expected:?}、実際 {actual:?}"))
    }
}

/// 最初の差分の前（読み込みの前）は、統計を出していなかったか。
fn expect_no_stats_before_load() -> Result<(), String> {
    match super::stats_before_load() {
        Some([None, None, None]) => Ok(()),
        shown => Err(format!("最初の差分の前に統計を出していた: {shown:?}")),
    }
}

fn expect_status(controller: &WindowController, expected: Option<&str>) -> Result<(), String> {
    let actual = controller.status_bar().texts().status;
    if actual.as_deref() == expected {
        Ok(())
    } else {
        Err(format!(
            "状態の表示が違う: 期待 {expected:?}、実際 {actual:?}"
        ))
    }
}

/// 言語が、session とステータスバーのポップアップの両方で `expected` か。
fn expect_language(
    controller: &WindowController,
    expected: Option<Language>,
) -> Result<(), String> {
    let title = expected.map_or("Plain Text", Language::display_name);
    let shown = controller.status_bar().texts().language;
    if controller.language() == expected && shown.as_deref() == Some(title) {
        Ok(())
    } else {
        Err(format!(
            "言語が違う: 期待 {expected:?}、session {:?}、ポップアップ {shown:?}",
            controller.language()
        ))
    }
}

fn input_text(controller: &WindowController, side: Side) -> String {
    controller
        .input_pane(side)
        .pane
        .storage
        .string()
        .to_string()
}

/// 最後の手まで済んだら終了する。
fn finish(passed: bool) {
    metric("CHROME_SCENARIO", f64::from(u8::from(passed)));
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
