//! ペーストボードの文字列の読み書き。

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSArray;
#[cfg(feature = "e2e-driver")]
use objc2_foundation::NSString;

use super::appkit;

/// ペーストボードに文字列の型があるか。中身は読まないので、メニューの有効・無効の判定に使える。
pub(crate) fn has_string(pasteboard: &NSPasteboard) -> bool {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard
        .availableTypeFromArray(&NSArray::from_slice(&[string_type]))
        .is_some()
}

/// ペーストボードの文字列を UTF-16 で読む。文字列の型がなければ `None`。
pub(crate) fn read_string(pasteboard: &NSPasteboard) -> Option<Vec<u16>> {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard
        .stringForType(string_type)
        .map(|string| appkit::copy_utf16(&string))
}

/// 名前のないペーストボードに文字列の型だけを載せて `use_pasteboard` に渡し、終わったら消す。
/// 利用者のクリップボード（一般のペーストボード）は書き換えない。載せられなければ `None`（計測の台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn with_private_string<R>(
    text: &NSString,
    use_pasteboard: impl FnOnce(&NSPasteboard) -> R,
) -> Option<R> {
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard.clearContents();
    let result = pasteboard
        .setString_forType(text, string_type)
        .then(|| use_pasteboard(&pasteboard));
    // 名前のないペーストボードは、消すまでペーストボードのサーバーに残る。
    // SAFETY: releaseGlobally は引数も戻り値もなく、このペーストボードをサーバーから消すだけ。
    // objc2-app-kit に生成されていないので、宣言どおりの形で送る。
    let () = unsafe { objc2::msg_send![&*pasteboard, releaseGlobally] };
    result
}

/// 名前のないペーストボードから、⌘V と同じ `readSelectionFromPasteboard:` で `view` の選択範囲に
/// 貼り付ける（計測の台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn paste_string(view: &objc2_app_kit::NSTextView, text: &NSString) -> bool {
    with_private_string(text, |pasteboard| {
        view.readSelectionFromPasteboard(pasteboard)
    })
    .unwrap_or(false)
}
