//! 移植元の JS と同じ結果を出すための、文字列と数の小さな道具。
//!
//! 文字列は UTF-16 のコードユニット列（`&[u16]`）で扱う。JS の `length` と添字が UTF-16 単位なので、
//! 単語境界や短い一致の長さの判定を Monaco と一致させるため（設計書 3 章）。

/// ECMAScript の `WhiteSpace` と `LineTerminator`。`String.prototype.trim` と正規表現の `\s` が対象にする文字。
///
/// Rust の `char::is_whitespace` とは違い、U+FEFF を含み U+0085 を含まない（設計書 2.1 節）。
/// `Zs` は Unicode 6.3 以降で変わっていない（U+180E は 6.3 で外れた）。
pub(crate) const fn is_js_whitespace(unit: u16) -> bool {
    matches!(
        unit,
        0x09..=0x0D
            | 0x20
            | 0xA0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
            | 0xFEFF
    )
}

/// `String.prototype.trimStart`。
pub(crate) fn trim_start(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|&unit| !is_js_whitespace(unit))
        .unwrap_or(text.len());
    &text[start..]
}

/// `String.prototype.trimEnd`。
pub(crate) fn trim_end(text: &[u16]) -> &[u16] {
    let end = text
        .iter()
        .rposition(|&unit| !is_js_whitespace(unit))
        .map_or(0, |i| i + 1);
    &text[..end]
}

/// `String.prototype.trim`。
pub(crate) fn trim(text: &[u16]) -> &[u16] {
    trim_end(trim_start(text))
}

/// 長さ・添字を、移植元の JS の数と同じく符号付きで扱う。
///
/// Monaco は範囲を一時的に負の位置へずらすことがある（`deltaStart(-prefix.length)` など）ので、
/// 位置は `isize` で持つ。`Vec` の長さは `isize::MAX` を超えないので、符号を付け替えても値は変わらない。
pub(crate) const fn signed(len: usize) -> isize {
    len.cast_signed()
}

/// 行番号・列を `u32` にする。範囲の外は飽和させる（2^32 行・2^32 列を超える入力は扱わない）。
pub(crate) fn to_u32(value: isize) -> u32 {
    u32::try_from(value.max(0)).unwrap_or(u32::MAX)
}

/// 行の長さを JS の数（倍精度）にする。
///
/// 2^32 コードユニット（8 GiB）を超える行は扱わないので、`u32` を経て値を変えずに変換する
/// （超えたときは `u32::MAX` に飽和させる）。
pub(crate) fn number(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn trim_matches_js_string_prototype_trim() {
        // JS の trim は U+FEFF・U+2028・U+3000・U+00A0 を除き、U+0085・U+200B は除かない。
        let text = utf16("\u{FEFF}\u{2028}\u{3000}\u{A0}\t x \u{85}\u{200B}");
        assert_eq!(trim(&text), utf16("x \u{85}\u{200B}").as_slice());
        let text = utf16("\u{85} y \u{2029}\u{202F}");
        assert_eq!(trim(&text), utf16("\u{85} y").as_slice());
        assert!(
            trim_start(&utf16(" \u{FEFF}")).is_empty(),
            "空白だけの行は空になる"
        );
        assert_eq!(trim_end(&utf16("a\u{180E}")), utf16("a\u{180E}").as_slice());
    }
}
