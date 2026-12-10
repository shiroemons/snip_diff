//! 改行の正規化、改行コードの数え上げ、行頭位置の索引、コピー時の改行の変換（設計書 2.1 節、6 章の 7 と 8）。
//!
//! テキストは UTF-16 のコードユニット列で扱う。孤立サロゲートも 1 単位としてそのまま通す
//! （`NSString` も Monaco も孤立サロゲートを許すので、ここで弾いたり置き換えたりすると位置がずれる）。
//!
//! 座標の決まり（この crate の公開 API で共通）:
//! - 行番号は 1 始まりの `u32`（Monaco と `diff` の型に合わせる）。
//! - オフセットは 0 始まりの `usize` で、UTF-16 のコードユニットで数える（`NSRange` と同じ）。
//! - 列は `Position` では 1 始まり（Monaco と同じ）。
//! - 行の区切りは LF だけ（Monaco と同じ）。U+2028・U+2029・U+0085 では区切らない。

use std::borrow::Cow;
use std::ops::Range;

use crate::diff::Position;

/// 改行（LF、U+000A）。内部のテキストの行の区切りはこれだけ。
pub const LF: u16 = 0x000A;
/// 復帰（CR、U+000D）。入力の時点で LF に直すので、正規化した後のテキストには残らない。
pub const CR: u16 = 0x000D;

/// `usize` を `u32` に詰める。収まらないときは `u32::MAX` にする。
///
/// 行数や行の長さが `u32` を超えるのは 4G 単位を超えるテキストだけで、貼り付けの確認（10MB）より
/// はるかに大きい。そこで落とさずに飽和させ、範囲の検査（`LineIndex` の丸め）に任せる。
pub(crate) fn saturating_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// 正規化する前のテキストに含まれる改行コードの個数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EolCounts {
    /// CR を前に持たない LF の個数。
    pub lf: usize,
    /// CRLF の組の個数。
    pub crlf: usize,
    /// LF が後ろに続かない CR の個数。
    pub cr: usize,
}

impl EolCounts {
    /// 改行の総数。
    #[must_use]
    pub const fn total(&self) -> usize {
        self.lf + self.crlf + self.cr
    }

    /// 多い方の改行コード（設計書 6 章の 7）。改行がなければ `None`（その側の設定を変えない）。
    ///
    /// Monaco の `setValue` の後の `getEOL()` と同じ規則で、CR を含む改行（CRLF と CR だけ）が半分を
    /// 超えたら CRLF にする。同数なら LF。規則は tests/fixtures/diff/eol.json（`tools/diff-oracle` が
    /// Monaco から作る）と突き合わせる。
    #[must_use]
    pub const fn majority(&self) -> Option<Eol> {
        match self.total() {
            0 => None,
            total if 2 * (self.crlf + self.cr) > total => Some(Eol::Crlf),
            _ => Some(Eol::Lf),
        }
    }
}

/// 改行コードの個数を数える。CRLF は 1 つの改行として数え、LF・CR には含めない。
#[must_use]
pub fn count_eols(text: &[u16]) -> EolCounts {
    let mut counts = EolCounts::default();
    let mut units = text.iter().copied().peekable();
    while let Some(unit) = units.next() {
        match unit {
            CR if units.peek() == Some(&LF) => {
                units.next();
                counts.crlf += 1;
            }
            CR => counts.cr += 1,
            LF => counts.lf += 1,
            _ => {}
        }
    }
    counts
}

/// CR を含むか。含まなければ正規化は要らない。
///
/// mac 側が `textView:shouldChangeTextInRanges:replacementStrings:` で、置き換え文字列を
/// 自分で書き直すかどうかを決めるのに使う（設計書 6 章の 7）。
#[must_use]
pub fn contains_cr(text: &[u16]) -> bool {
    text.contains(&CR)
}

