//! `status` の台本: ステータスバーの表示の設定（文字の大きさ・空白文字の表示・インデント）と設定ボタン、
//! 差分ペインの空白の印（設計書 9 章）。
//!
//! ポップアップはクリックと同じくアクションをレスポンダーチェーンに送って動かし、session の値・
//! ポップアップの選択・差分ペインが描く空白の印を見る。印の数は、差分ペインにビューの見えている範囲を
//! 描かせて数える。現行のフッターと同じく、ここで変えた値は設定に入れない。

use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt::Write as _;

use objc2_app_kit::{NSPopUpButton, NSTextView, NSView};
use objc2_foundation::{MainThreadMarker, NSRange, NSSize};
use snipdiff_core::session::Options;
use snipdiff_core::settings::TAB_SIZES;
use snipdiff_core::view::{RenderWhitespace, Side};

use super::view::{MenuKey, expect_key_handled, paste, press, read};
use super::{SETTLE, access, after, metric, report_check, terminate};
use crate::chrome::{
    FONT_SIZES, INDENTS, NARROW_TEXT, RENDER_WHITESPACES, SIDES, STATUS_OPTIONS, StatusOption,
    tag_of, tag_of_value,
};
use crate::ffi;
use crate::window::{WindowController, with_current};

/// 1 行目は単語の間の 1 個のスペース・連続する 2 個・行末の 1 個、2 行目は行頭のタブ。右は 1 文字だけ違う。
const LEFT: &str = "a b  c \n\tx\n";
const RIGHT: &str = "a b  d \n\tx\n";
/// 片側のペインの空白の数（スペース 4 とタブ 1）。
const ALL_MARKS: usize = 5;

thread_local! {
    /// 差分ペインが描いた空白の印の数（左、右）。
    static DRAWN: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    /// 台本を始めたときの設定の既定値。ステータスバーで変えても変わらないことを見る。
    static INITIAL: Cell<Option<Options>> = const { Cell::new(None) };
}

/// 差分ペインが空白の印を描いた。
pub(super) fn whitespace_drawn(side: Side, count: usize) {
    let mut drawn = DRAWN.get();
    drawn[usize::from(side == Side::Modified)] += count;
    DRAWN.set(drawn);
}

#[derive(Clone, Copy, Debug)]
enum Action {
    /// 両側を名前のないペーストボードから置き換える。
    Setup,
    /// ステータスバーのポップアップで、タグ `tag` の項目を選ぶ。
    Choose(StatusOption, isize),
    /// メインメニューのキーの照合にキーを渡す。
    Press(MenuKey),
    /// 左の差分ペインで全体を選ぶ。描いた印の数は、選んだ後の描画の分だけを数える。
    SelectAllInLeftDiff,
    /// 設定ボタンを押す。
    Settings,
    /// ウィンドウの中身を最小の大きさにする。
    Shrink,
    /// 何もしない（置いた右の部品を確かめる）。
    Keep,
    /// 左右を、互いに違う 1000 行で置き換える。
    PasteManyLines,
}

type Check = fn(&WindowController) -> Result<(), String>;

struct Step {
    name: &'static str,
    action: Action,
    check: Check,
}

/// 読み込みの差分が描かれた後に呼ばれる。
pub(super) fn start() {
    INITIAL.set(settings_options());
    let steps = option_steps()
        .into_iter()
        .chain(whitespace_steps())
        .chain(window_steps())
        .collect();
    run(steps, true);
}

