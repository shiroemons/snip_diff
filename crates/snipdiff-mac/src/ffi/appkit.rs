//! objc2 で unsafe になっている AppKit の呼び出しを、安全な関数に包む。

use objc2::MainThreadOnly as _;
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2_app_kit::{NSBackingStoreType, NSMenuItem, NSWindow, NSWindowStyleMask};
use objc2_foundation::{
    MainThreadMarker, NSObject, NSObjectNSDelayedPerforming as _, NSPoint, NSRect, NSSize, NSString,
};

/// 標準のスタイル（タイトル・閉じる・しまう・拡大縮小）のウィンドウを作る。
pub(crate) fn new_window(mtm: MainThreadMarker, size: NSSize) -> Retained<NSWindow> {
    // SAFETY: 下で setReleasedWhenClosed(false) にし、解放は Retained に任せる。
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), size),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: ウィンドウコントローラーを使わずに作ったウィンドウは、閉じたときに
    // AppKit 側で解放されると Retained と二重解放になるため、自動解放を止める。
    unsafe { window.setReleasedWhenClosed(false) };
    window
}

/// nil ターゲット（レスポンダチェーン）へ action を送るメニュー項目を作る。
pub(crate) fn new_menu_item(
    mtm: MainThreadMarker,
    title: &str,
    action: Sel,
    key: &str,
) -> Retained<NSMenuItem> {
    // SAFETY: ターゲットは nil。受け手が応答しない場合、AppKit は項目を無効にするだけで送信しない。
    // action は受け手が id 1 つを受けるメソッドとして実装しているものだけを渡す。
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    }
}

/// target の selector を、メインスレッドのランループのタイマーで delay 秒後に呼ぶ。
///
/// 呼ばれる側は、id 1 つを受けて戻り値のないメソッドとして定義しておくこと。
pub(crate) fn perform_after_delay(
    _mtm: MainThreadMarker,
    target: &NSObject,
    selector: Sel,
    delay: f64,
) {
    // SAFETY: メインスレッドから予約するので、メインスレッドのランループで呼ばれる。
    // selector は id 1 つを受けて戻り値のないメソッド（呼び出し側の取り決め）。
    unsafe { target.performSelector_withObject_afterDelay(selector, None, delay) };
}
