//! mac 側の改行コードの扱い（設計書 6 章の 7・8）。
//!
//! 正規化と変換の規則は core の `text` に置き、ここには `NSTextView` との受け渡しと、
//! 挿入位置に依存する規則だけを置く。

use std::borrow::Cow;

use objc2::rc::Retained;
use objc2_app_kit::NSTextView;
use objc2_foundation::NSString;
use snipdiff_core::text::{self, CR, Eol, LF};

use crate::ffi;

/// コピーする選択範囲の文字列を、改行コードを変換して返す。選択が空なら `None`。
///
/// 複数の範囲を選んでいるときは LF でつないでから変換する（`NSTextView` の既定のコピーと同じ並び）。
pub(crate) fn selected_text_for_copy(view: &NSTextView, eol: Eol) -> Option<Retained<NSString>> {
    let string = view.string();
    let mut joined = Vec::new();
    for range in ffi::appkit::selected_ranges(view) {
        if range.length == 0 {
            continue;
        }
        if !joined.is_empty() {
            joined.push(LF);
        }
        joined.extend(ffi::appkit::copy_utf16_range(&string, range));
    }
    (!joined.is_empty()).then(|| ffi::appkit::ns_string_from_utf16(&text::apply_eol(&joined, eol)))
}

/// 挿入する文字列の CRLF と CR を LF にする。
///
/// 末尾が単独の CR で、挿入位置の直後の文字が LF（`next_is_lf`）なら、その CR は捨てて、
/// 既存の LF と合わせて 1 つの改行にする（Monaco と同じ）。
pub(crate) fn normalize_insertion(units: &[u16], next_is_lf: bool) -> Cow<'_, [u16]> {
    let units = match units.strip_suffix(&[CR]) {
        Some(head) if next_is_lf => head,
        _ => units,
    };
    text::normalize_eol(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn crlf_と_cr_を_lf_にする() {
        assert_eq!(
            *normalize_insertion(&u("a\r\nb\rc\n"), false),
            u("a\nb\nc\n")
        );
    }

    #[test]
    fn 末尾の_cr_と直後の_lf_は_1_つの改行にまとめる() {
        assert_eq!(*normalize_insertion(&u("a\r"), true), u("a"));
        assert_eq!(*normalize_insertion(&u("a\r"), false), u("a\n"));
    }

    #[test]
    fn 末尾の_crlf_は直後が_lf_でも_1_つの改行として残す() {
        assert_eq!(*normalize_insertion(&u("a\r\n"), true), u("a\n"));
    }

    #[test]
    fn cr_を含まなければ写さない() {
        assert!(matches!(
            normalize_insertion(&u("a\nb"), true),
            Cow::Borrowed(_)
        ));
    }
}
