//! `restyle` の台本: 外観や文字の大きさを変えても、ハイライトの解析を送り直さない（設計書 7 章）。
//!
//! 色は外観で色を返す動的な `NSColor` で持ち、解析の結果（スタイルの ID）は外観にも文字の大きさにも
//! よらない。外観を変えれば AppKit が描き直し、文字の大きさを変えればレイアウトし直すだけで済むので、
//! 全行の解析（2 万行で数秒）をやり直さない。session の依頼の判定は core の単体テストで確かめるが、
//! 外観は session の設定でなく、文字の大きさはスクロールの位置も動かすので、アプリでの送信の数を見る。
//! 最後に言語を変えて送り直すことを確かめ、送信の数え方が働いていることも見る。

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Duration;

use objc2::sel;
use objc2_app_kit::NSApplication;
use objc2_foundation::MainThreadMarker;
use snipdiff_core::highlight::Language;
use snipdiff_core::view::Side;

use super::menus::perform_nested_item;
use super::view::{MenuKey, expect_key_handled, paste, press, read};
use super::{SETTLE, after, metric, report_check, terminate};
use crate::window::{WindowController, with_current};

const LEFT: &str = "const base = 1;\nfunction add(x) {\n  return x + base;\n}\n";
const RIGHT: &str = "const base = 2;\nfunction add(x) {\n  // 足す\n  return x + base;\n}\n";
/// 解析し終えるのを待つ間隔と回数（小さい入力なので、普通は 1 回目で済む）。
const POLL: Duration = Duration::from_millis(100);
const POLL_TRIES: u32 = 50;

thread_local! {
    /// ハイライトのワーカーに送った回数。
    static SUBMITS: Cell<u32> = const { Cell::new(0) };
    /// 解析し終えた時点の送信の回数。
    static BASELINE: Cell<u32> = const { Cell::new(0) };
}

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 左右に貼り、言語を JavaScript にする。
    Setup,
    /// 表示 > テーマ の項目を実行する。値は `THEMES` の添字。
    Theme(isize),
    /// メインメニューのキーの照合にキーを渡す。
    Press(MenuKey),
    /// 言語を Plain Text にする。
    PlainText,
}

#[derive(Clone, Copy, Debug)]
enum Expect {
    /// 解析し終えている。送信の数をここから数える。
    Highlighted,
    /// テーマが変わり、送り直していない。
    Theme(isize),
    /// 文字の大きさが変わり、送り直していない。
    FontSize(u8),
    /// 送り直した。
    Resubmitted,
}

struct Step {
    name: &'static str,
    action: Action,
    expect: Expect,
}

const fn step(name: &'static str, action: Action, expect: Expect) -> Step {
    Step {
        name,
        action,
        expect,
    }
}

/// ハイライトのワーカーに入力を送った直後に呼ばれる。
pub(super) fn highlight_submitted() {
    SUBMITS.set(SUBMITS.get() + 1);
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    let steps = [
        step("RESTYLE_SETUP", Action::Setup, Expect::Highlighted),
        step("RESTYLE_THEME_DARK", Action::Theme(2), Expect::Theme(2)),
        step("RESTYLE_THEME_LIGHT", Action::Theme(1), Expect::Theme(1)),
        step(
            "RESTYLE_FONT_LARGER",
            Action::Press(MenuKey::CommandPlus),
            Expect::FontSize(16),
        ),
        step(
            "RESTYLE_FONT_SMALLER",
            Action::Press(MenuKey::CommandMinus),
            Expect::FontSize(14),
        ),
        step(
            "RESTYLE_FONT_SMALLER_AGAIN",
            Action::Press(MenuKey::CommandMinus),
            Expect::FontSize(12),
        ),
        step(
            "RESTYLE_FONT_DEFAULT",
            Action::Press(MenuKey::CommandZero),
            Expect::FontSize(14),
        ),
        step("RESTYLE_THEME_SYSTEM", Action::Theme(0), Expect::Theme(0)),
        step(
            "RESTYLE_LANGUAGE_RESUBMITS",
            Action::PlainText,
            Expect::Resubmitted,
        ),
    ];
    run(steps.into(), true);
}

fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    with_current(|controller| perform(controller, step.action));
    after(SETTLE, move || {
        when_highlighted(0, move || {
            let expect = step.expect;
            let result = read(move |controller| check(controller, expect))
                .unwrap_or_else(|| Err("ウィンドウがない".to_owned()));
            if let Err(reason) = &result {
                crate::diag::log!("{}: {reason}", step.name);
            }
            report_check(step.name, result.is_ok());
            run(steps, passed && result.is_ok());
        });
    });
}

/// 解析し終えるまで待ってから `then` を呼ぶ。待ちきれなければ、そのまま呼んで確かめで落とす。
fn when_highlighted(tries: u32, then: impl FnOnce() + Send + 'static) {
    let complete = read(WindowController::highlight_complete).unwrap_or(true);
    if !complete && tries < POLL_TRIES {
        after(POLL, move || when_highlighted(tries + 1, then));
    } else {
        then();
    }
}

fn perform(controller: &WindowController, action: Action) {
    match action {
        Action::Setup => {
            paste(controller, Side::Original, LEFT);
            paste(controller, Side::Modified, RIGHT);
            controller.set_language(Some(Language::JavaScript));
        }
        Action::Theme(tag) => {
            if !perform_nested_item(sel!(selectTheme:), tag) {
                crate::diag::log!("表示 > テーマ の項目を実行できなかった: {tag}");
            }
        }
        Action::Press(key) => press(controller, key),
        Action::PlainText => controller.set_language(None),
    }
}

fn check(controller: &WindowController, expect: Expect) -> Result<(), String> {
    match expect {
        Expect::Highlighted => {
            if !controller.highlight_complete() {
                return Err("解析し終えなかった".to_owned());
            }
            BASELINE.set(SUBMITS.get());
            Ok(())
        }
        Expect::Theme(tag) => {
            expect_theme(tag)?;
            expect_not_resubmitted(controller)
        }
        Expect::FontSize(size) => {
            expect_key_handled()?;
            let points = controller.input_font().pointSize();
            let option = controller.session_options().font_size;
            if (points - f64::from(size)).abs() > 0.01 || option != size {
                return Err(format!(
                    "文字の大きさが違う: 期待 {size}pt、実際 {points}pt・設定 {option}"
                ));
            }
            expect_not_resubmitted(controller)
        }
        Expect::Resubmitted => {
            let (baseline, submits) = (BASELINE.get(), SUBMITS.get());
            if submits > baseline {
                Ok(())
            } else {
                Err(format!("言語を変えても送らなかった: 送信 {submits} 回"))
            }
        }
    }
}

/// アプリの外観が `tag` のテーマのものか。システムに従うときは、外観を指定していない。
fn expect_theme(tag: isize) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
    let appearance = NSApplication::sharedApplication(mtm)
        .appearance()
        .map(|appearance| appearance.name().to_string());
    let expected = match tag {
        1 => Some("NSAppearanceNameAqua"),
        2 => Some("NSAppearanceNameDarkAqua"),
        _ => None,
    };
    if appearance.as_deref() == expected {
        Ok(())
    } else {
        Err(format!(
            "外観が違う: 期待 {expected:?}、実際 {appearance:?}"
        ))
    }
}

/// 解析し終えた後に送り直していないか。結果を捨てていないか（言語を変えたときは捨てる）も見る。
fn expect_not_resubmitted(controller: &WindowController) -> Result<(), String> {
    let (baseline, submits) = (BASELINE.get(), SUBMITS.get());
    if submits != baseline {
        return Err(format!(
            "ハイライトを送り直した: 解析し終えた時点で {baseline} 回、今 {submits} 回"
        ));
    }
    if !controller.highlight_complete() {
        return Err("解析の結果を捨てた".to_owned());
    }
    Ok(())
}

fn finish(passed: bool) {
    metric("RESTYLE_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}