/// 文字の大きさとインデント。
fn option_steps() -> [Step; 6] {
    [
        step("STATUS_SETUP", Action::Setup, |controller| {
            expect_shown(controller)?;
            expect_wiring(controller)?;
            expect_layout(controller)?;
            expect_marks(controller, RenderWhitespace::All, [ALL_MARKS; 2])
        }),
        step(
            "STATUS_FONT_SIZE",
            Action::Choose(StatusOption::FontSize, font_tag(20)),
            |controller| expect_option(controller, |options| options.font_size == 20),
        ),
        // メニューで変えた大きさも、ステータスバーに写る。
        step(
            "STATUS_FONT_SIZE_MENU",
            Action::Press(MenuKey::CommandPlus),
            |controller| {
                expect_key_handled()?;
                expect_option(controller, |options| options.font_size == 22)
            },
        ),
        step(
            "STATUS_INDENT_TAB",
            Action::Choose(StatusOption::Indent, tag_of_value(&INDENTS, false)),
            |controller| expect_option(controller, |options| !options.insert_spaces),
        ),
        step(
            "STATUS_TAB_SIZE",
            Action::Choose(StatusOption::TabSize, tag_of(&TAB_SIZES, &8)),
            |controller| {
                expect_option(controller, |options| options.tab_size == 8)?;
                expect_drawn_tab_size(controller, 8)
            },
        ),
        step(
            "STATUS_INDENT_SPACE",
            Action::Choose(StatusOption::Indent, tag_of_value(&INDENTS, true)),
            |controller| expect_option(controller, |options| options.insert_spaces),
        ),
    ]
}

/// 空白文字の表示の 5 種と、差分ペインが描く印。
fn whitespace_steps() -> [Step; 6] {
    [
        whitespace_step(
            "STATUS_WHITESPACE_NONE",
            RenderWhitespace::None,
            |controller| expect_marks(controller, RenderWhitespace::None, [0; 2]),
        ),
        // 単語の間の 1 個のスペースだけを描かない。
        whitespace_step(
            "STATUS_WHITESPACE_BOUNDARY",
            RenderWhitespace::Boundary,
            |controller| expect_marks(controller, RenderWhitespace::Boundary, [ALL_MARKS - 1; 2]),
        ),
        whitespace_step(
            "STATUS_WHITESPACE_TRAILING",
            RenderWhitespace::Trailing,
            |controller| expect_marks(controller, RenderWhitespace::Trailing, [1; 2]),
        ),
        // 選んでいなければ描かない。
        whitespace_step(
            "STATUS_WHITESPACE_SELECTION",
            RenderWhitespace::Selection,
            |controller| expect_marks(controller, RenderWhitespace::Selection, [0; 2]),
        ),
        // 選ぶと、テキストビューが選択の範囲を描き直し、その描画で印が出る。
        step(
            "STATUS_WHITESPACE_SELECTED",
            Action::SelectAllInLeftDiff,
            |controller| {
                let redrawn = DRAWN.get();
                if redrawn[0] == 0 {
                    return Err("選んだ後の描き直しで、左の差分ペインに印を描かなかった".to_owned());
                }
                expect_marks(controller, RenderWhitespace::Selection, [ALL_MARKS, 0])
            },
        ),
        whitespace_step(
            "STATUS_WHITESPACE_ALL",
            RenderWhitespace::All,
            |controller| expect_marks(controller, RenderWhitespace::All, [ALL_MARKS; 2]),
        ),
    ]
}

/// 設定ボタン・設定に入れないこと・最小の幅での並び。
fn window_steps() -> [Step; 4] {
    [
        // 右の部品は最初のフレームの後に置くので、キーボードで移る順に入れ忘れやすい。ほかの部品も一緒に見る。
        step("STATUS_ACCESS", Action::Keep, expect_accessible),
        step("STATUS_NOT_SAVED", Action::Settings, |_| {
            if settings_options() != INITIAL.get() {
                return Err("ステータスバーの変更が設定に入った".to_owned());
            }
            let shown = preferences_window_visible();
            if shown == Some(true) {
                Ok(())
            } else {
                Err(format!(
                    "設定ボタンで設定ウィンドウが開かなかった: {shown:?}"
                ))
            }
        }),
        // 最小の幅では「幅が狭い」の表示が出る。右の部品と重ならないよう、末尾を省いて縮める。
        step("STATUS_NARROW_FITS", Action::Shrink, expect_narrow),
        // 統計の桁が増えると入りきらない（最小の幅で、統計が 1 桁のときの余りは 4pt ほど）。
        step(
            "STATUS_NARROW_TRUNCATES",
            Action::PasteManyLines,
            |controller| {
                let stats = controller.status_bar().texts().stats;
                if stats[0].as_deref() != Some("+1000") {
                    return Err(format!("統計が違う: {stats:?}"));
                }
                expect_narrow(controller)
            },
        ),
    ]
}

const fn step(name: &'static str, action: Action, check: Check) -> Step {
    Step {
        name,
        action,
        check,
    }
}

