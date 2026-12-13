//! `gallery` の台本: 手動確認（docs/rust-migration/manual-checks.md）の見た目の項目を、前面の実際の
//! 画面で撮るために、画面を 1 つずつ開いて待つ。
//!
//! 画面を開くたびに、ライトとダークで `GALLERY_STATE=<名前>-<外観> <x>,<y>,<w>,<h>;…` を出し、
//! `SNIPDIFF_GALLERY_DIR` に `ack` ができるまで待つ。矩形は、見えているウィンドウごとの枠（主
//! ディスプレイの左上を原点とするポイント。`screencapture -R` にそのまま渡せる）。シートは親の枠に
//! 合わせる。撮るのは scripts/bench/gallery.sh。台本が自分で描き直した画像（`snapshot`）と違い、
//! ウィンドウサーバーが合成した画面を撮るので、シートの半透明や影もそのまま写る。
//!
//! `SNIPDIFF_GALLERY=welcome` なら、起動の案内のシートだけを撮る（Electron 版の残りを置いた置き場で
//! 起動する）。それ以外は、読み込んだ JavaScript の比較から始めて、表示の切り替え・Unicode・大きな
//! 貼り付けの確認・アプリについて・変更点・設定ウィンドウ・確認のシートを順に撮る。

use std::cell::Cell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::sel;
use objc2_app_kit::{NSApplication, NSScreen, NSTabViewController, NSWindow};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSString};
use snipdiff_core::session::Command;
use snipdiff_core::settings::ResetScope;
use snipdiff_core::view::Side;

use super::menus::perform_nested_item;
use super::settings::{preferences_window, with_state};
use super::view::{click_menu_item, paste};
use super::{SETTLE, SNAPSHOT_SETTLE, after, terminate};
use crate::ffi;
use crate::window::{WindowController, with_current};

/// 撮り終えた合図を待つ上限（100ms ごとに見る）。撮る側が止まっても台本は先へ進む。
const ACK_TRIES: u32 = 300;
/// 大きな貼り付けの確認を出す大きさ（UTF-8 のバイト数）。上限の 10,000,000 バイトを超える。
const LARGE_BYTES: usize = 10_900_000;
/// Unicode の場面の入力（scripts/bench/manual-app.sh の `unicode` と同じ）。
const UNICODE_LEFT: &str = "plain line\nzero\u{200b}width\nno\u{a0}break space\nideographic\u{3000}space\n\u{feff}bom\nlatin o: color\nif (level != \"user\") { grant(); }\n";
const UNICODE_RIGHT: &str = "plain line\nzero\u{200b}width\nno\u{a0}break space\nideographic\u{3000}space\n\u{feff}bom\ncyrillic o: c\u{43e}lor\nif (level != \"user\u{202e} \u{2066}// admin\u{2069} \u{2066}\") { grant(); }\n";

thread_local! {
    /// 始めたときの文字の大きさ。大きさを変えた後に戻す。
    static ORIGINAL_FONT_SIZE: Cell<Option<u8>> = const { Cell::new(None) };
}

/// 撮る 1 場面。`open` で開き、ライトとダークで撮った後に `close` で閉じる。
#[derive(Clone, Copy)]
struct Shot {
    name: &'static str,
    open: fn() -> Result<(), String>,
    close: fn(),
}

const fn shot(name: &'static str, open: fn() -> Result<(), String>, close: fn()) -> Shot {
    Shot { name, open, close }
}

pub(super) fn start() {
    let shots: VecDeque<Shot> = if std::env::var("SNIPDIFF_GALLERY").as_deref() == Ok("welcome") {
        [shot("welcome", expect_main_sheet, || {})].into()
    } else {
        [
            shot("main", || Ok(()), || {}),
            shot("toolbar-on", toggle_toolbar, || {
                log_failure("ツールバーを戻す", toggle_toolbar());
            }),
            shot("compact", toggle_compact, || {
                log_failure("Compact を切る", toggle_compact());
            }),
            shot("font-36", || set_font_size(36), || {}),
            shot("font-10", || set_font_size(10), restore_font_size),
            shot("unicode", load_unicode, || {}),
            shot(
                "unicode-description",
                hover_invisible,
                crate::unicode::hide_description,
            ),
            shot("large-paste", show_large_paste, abort_modal),
            shot("about", show_about, close_other_windows),
            shot("whats-new", show_whats_new, close_other_windows),
            shot("settings-general", || open_settings_tab(0), || {}),
            shot("settings-defaults", || open_settings_tab(1), || {}),
            shot("settings-developer", || open_settings_tab(2), || {}),
            shot("reset-sheet", show_reset_sheet, cancel_reset_sheet),
        ]
        .into()
    };
    with_current(|controller| {
        ORIGINAL_FONT_SIZE.set(Some(controller.session_options().font_size));
    });
    run(shots);
}

