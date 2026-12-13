//! ペーストボードの文字列の読み書き。

use objc2::rc::Retained;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardType, NSPasteboardTypeFileURL, NSPasteboardTypeString,
};
#[cfg(feature = "e2e-driver")]
use objc2_foundation::NSString;
use objc2_foundation::{NSArray, NSUTF8StringEncoding};

use super::appkit;

/// 入力ペインがドロップで受け付ける型（文字列だけ。設計書 6 章の 6）。
///
/// `NSTextView` は、受け付ける型のうち、自分が読める型（`readablePasteboardTypes`）にもある型でドロップを
/// 受ける。読める型は、文字列の型を今も古い名前の `NSStringPboardType` で持つ。新しい名前の
/// `NSPasteboardTypeString` だけを受け付けると型が一致せず、選んだ文字列のドラッグでの移動もできない。
/// 読める型が新しい名前に変わっても受けられるよう、両方の名前を入れる。
pub(crate) fn droppable_types() -> Retained<NSArray<NSPasteboardType>> {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    #[expect(
        deprecated,
        reason = "NSTextView の読める型が古い名前で文字列の型を持つので、同じ名前で照らし合わせる"
    )]
    // SAFETY: 同上。
    let legacy_string_type = unsafe { objc2_app_kit::NSStringPboardType };
    NSArray::from_slice(&[legacy_string_type, string_type])
}

/// 入力ペインの受け付ける型に、`NSTextView` が読める型と同じ名前の型があるか。ないと、ドロップを型で断り、
/// 選んだ文字列のドラッグでの移動もできない（計測の台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn droppable_by(view: &objc2_app_kit::NSTextView) -> bool {
    let readable = view.readablePasteboardTypes();
    droppable_types()
        .iter()
        .any(|kind| readable.containsObject(&kind))
}

/// ペーストボードにファイルの URL があるか。Finder からファイルをドラッグすると、ファイル名の文字列の
/// 型も付くことがあるので、文字列の型の有無ではファイルのドロップを断れない。
pub(crate) fn has_file(pasteboard: &NSPasteboard) -> bool {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let file_type = unsafe { NSPasteboardTypeFileURL };
    pasteboard
        .availableTypeFromArray(&NSArray::from_slice(&[file_type]))
        .is_some()
}

/// ペーストボードに文字列の型があるか。中身は読まないので、メニューの有効・無効の判定に使える。
pub(crate) fn has_string(pasteboard: &NSPasteboard) -> bool {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard
        .availableTypeFromArray(&NSArray::from_slice(&[string_type]))
        .is_some()
}

/// ペーストボードの文字列の UTF-8 でのバイト数（ファイルにしたときの大きさ）。文字列の型がなければ
/// `None`。
pub(crate) fn string_utf8_len(pasteboard: &NSPasteboard) -> Option<usize> {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard
        .stringForType(string_type)
        .map(|string| string.lengthOfBytesUsingEncoding(NSUTF8StringEncoding))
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
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    with_private_items(&[(string_type, text)], use_pasteboard)
}

/// ファイルのドラッグと同じくファイルの URL とファイル名の文字列を載せたペーストボードをファイルと
/// 判定し、文字列だけのペーストボードはファイルと判定しないか（計測の台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn detects_file_drags() -> bool {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let string_type = unsafe { NSPasteboardTypeString };
    // SAFETY: 同上。
    let file_type = unsafe { NSPasteboardTypeFileURL };
    let name = objc2_foundation::ns_string!("example.txt");
    let file = with_private_items(
        &[
            (
                file_type,
                objc2_foundation::ns_string!("file:///example.txt"),
            ),
            (string_type, name),
        ],
        has_file,
    );
    let text = with_private_items(&[(string_type, name)], has_file);
    file == Some(true) && text == Some(false)
}

/// 名前のないペーストボードに、型ごとの文字列を載せて `use_pasteboard` に渡し、終わったら消す。
/// 載せられなければ `None`（計測の台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn with_private_items<R>(
    items: &[(&NSPasteboardType, &NSString)],
    use_pasteboard: impl FnOnce(&NSPasteboard) -> R,
) -> Option<R> {
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    let result = items
        .iter()
        .all(|(kind, text)| pasteboard.setString_forType(text, kind))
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

/// ほかのアプリの書式付きのコピーと同じく、RTF と書式なしの文字列を載せた名前のないペーストボードから、
/// ⌘V と同じ道で `view` の選択範囲に貼り付ける（計測の台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn paste_rich_text(
    view: &objc2_app_kit::NSTextView,
    rtf: &NSString,
    plain: &NSString,
) -> bool {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let rtf_type = unsafe { objc2_app_kit::NSPasteboardTypeRTF };
    // SAFETY: 同上。
    let string_type = unsafe { NSPasteboardTypeString };
    with_private_items(&[(rtf_type, rtf), (string_type, plain)], |pasteboard| {
        view.readSelectionFromPasteboard(pasteboard)
    })
    .unwrap_or(false)
}