fn whitespace_step(name: &'static str, mode: RenderWhitespace, check: Check) -> Step {
    step(
        name,
        Action::Choose(
            StatusOption::RenderWhitespace,
            tag_of_value(&RENDER_WHITESPACES, mode),
        ),
        check,
    )
}

fn font_tag(size: u8) -> isize {
    tag_of(&FONT_SIZES, &size)
}

fn run(mut steps: VecDeque<Step>, passed: bool) {
    let Some(step) = steps.pop_front() else {
        after(SETTLE, move || finish(passed));
        return;
    };
    DRAWN.set([0; 2]);
    with_current(|controller| perform(controller, step.action));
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
    match action {
        Action::Setup => {
            paste(controller, Side::Original, LEFT);
            paste(controller, Side::Modified, RIGHT);
        }
        Action::Choose(option, tag) => {
            let popup = popup_of(controller, option);
            popup.selectItemWithTag(tag);
            if !ffi::controls::send_action(mtm, popup) {
                crate::diag::log!("{option:?} のアクションが受け手に届かなかった");
            }
        }
        Action::Press(key) => press(controller, key),
        Action::SelectAllInLeftDiff => {
            let view = controller.diff_text_view(Side::Original);
            view.setSelectedRange(NSRange::new(0, view.string().length()));
        }
        Action::Settings => {
            if !ffi::controls::send_action(mtm, controller.status_bar().settings_button()) {
                crate::diag::log!("設定ボタンのアクションが受け手に届かなかった");
            }
        }
        Action::Keep => {}
        Action::Shrink => controller
            .window()
            .setContentSize(NSSize::new(800.0, 600.0)),
        Action::PasteManyLines => {
            for (side, name) in [(Side::Original, "left"), (Side::Modified, "right")] {
                let text = (0..1000).fold(String::new(), |mut text, line| {
                    let _infallible = writeln!(text, "{name} {line}");
                    text
                });
                paste(controller, side, &text);
            }
        }
    }
}

/// 幅が狭いときの表示が出ていて、ステータスバーの部品が重なっていないか。
fn expect_narrow(controller: &WindowController) -> Result<(), String> {
    let status = controller.status_bar().texts().status;
    if status.as_deref() != Some(NARROW_TEXT) {
        return Err(format!("幅が狭いときの表示が出ていない: {status:?}"));
    }
    expect_layout(controller)
}

fn popup_of(controller: &WindowController, option: StatusOption) -> &NSPopUpButton {
    controller.status_bar().option_popups()
        [usize::try_from(tag_of(&STATUS_OPTIONS, &option)).unwrap_or_default()]
}

/// session の値が `matches` を満たし、ポップアップの選択がすべて session の値に合っているか。
fn expect_option(
    controller: &WindowController,
    matches: impl Fn(&Options) -> bool,
) -> Result<(), String> {
    let options = controller.session_options();
    if !matches(&options) {
        return Err(format!("session の値が違う: {options:?}"));
    }
    expect_shown(controller)
}

/// 4 つのポップアップの選択が、session の値と同じか。
fn expect_shown(controller: &WindowController) -> Result<(), String> {
    let options = controller.session_options();
    let expected = STATUS_OPTIONS.map(|option| match option {
        StatusOption::FontSize => font_tag(options.font_size),
        StatusOption::RenderWhitespace => {
            tag_of_value(&RENDER_WHITESPACES, options.render_whitespace)
        }
        StatusOption::Indent => tag_of_value(&INDENTS, options.insert_spaces),
        StatusOption::TabSize => tag_of(&TAB_SIZES, &options.tab_size),
    });
    let shown = controller
        .status_bar()
        .option_popups()
        .map(NSPopUpButton::selectedTag);
    if shown == expected && !expected.contains(&-1) {
        Ok(())
    } else {
        Err(format!(
            "ポップアップの選択が違う: 期待 {expected:?}、実際 {shown:?}"
        ))
    }
}