/// CRLF と CR を LF にする。CR を含まなければ写さずに借用で返す。
#[must_use]
pub fn normalize_eol(text: &[u16]) -> Cow<'_, [u16]> {
    let Some(first_cr) = text.iter().position(|&unit| unit == CR) else {
        return Cow::Borrowed(text);
    };
    let mut normalized = Vec::with_capacity(text.len());
    normalized.extend_from_slice(&text[..first_cr]);
    let mut rest = text[first_cr..].iter().copied().peekable();
    while let Some(unit) = rest.next() {
        if unit == CR {
            normalized.push(LF);
            if rest.peek() == Some(&LF) {
                rest.next();
            }
        } else {
            normalized.push(unit);
        }
    }
    Cow::Owned(normalized)
}

/// CRLF と CR を、その場で LF にする。変えたら `true` を返す。
///
/// `getCharacters:range:` で写した `Vec<u16>` を、もう 1 つ写さずに直すため。
pub fn normalize_eol_in_place(text: &mut Vec<u16>) -> bool {
    let Some(first_cr) = text.iter().position(|&unit| unit == CR) else {
        return false;
    };
    // 読む位置は書く位置より常に前にあるので、前から詰めて書いても未読の部分を壊さない。
    let mut write = first_cr;
    let mut read = first_cr;
    while read < text.len() {
        let unit = text[read];
        read += 1;
        if unit == CR {
            text[write] = LF;
            if text.get(read) == Some(&LF) {
                read += 1;
            }
        } else {
            text[write] = unit;
        }
        write += 1;
    }
    text.truncate(write);
    true
}

/// コピー時に使う改行コード（設計書 6 章の 8）。テキストの内部は常に LF。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Eol {
    /// LF のまま。
    Lf,
    /// LF を CRLF にする。
    Crlf,
}

/// コピーする文字列の改行を `eol` にする。変える必要がなければ借用で返す。
///
/// 前提: `text` は正規化済み（LF だけ）。CR がすでに前にある LF は、CRCRLF にしないよう変えない。
#[must_use]
pub fn apply_eol(text: &[u16], eol: Eol) -> Cow<'_, [u16]> {
    match eol {
        Eol::Lf => Cow::Borrowed(text),
        Eol::Crlf => {
            let lf_count = text.iter().filter(|&&unit| unit == LF).count();
            if lf_count == 0 {
                return Cow::Borrowed(text);
            }
            let mut converted = Vec::with_capacity(text.len() + lf_count);
            let mut previous = None;
            for &unit in text {
                if unit == LF && previous != Some(CR) {
                    converted.push(CR);
                }
                converted.push(unit);
                previous = Some(unit);
            }
            Cow::Owned(converted)
        }
    }
}

/// JS の `String.prototype.trim` が取り除く文字か（ECMAScript の `WhiteSpace` と `LineTerminator`）。
///
/// Rust の `trim` とは U+FEFF と U+0085 の扱いが逆なので使わない（設計書 2.1 節）。
/// `Zs` の一覧は Unicode 15 のもの。
#[must_use]
pub const fn is_js_whitespace(unit: u16) -> bool {
    matches!(
        unit,
        0x0009..=0x000D
            | 0x0020
            | 0x00A0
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

/// JS の `String.prototype.trim` と同じく、前後の空白を除いた部分を返す。
#[must_use]
pub fn js_trim(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|&unit| !is_js_whitespace(unit))
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&unit| !is_js_whitespace(unit))
        .map_or(start, |last| last + 1);
    &text[start..end]
}

/// 行頭位置の索引。全文から作り直す（設計書 2.1 節の「text の `LineIndex`」）。
///
/// - 行の区切りは LF だけ。空のテキストも 1 行（空の行）とし、末尾が LF なら最後に空の行がある
///   （Monaco と同じ数え方）。
/// - 行番号を取る関数は、範囲外の行番号を debug ビルドでは panic で知らせ、release ビルドでは
///   最も近い行に丸める（範囲外の `NSRange` を `AppKit` に渡すと例外で落ちるため）。
/// - オフセットを取る関数は、テキストの長さに丸める。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineIndex {
    /// 各行の先頭のオフセット。`line_starts[0]` は常に 0 で、長さは行数と同じ。
    line_starts: Vec<usize>,
    text_len: usize,
}