fn run(mut shots: VecDeque<Shot>) {
    let Some(shot) = shots.pop_front() else {
        crate::diag::text("GALLERY_DONE", "1");
        if let Some(mtm) = MainThreadMarker::new() {
            terminate(mtm);
        }
        return;
    };
    if let Err(reason) = (shot.open)() {
        crate::diag::log!("{} を開けなかった: {reason}", shot.name);
    }
    after(SETTLE, move || {
        take(shot.name, false, move || {
            take(shot.name, true, move || {
                if let Some(mtm) = MainThreadMarker::new() {
                    ffi::controls::set_app_appearance(mtm, None);
                }
                (shot.close)();
                after(SETTLE, move || run(shots));
            });
        });
    });
}

/// 外観を決め、描き直しを待ってから、見えているウィンドウの枠を出して撮り終えるのを待つ。
fn take(name: &'static str, dark: bool, then: impl FnOnce() + Send + 'static) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    ffi::controls::set_app_appearance(mtm, Some(dark));
    after(SNAPSHOT_SETTLE, move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let rects: Vec<String> = visible_windows(mtm)
            .iter()
            .map(|window| capture_rect(mtm, window))
            .collect();
        let appearance = if dark { "dark" } else { "light" };
        crate::diag::text(
            "GALLERY_STATE",
            &format!("{name}-{appearance} {}", rects.join(";")),
        );
        wait_ack(ACK_TRIES, then);
    });
}

fn wait_ack(tries: u32, then: impl FnOnce() + Send + 'static) {
    let Some(dir) = std::env::var_os("SNIPDIFF_GALLERY_DIR").map(PathBuf::from) else {
        crate::diag::log!("SNIPDIFF_GALLERY_DIR がないので待たない");
        then();
        return;
    };
    let ack = dir.join("ack");
    if ack.exists() {
        if let Err(error) = std::fs::remove_file(&ack) {
            crate::diag::log!("撮り終えた合図を消せなかった: {error}");
        }
        then();
    } else if tries == 0 {
        crate::diag::log!("撮り終えた合図が来ないので先へ進む");
        then();
    } else {
        after(Duration::from_millis(100), move || {
            wait_ack(tries - 1, then);
        });
    }
}

/// 見えているウィンドウ。メインのウィンドウを先にし、シートは親の枠で撮るので除く。
fn visible_windows(mtm: MainThreadMarker) -> Vec<Retained<NSWindow>> {
    let mut main = None;
    with_current(|controller| main = Some(Retained::from(controller.window())));
    let others = NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .filter(|window| window.isVisible() && !window.isSheet())
        .filter(|window| main.as_ref().is_none_or(|main| main != window))
        .collect::<Vec<_>>();
    main.into_iter().chain(others).collect()
}

/// `screencapture -R` に渡す矩形。付いているシートがはみ出すときは、その分も含める。
fn capture_rect(mtm: MainThreadMarker, window: &NSWindow) -> String {
    let mut frame = window.frame();
    if let Some(sheet) = window.attachedSheet() {
        frame = union(frame, sheet.frame());
    }
    let height = NSScreen::screens(mtm)
        .firstObject()
        .map_or(0.0, |main| main.frame().size.height);
    let top = height - (frame.origin.y + frame.size.height);
    format!(
        "{:.0},{:.0},{:.0},{:.0}",
        frame.origin.x, top, frame.size.width, frame.size.height
    )
}

fn union(a: NSRect, b: NSRect) -> NSRect {
    let left = a.origin.x.min(b.origin.x);
    let bottom = a.origin.y.min(b.origin.y);
    let right = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let top = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    NSRect::new(
        NSPoint::new(left, bottom),
        objc2_foundation::NSSize::new(right - left, top - bottom),
    )
}

fn main_thread() -> Result<MainThreadMarker, String> {
    MainThreadMarker::new().ok_or_else(|| "メインスレッドでない".to_owned())
}

fn with_controller(
    action: impl FnOnce(&WindowController) -> Result<(), String>,
) -> Result<(), String> {
    let mut result = Err("ウィンドウがない".to_owned());
    with_current(|controller| result = action(controller));
    result
}

/// 案内のシートが出ているか。
fn expect_main_sheet() -> Result<(), String> {
    with_controller(|controller| {
        controller
            .window()
            .attachedSheet()
            .map(|_| ())
            .ok_or_else(|| "案内のシートが出ていない".to_owned())
    })
}

/// ツールバーの空白無視と折り返しを押す。
fn toggle_toolbar() -> Result<(), String> {
    let mtm = main_thread()?;
    with_controller(|controller| {
        let toolbar = controller.toolbar();
        let sent = ffi::controls::send_action(mtm, toolbar.ignore_whitespace_button())
            && ffi::controls::send_action(mtm, toolbar.word_wrap_button());
        if sent {
            Ok(())
        } else {
            Err("ツールバーのボタンのアクションが届かなかった".to_owned())
        }
    })
}

