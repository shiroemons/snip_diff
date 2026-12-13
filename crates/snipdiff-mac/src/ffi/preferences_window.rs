//! 設定ウィンドウの NSWindow。esc と ⌘W で閉じる（設計書 9 章）。
//!
//! 現行の設定画面は esc で閉じるモーダルだった。設定ウィンドウは即時に反映するので、閉じても変更は
//! 残る。メニューには「閉じる」（⌘W）がない（現行も macOS では置いていない）ので、メインのウィンドウは
//! ⌘W で閉じず、設定ウィンドウだけが受ける。

use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSEvent, NSEventModifierFlags, NSResponder, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSObject, NSPoint, NSRect, NSSize};

use super::guarded;

define_class!(
    // SAFETY:
    // - 親クラスの NSWindow にサブクラス化の制約はない。
    // - Drop を実装していない。
    #[unsafe(super(NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    struct PreferencesWindow;

    impl PreferencesWindow {
        // SAFETY: keyDown: は NSResponder の宣言と一致する（NSEvent 1 つを受け、戻り値なし）。
        // 部品が受けなかったキーは、ファーストレスポンダーからこのウィンドウの keyDown: までたどる。
        // esc を cancelOperation: に変えるのはテキストの入力のキー割り当てだけで、設定ウィンドウには
        // 文字を入れる部品がないので、esc はここで受ける（cancelOperation: では届かなかった）。
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if guarded("keyDown:", || is_escape(event)) {
                self.performClose(None);
                return;
            }
            // SAFETY: 親クラスの同じメソッドに、受け取った引数をそのまま渡す。
            unsafe { msg_send![super(self), keyDown: event] }
        }

        // SAFETY: performKeyEquivalent: は NSWindow の宣言と一致する（NSEvent 1 つを受け、BOOL を返す）。
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> Bool {
            if guarded("performKeyEquivalent:", || is_command_w(event)) {
                self.performClose(None);
                return Bool::YES;
            }
            // SAFETY: 親クラスの同じメソッドに、受け取った引数をそのまま渡す。
            unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }
    }
);

/// 修飾キーのない esc か。
fn is_escape(event: &NSEvent) -> bool {
    /// esc のキーコード（`kVK_Escape`。配列によらない）。
    const ESCAPE: u16 = 0x35;
    let modifiers = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
    event.keyCode() == ESCAPE && modifiers.is_empty()
}

/// 修飾キーが ⌘ だけの W か。
fn is_command_w(event: &NSEvent) -> bool {
    let modifiers = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
    modifiers == NSEventModifierFlags::Command
        && event
            .charactersIgnoringModifiers()
            .is_some_and(|characters| characters.to_string().eq_ignore_ascii_case("w"))
}

/// 設定ウィンドウを作る。大きさは、中身のビューコントローラーを置いたときに合わせる。
pub(crate) fn new(mtm: MainThreadMarker) -> Retained<NSWindow> {
    let this = PreferencesWindow::alloc(mtm).set_ivars(());
    let frame = NSRect::new(NSPoint::ZERO, NSSize::new(480.0, 300.0));
    let mask =
        NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
    // SAFETY: NSWindow の指定イニシャライザ。型は NSWindow.h の宣言と一致する。
    let window: Retained<PreferencesWindow> = unsafe {
        msg_send![
            super(this),
            initWithContentRect: frame,
            styleMask: mask,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    // SAFETY: 閉じたときに AppKit 側で解放されると、Retained と二重解放になるため止める。
    unsafe { window.setReleasedWhenClosed(false) };
    window.into_super()
}
