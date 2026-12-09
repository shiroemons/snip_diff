//! 計測の台本から、インプットメソッド（日本語入力）と同じ道で文字を入れる（feature `e2e-driver`）。
//!
//! インプットメソッドは、変換中の文字を `setMarkedText:selectedRange:replacementRange:` で置き、
//! 確定した文字を `insertText:replacementRange:` で入れる。どちらもテキストビューに直接送るので、
//! 利用者の入力ソースの設定は変えない。

use objc2_app_kit::{NSTextInputClient as _, NSTextView};
use objc2_foundation::{NSNotFound, NSRange, NSString};

/// 置き換える範囲を「今の変換中の文字、なければ選択範囲」にする値。インプットメソッドが送る既定と同じ。
fn current_marked_or_selected() -> NSRange {
    NSRange::new(NSNotFound.cast_unsigned(), 0)
}

/// 変換中の文字（未確定の文字）を `text` にし、カーソルをその末尾に置く。
pub(crate) fn set_marked_text(view: &NSTextView, text: &str) {
    let text = NSString::from_str(text);
    let caret = NSRange::new(text.length(), 0);
    // SAFETY: `string` には NSString を渡す（NSTextInputClient の宣言で許される型の 1 つ）。
    unsafe {
        view.setMarkedText_selectedRange_replacementRange(
            &text,
            caret,
            current_marked_or_selected(),
        );
    }
}

/// 変換中の文字を `text` で確定する。
pub(crate) fn commit_text(view: &NSTextView, text: &str) {
    let text = NSString::from_str(text);
    // SAFETY: `string` には NSString を渡す（NSTextInputClient の宣言で許される型の 1 つ）。
    unsafe { view.insertText_replacementRange(&text, current_marked_or_selected()) };
}