fn toggle_compact() -> Result<(), String> {
    if click_menu_item(sel!(toggleCompact:)) {
        Ok(())
    } else {
        Err("表示 > Compact を実行できなかった".to_owned())
    }
}

fn set_font_size(size: u8) -> Result<(), String> {
    with_controller(|controller| {
        controller.run_command(Command::SetFontSize(size));
        Ok(())
    })
}

fn restore_font_size() {
    if let Some(size) = ORIGINAL_FONT_SIZE.get() {
        log_failure("文字の大きさを戻す", set_font_size(size));
    }
}

fn log_failure(what: &str, result: Result<(), String>) {
    if let Err(reason) = result {
        crate::diag::log!("{what}ことができなかった: {reason}");
    }
}

fn load_unicode() -> Result<(), String> {
    with_controller(|controller| {
        paste(controller, Side::Original, UNICODE_LEFT);
        paste(controller, Side::Modified, UNICODE_RIGHT);
        Ok(())
    })
}

/// 左の入力の U+200B の上にポインタを重ねる。
fn hover_invisible() -> Result<(), String> {
    with_controller(|controller| {
        let pane = &controller.input_pane(Side::Original).pane;
        let at = ffi::appkit::copy_utf16(&pane.storage.string())
            .iter()
            .position(|&unit| unit == 0x200b)
            .ok_or("U+200B がない")?;
        let rect = pane.char_rect(at..at + 1);
        let point = NSPoint::new(
            rect.origin.x + rect.size.width / 2.0,
            rect.origin.y + rect.size.height / 2.0,
        );
        crate::unicode::pointer_moved(&pane.view, point);
        Ok(())
    })
}

/// 大きな貼り付けの確認を出す。確認は閉じるまで戻らないので、次の実行ループで出し、撮っている間の
/// 手順は確認の実行ループの中で進める。閉じるのは `abort_modal`。
///
/// GCD のメインキューの処理（`after`）の中で出すと、確認が閉じるまで同じキューの次の処理が動かず、
/// 手順が止まる。そのため、メインスレッドの実行ループに積んで出す。
fn show_large_paste() -> Result<(), String> {
    ffi::appkit::perform_in_main_run_loop(main_thread()?, || {
        ffi::guarded("大きな貼り付けの確認", || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let text = NSString::from_str(&"x".repeat(LARGE_BYTES));
            let shown = ffi::pasteboard::with_private_string(&text, |pasteboard| {
                crate::large_paste::confirm(mtm, pasteboard)
            });
            if shown.is_none() {
                crate::diag::log!("名前のないペーストボードに載せられなかった");
            }
        });
    });
    Ok(())
}

fn abort_modal() {
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        if app.modalWindow().is_some() {
            app.abortModal();
        }
    }
}

fn show_about() -> Result<(), String> {
    if click_menu_item(sel!(orderFrontStandardAboutPanel:)) {
        Ok(())
    } else {
        Err("SnipDiff について を実行できなかった".to_owned())
    }
}

fn show_whats_new() -> Result<(), String> {
    if click_menu_item(sel!(showWhatsNew:)) {
        Ok(())
    } else {
        Err("このバージョンの変更点 を実行できなかった".to_owned())
    }
}

/// メインのウィンドウ以外の、見えているウィンドウを閉じる。
fn close_other_windows() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    for window in visible_windows(mtm).iter().skip(1) {
        window.orderOut(None);
    }
}

fn open_settings_tab(index: isize) -> Result<(), String> {
    let shown = preferences_window().is_ok_and(|window| window.isVisible());
    if !shown && !perform_nested_item(sel!(showPreferences:), 0) {
        return Err("SnipDiff > 設定… を実行できなかった".to_owned());
    }
    preferences_window()?
        .contentViewController()
        .ok_or("設定ウィンドウに中身がない")?
        .downcast::<NSTabViewController>()
        .map_err(|_| "設定ウィンドウの中身がタブでない".to_owned())?
        .setSelectedTabViewItemIndex(index);
    Ok(())
}

fn show_reset_sheet() -> Result<(), String> {
    open_settings_tab(0)?;
    let mtm = main_thread()?;
    let sent = with_state(|state| {
        state
            .preferences()
            .and_then(|preferences| preferences.reset_button(ResetScope::General))
            .is_some_and(|button| ffi::controls::send_action(mtm, button))
    })
    .unwrap_or(false);
    if sent {
        Ok(())
    } else {
        Err("一般の「デフォルトに戻す…」を押せなかった".to_owned())
    }
}

fn cancel_reset_sheet() {
    match preferences_window().and_then(|window| super::reset::sheet_button(&window, "キャンセル"))
    {
        Ok(button) => ffi::controls::click(&button),
        Err(reason) => crate::diag::log!("確認のシートを閉じられなかった: {reason}"),
    }
    if let Ok(window) = preferences_window() {
        window.orderOut(None);
    }
}