/// ポップアップと設定ボタンのアクションが、アプリのデリゲートに届くか。
fn expect_wiring(controller: &WindowController) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("メインスレッドでない")?;
    let bar = controller.status_bar();
    let popups_wired = bar.option_popups().iter().all(|popup| {
        popup.action() == Some(objc2::sel!(changeSessionOption:))
            && ffi::controls::has_responder(mtm, popup)
    });
    let button = bar.settings_button();
    let button_wired = button.action() == Some(objc2::sel!(showPreferences:))
        && ffi::controls::has_responder(mtm, button);
    if popups_wired && button_wired {
        Ok(())
    } else {
        Err(format!(
            "アクションが届かない: ポップアップ {popups_wired}、設定ボタン {button_wired}"
        ))
    }
}

/// ステータスバーの部品が重ならず、左端からはみ出していないか。
fn expect_layout(controller: &WindowController) -> Result<(), String> {
    let bar = controller.status_bar();
    // 右の部品は最初のフレームの後に置くので、置き忘れると右側が空のままになる。
    let unplaced = bar.unplaced_controls();
    if unplaced > 0 {
        return Err(format!("置かれていない右の部品が {unplaced} 個ある"));
    }
    if let Some((left, right)) = bar.overlapping() {
        return Err(format!("部品が重なっている: {left:?} と {right:?}"));
    }
    if bar.clipped() {
        return Err("バーの左端からはみ出した部品がある".to_owned());
    }
    Ok(())
}

/// 差分ペインが `mode` で描き、見えている範囲に描く印の数が左右で `expected` か。
fn expect_marks(
    controller: &WindowController,
    mode: RenderWhitespace,
    expected: [usize; 2],
) -> Result<(), String> {
    expect_option(controller, |options| options.render_whitespace == mode)?;
    let modes = SIDES.map(|side| controller.diff_draw_options(side).render_whitespace);
    if modes != [mode; 2] {
        return Err(format!(
            "差分ペインの空白の表示が違う: 期待 {mode:?}、実際 {modes:?}"
        ));
    }
    DRAWN.set([0; 2]);
    for side in SIDES {
        draw_visible(controller.diff_text_view(side));
    }
    let drawn = DRAWN.get();
    if drawn == expected {
        Ok(())
    } else {
        Err(format!(
            "描いた印の数が違う: 期待 {expected:?}、実際 {drawn:?}"
        ))
    }
}

/// 差分ペインのタブ位置の間隔が `size` 桁か。
fn expect_drawn_tab_size(controller: &WindowController, size: u32) -> Result<(), String> {
    let sizes = SIDES.map(|side| controller.diff_draw_options(side).tab_size);
    if sizes == [size; 2] {
        Ok(())
    } else {
        Err(format!(
            "差分ペインのタブ幅が違う: 期待 {size}、実際 {sizes:?}"
        ))
    }
}

/// ビューの見えている範囲を、画像に描かせる（画面の描画を待たずに、その場で描かせるため）。
fn draw_visible(view: &NSTextView) {
    let rect = view.visibleRect();
    if let Some(image) = view.bitmapImageRepForCachingDisplayInRect(rect) {
        view.cacheDisplayInRect_toBitmapImageRep(rect, &image);
    }
}

/// アプリが持っている設定の既定値。
fn settings_options() -> Option<Options> {
    ffi::app_delegate::with_state(MainThreadMarker::new()?, |state| state.settings().options)
}

/// 設定ウィンドウが表示されているか。まだ作っていなければ `None`。
fn preferences_window_visible() -> Option<bool> {
    ffi::app_delegate::with_state(MainThreadMarker::new()?, |state| {
        state
            .preferences()
            .map(|preferences| preferences.window().isVisible())
    })
    .flatten()
}

fn finish(passed: bool) {
    metric("STATUS_SCENARIO", f64::from(u8::from(passed)));
    if let Some(mtm) = MainThreadMarker::new() {
        terminate(mtm);
    }
}

/// メインのウィンドウの部品（後から置くステータスバーの右の部品を含む）が、どれも読み上げの名前を持ち、
/// 左の入力ペインから一周するキーボードの移動の順に入っているか。
fn expect_accessible(controller: &WindowController) -> Result<(), String> {
    let window = controller.window();
    let content = window
        .contentView()
        .ok_or("メインのウィンドウに中身がない")?;
    let start: &NSView = &controller.input_pane(Side::Original).pane.view;
    access::expect_accessible(&content, start, "メインのウィンドウ")
}