impl LineIndex {
    /// `text` の行頭位置の索引を作る。
    #[must_use]
    pub fn new(text: &[u16]) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(
            text.iter()
                .enumerate()
                .filter(|&(_, &unit)| unit == LF)
                .map(|(offset, _)| offset + 1),
        );
        Self {
            line_starts,
            text_len: text.len(),
        }
    }

    /// 行数（1 以上）。
    #[must_use]
    pub fn line_count(&self) -> u32 {
        saturating_u32(self.line_starts.len())
    }

    /// 索引を作ったテキストの長さ（UTF-16 のコードユニット数）。
    #[must_use]
    pub const fn text_len(&self) -> usize {
        self.text_len
    }

    /// 1 始まりの行番号を、`line_starts` の添字にする。
    fn slot(&self, line: u32) -> usize {
        debug_assert!(
            line >= 1 && line <= self.line_count(),
            "行番号 {line} が範囲外（行数 {}）",
            self.line_count()
        );
        (line.clamp(1, self.line_count()) - 1) as usize
    }

    /// 行 `line`（1 始まり）の先頭のオフセット。
    #[must_use]
    pub fn line_start(&self, line: u32) -> usize {
        self.line_starts[self.slot(line)]
    }

    /// 行 `line` の終わりのオフセット（その行の LF の位置。LF は含まない）。
    #[must_use]
    pub fn line_end(&self, line: u32) -> usize {
        let slot = self.slot(line);
        self.line_starts
            .get(slot + 1)
            .map_or(self.text_len, |next_start| next_start - 1)
    }

    /// 行 `line` の範囲（LF を含まない）。
    #[must_use]
    pub fn line_range(&self, line: u32) -> Range<usize> {
        self.line_start(line)..self.line_end(line)
    }

    /// 行 `line` の範囲（その行の LF を含む。最後の行には LF がない）。
    #[must_use]
    pub fn line_range_with_eol(&self, line: u32) -> Range<usize> {
        let slot = self.slot(line);
        let end = self
            .line_starts
            .get(slot + 1)
            .copied()
            .unwrap_or(self.text_len);
        self.line_starts[slot]..end
    }

    /// 行 `line` の長さ（LF を含まない、UTF-16 のコードユニット数）。
    #[must_use]
    pub fn line_len(&self, line: u32) -> u32 {
        saturating_u32(self.line_end(line) - self.line_start(line))
    }

    /// オフセットを含む行の番号（1 始まり）。LF の位置はその LF で終わる行に、
    /// テキストの末尾は最後の行に含める。範囲外のオフセットはテキストの末尾に丸める。
    #[must_use]
    pub fn line_of_offset(&self, offset: usize) -> u32 {
        let offset = offset.min(self.text_len);
        // line_starts[0] == 0 <= offset なので、partition_point は 1 以上になる。
        saturating_u32(self.line_starts.partition_point(|&start| start <= offset))
    }

    /// 行 `line` の中身（LF を含まない）を `text` から切り出す。
    ///
    /// 前提: `text` はこの索引を作ったテキスト。
    #[must_use]
    pub fn line_text<'t>(&self, text: &'t [u16], line: u32) -> &'t [u16] {
        debug_assert_eq!(
            text.len(),
            self.text_len,
            "索引を作ったテキストと長さが違う"
        );
        let range = self.line_range(line);
        text.get(range).unwrap_or_default()
    }

    /// 全行の中身（LF を含まない）を先頭から順に返す。差分の入力（`&[&[u16]]`）を作るのに使う。
    ///
    /// 前提: `text` はこの索引を作ったテキスト。
    pub fn lines<'t>(&self, text: &'t [u16]) -> impl ExactSizeIterator<Item = &'t [u16]> {
        debug_assert_eq!(
            text.len(),
            self.text_len,
            "索引を作ったテキストと長さが違う"
        );
        (0..self.line_starts.len()).map(move |slot| {
            let start = self.line_starts[slot];
            let end = self
                .line_starts
                .get(slot + 1)
                .map_or(self.text_len, |next_start| next_start - 1);
            text.get(start..end).unwrap_or_default()
        })
    }

    /// オフセットを（行, 列）にする。列は 1 始まりの UTF-16 の列。
    #[must_use]
    pub fn position_of_offset(&self, offset: usize) -> Position {
        let offset = offset.min(self.text_len);
        let line = self.line_of_offset(offset);
        Position {
            line,
            column: saturating_u32(offset - self.line_start(line)) + 1,
        }
    }

    /// （行, 列）をオフセットにする。Monaco の `validatePosition` と同じく、範囲外の行は先頭か
    /// 最後の行に、範囲外の列はその行の先頭か末尾に丸める。
    #[must_use]
    pub fn offset_of_position(&self, position: Position) -> usize {
        if position.line < 1 {
            return 0;
        }
        if position.line > self.line_count() {
            return self.text_len;
        }
        let line = position.line;
        let column = position.column.clamp(1, self.line_len(line) + 1);
        self.line_start(line) + (column - 1) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// 行の区切りを LF だけとした素朴な分割。索引の結果と突き合わせる。
    fn naive_lines(text: &[u16]) -> Vec<Vec<u16>> {
        text.split(|&unit| unit == LF)
            .map(<[u16]>::to_vec)
            .collect()
    }

    const HIGH: u16 = 0xD83D;
    const LOW: u16 = 0xDE00;

    #[test]
    fn counts_each_kind_of_eol() {
        let counts = count_eols(&utf16("a\r\nb\nc\rd\r\r\n\n"));
        assert_eq!(
            counts,
            EolCounts {
                lf: 2,
                crlf: 2,
                cr: 2
            }
        );
        assert_eq!(counts.total(), 6);
        assert_eq!(count_eols(&[]), EolCounts::default());
        assert_eq!(count_eols(&[CR]).cr, 1);
    }

    /// 多い方の判定を、Monaco の `setValue` の後の `getEOL()`（tests/fixtures/diff/eol.json）と突き合わせる。
    /// 改行のないテキストでは Monaco はモデルの既定（LF）を返すが、こちらは設定を変えないので `None`。
    #[test]
    fn the_majority_eol_matches_monaco() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/diff/eol.json");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{} を読めない: {e}", path.display()));
        let fixture: serde_json::Value = serde_json::from_str(&text).expect("JSON でない");
        let cases = fixture["cases"].as_array().expect("cases がない");
        assert!(!cases.is_empty(), "ケースがない");
        for case in cases {
            let name = &case["name"];
            // 文字列か、UTF-16 のコードユニットの配列（孤立サロゲートを含むとき）。
            let units: Vec<u16> = match &case["text"] {
                serde_json::Value::String(text) => utf16(text),
                serde_json::Value::Array(units) => units
                    .iter()
                    .map(|unit| {
                        u16::try_from(unit.as_u64().expect("コードユニットが数でない"))
                            .expect("コードユニットが 16 ビットを超える")
                    })
                    .collect(),
                other => panic!("{name}: text の形が違う: {other}"),
            };
            let counts = count_eols(&units);
            let monaco = match case["eol"].as_str() {
                Some("\n") => Eol::Lf,
                Some("\r\n") => Eol::Crlf,
                other => panic!("{name}: eol の値が違う: {other:?}"),
            };
            if counts.total() == 0 {
                assert_eq!(counts.majority(), None, "{name}");
                assert_eq!(monaco, Eol::Lf, "{name}: 改行のないときの Monaco の既定");
            } else {
                assert_eq!(counts.majority(), Some(monaco), "{name}");
            }
        }
    }

    #[test]
    fn counts_eols_around_lone_surrogates() {
        let text = [HIGH, CR, LOW, CR, LF, LOW, LF, HIGH];
        assert_eq!(
            count_eols(&text),
            EolCounts {
                lf: 1,
                crlf: 1,
                cr: 1
            }
        );
    }

    #[test]
    fn normalizes_crlf_and_cr_to_lf() {
        let cases = [
            ("", ""),
            ("abc", "abc"),
            ("a\r\nb", "a\nb"),
            ("a\rb", "a\nb"),
            ("a\r\r\nb", "a\n\nb"),
            ("\r\n\r\n", "\n\n"),
            ("\r", "\n"),
            ("a\n\rb", "a\n\nb"),
            ("日本語\r\n😀\r", "日本語\n😀\n"),
        ];
        for (input, expected) in cases {
            let source = utf16(input);
            assert_eq!(
                normalize_eol(&source).as_ref(),
                utf16(expected).as_slice(),
                "{input:?}"
            );

            let mut in_place = source;
            let changed = normalize_eol_in_place(&mut in_place);
            assert_eq!(in_place, utf16(expected), "{input:?}");
            assert_eq!(changed, input.contains('\r'), "{input:?}");
        }
    }

    #[test]
    fn normalization_borrows_when_there_is_no_cr() {
        let text = utf16("a\nb");
        assert!(matches!(normalize_eol(&text), Cow::Borrowed(_)));
        assert!(!contains_cr(&text));
        assert!(contains_cr(&utf16("a\rb")));
    }

    #[test]
    fn normalization_keeps_lone_surrogates() {
        let text = [HIGH, CR, LF, LOW, CR, HIGH, LOW];
        let expected = [HIGH, LF, LOW, LF, HIGH, LOW];
        assert_eq!(normalize_eol(&text).as_ref(), &expected);
        let mut in_place = text.to_vec();
        assert!(normalize_eol_in_place(&mut in_place));
        assert_eq!(in_place, expected);
    }

    #[test]
    fn applies_crlf_for_copy() {
        let text = utf16("a\nb\n\nc");
        assert_eq!(
            apply_eol(&text, Eol::Crlf).as_ref(),
            utf16("a\r\nb\r\n\r\nc").as_slice()
        );
        assert!(matches!(apply_eol(&text, Eol::Lf), Cow::Borrowed(_)));
        assert!(matches!(
            apply_eol(&utf16("abc"), Eol::Crlf),
            Cow::Borrowed(_)
        ));
        // すでに CR が前にある LF は変えない。
        assert_eq!(
            apply_eol(&utf16("a\r\nb"), Eol::Crlf).as_ref(),
            utf16("a\r\nb").as_slice()
        );
        // 孤立サロゲートの後ろの LF も変換する。
        assert_eq!(
            apply_eol(&[HIGH, LF, LOW], Eol::Crlf).as_ref(),
            &[HIGH, CR, LF, LOW]
        );
    }

    #[test]
    fn normalize_then_apply_round_trips_crlf_text() {
        let original = utf16("一\r\n二\r\n\r\n三");
        let normalized = normalize_eol(&original);
        assert_eq!(
            apply_eol(&normalized, Eol::Crlf).as_ref(),
            original.as_slice()
        );
    }

    #[test]
    fn js_trim_matches_ecmascript_whitespace() {
        let text = utf16("\u{FEFF}\u{3000}\t a b \u{00A0}\u{2028}");
        assert_eq!(js_trim(&text), utf16("a b").as_slice());
        // U+0085 は JS の trim では除かない（Rust の trim とは逆）。
        let nel = utf16("\u{0085}x\u{0085}");
        assert_eq!(js_trim(&nel), nel.as_slice());
        let empty: &[u16] = &[];
        assert_eq!(js_trim(&utf16(" \t ")), empty);
        assert_eq!(js_trim(&[]), empty);
        // 孤立サロゲートは空白ではない。
        assert_eq!(js_trim(&[0x20, HIGH, 0x20]), &[HIGH]);
    }

    #[test]
    fn empty_text_has_one_empty_line() {
        let index = LineIndex::new(&[]);
        assert_eq!(index.line_count(), 1);
        assert_eq!(index.line_range(1), 0..0);
        assert_eq!(index.line_range_with_eol(1), 0..0);
        assert_eq!(index.line_of_offset(0), 1);
        assert_eq!(index.line_len(1), 0);
        let empty: &[u16] = &[];
        assert_eq!(index.lines(&[]).collect::<Vec<_>>(), vec![empty]);
    }

    #[test]
    fn trailing_lf_makes_an_empty_last_line() {
        let text = utf16("ab\n");
        let index = LineIndex::new(&text);
        assert_eq!(index.line_count(), 2);
        assert_eq!(index.line_range(1), 0..2);
        assert_eq!(index.line_range_with_eol(1), 0..3);
        assert_eq!(index.line_range(2), 3..3);
        assert_eq!(index.line_range_with_eol(2), 3..3);
        // LF の位置はその LF で終わる行、LF の直後は次の行。
        assert_eq!(index.line_of_offset(2), 1);
        assert_eq!(index.line_of_offset(3), 2);
        assert_eq!(index.line_of_offset(99), 2);
    }

    #[test]
    fn index_matches_naive_split() {
        let samples = [
            "",
            "\n",
            "\n\n",
            "a",
            "a\nb",
            "a\n\nb\n",
            "日本語\n😀🎉\n\u{2028}x\u{2029}\u{0085}\n",
        ];
        for sample in samples {
            let text = utf16(sample);
            let index = LineIndex::new(&text);
            let expected = naive_lines(&text);
            assert_eq!(index.line_count() as usize, expected.len(), "{sample:?}");
            let actual: Vec<Vec<u16>> = index.lines(&text).map(<[u16]>::to_vec).collect();
            assert_eq!(actual, expected, "{sample:?}");
            for line in 1..=index.line_count() {
                assert_eq!(
                    index.line_text(&text, line),
                    expected[line as usize - 1].as_slice(),
                    "{sample:?} line {line}"
                );
            }
        }
    }

    #[test]
    fn does_not_split_on_unicode_line_separators() {
        let text = utf16("a\u{2028}b\u{2029}c\u{0085}d");
        assert_eq!(LineIndex::new(&text).line_count(), 1);
    }

    #[test]
    fn offsets_and_positions_round_trip() {
        let text = utf16("ab\n😀c\n\nx");
        let index = LineIndex::new(&text);
        for offset in 0..=text.len() {
            let position = index.position_of_offset(offset);
            assert_eq!(index.offset_of_position(position), offset, "{offset}");
            assert_eq!(index.line_of_offset(offset), position.line, "{offset}");
        }
        // 絵文字は 2 単位なので、"c" は 3 列目。
        assert_eq!(index.position_of_offset(5), Position { line: 2, column: 3 });
    }

    #[test]
    fn positions_inside_a_surrogate_pair_are_representable() {
        // Monaco はサロゲートペアの途中で範囲を切ることがあるので、その位置も表せる。
        let text = [0x61, HIGH, LOW, LF, LOW];
        let index = LineIndex::new(&text);
        assert_eq!(index.position_of_offset(2), Position { line: 1, column: 3 });
        assert_eq!(index.offset_of_position(Position { line: 1, column: 3 }), 2);
        assert_eq!(index.line_text(&text, 2), &[LOW]);
        assert_eq!(index.line_len(1), 3);
    }

    #[test]
    fn offset_of_position_clamps_like_validate_position() {
        let text = utf16("abc\nde");
        let index = LineIndex::new(&text);
        assert_eq!(index.offset_of_position(Position { line: 0, column: 5 }), 0);
        assert_eq!(index.offset_of_position(Position { line: 9, column: 1 }), 6);
        assert_eq!(index.offset_of_position(Position { line: 1, column: 0 }), 0);
        assert_eq!(
            index.offset_of_position(Position {
                line: 1,
                column: 99
            }),
            3
        );
        assert_eq!(index.offset_of_position(Position { line: 2, column: 3 }), 6);
    }

    #[test]
    #[cfg(not(debug_assertions))]
    fn out_of_range_lines_clamp_in_release() {
        let index = LineIndex::new(&utf16("a\nb"));
        assert_eq!(index.line_range(0), 0..1);
        assert_eq!(index.line_range(9), 2..3);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "範囲外")]
    fn out_of_range_lines_panic_in_debug() {
        let index = LineIndex::new(&utf16("a\nb"));
        let _ = index.line_range(3);
    }
}
