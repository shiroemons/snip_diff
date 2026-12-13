//! 描く直前にハイライトの文字色を返す、`NSLayoutManagerDelegate` のメソッドの中身（設計書 7 章）。
//!
//! 入力ペインと差分ペインのデリゲートが、`layoutManager:shouldUseTemporaryAttributes:
//! forDrawingToScreen:atCharacterIndex:effectiveRange:` から呼ぶ。一時属性を何も付けていなくても、
//! 描く文字の範囲ごとに呼ばれ、返した辞書が文字の属性に重ねて使われる（段階 1 の試作で確かめた）。

use objc2::Message as _;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSAttributedStringKey, NSDictionary, NSMutableCopying as _, NSRange};

use super::guarded_or;
use crate::highlight::Painter;

type Attributes = NSDictionary<NSAttributedStringKey, AnyObject>;

/// `char_index` から描く文字に使う属性を返し、`effective` に同じ属性が続く範囲を書く。
///
/// ほかの一時属性（`attrs`。IME の変換中の下線など）がある範囲は、それに文字色を足す。
/// 同じ種類の属性があれば、ほかの一時属性の方を使う。
///
/// # Safety
///
/// `effective` は null か、この呼び出しの間だけ有効で、ほかから参照されない `NSRange` を指すこと
/// （デリゲートのメソッドの引数をそのまま渡せば満たす）。
pub(crate) unsafe fn temporary_attributes(
    painter: &Painter,
    attrs: &Attributes,
    char_index: usize,
    effective: *mut NSRange,
) -> Retained<Attributes> {
    // panic したら色を付けずに描く。
    let (color, end) = guarded_or("shouldUseTemporaryAttributes", (None, usize::MAX), || {
        painter.attributes_at(char_index)
    });
    // SAFETY: 呼び出し側の約束（null か、有効でほかから参照されない）。
    if let Some(effective) = unsafe { effective.as_mut() } {
        // AppKit が渡す範囲（attrs が続く範囲）の中に収め、少なくとも 1 文字は進める。
        let limit = if effective.end() > char_index {
            effective.end()
        } else {
            usize::MAX
        };
        let end = end.min(limit).max(char_index + 1);
        *effective = NSRange::new(char_index, end - char_index);
    }
    match color {
        None => attrs.retain(),
        Some(color) if attrs.count() == 0 => color,
        Some(color) => {
            let merged = color.mutableCopy();
            merged.addEntriesFromDictionary(attrs);
            Retained::into_super(merged)
        }
    }
}
