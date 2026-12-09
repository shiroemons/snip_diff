//! 計測の台本から、⌘V と同じ道で貼り付ける（feature `e2e-driver`）。

use objc2::msg_send;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString, NSTextView};
use objc2_foundation::NSString;

/// 名前のないペーストボードに文字列の型だけを載せ、⌘V と同じ `readSelectionFromPasteboard:` で
/// `view` の選択範囲に貼り付ける。利用者のクリップボード（一般のペーストボード）は書き換えない。
pub(crate) fn paste_string(view: &NSTextView, text: &NSString) -> bool {
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard.clearContents();
    let pasted = pasteboard.setString_forType(text, string_type)
        && view.readSelectionFromPasteboard(&pasteboard);
    // 名前のないペーストボードは、消すまでペーストボードのサーバーに残る。
    // SAFETY: releaseGlobally は引数も戻り値もなく、このペーストボードをサーバーから消すだけ。
    // objc2-app-kit に生成されていないので、宣言どおりの形で送る。
    let () = unsafe { msg_send![&*pasteboard, releaseGlobally] };
    pasted
}
