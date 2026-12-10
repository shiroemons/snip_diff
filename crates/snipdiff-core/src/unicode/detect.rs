//! 不可視・紛らわしい文字の検出。Monaco 0.54 の `UnicodeTextModelHighlighter.computeUnicodeHighlights` と
//! `CodePointHighlighter`（vs/editor/common/services/unicodeTextModelHighlighter.js）の移植。
//!
//! 現行のエディタ（`DocumentUnicodeHighlighter`）と同じく、文書の全体を調べる。

use std::char::decode_utf16;
use std::ops::Range;

use crate::diff::Position;
use crate::session::UnicodeHighlight;
use crate::text::{LineIndex, saturating_u32};

use super::lookup::{InvisibleTable, is_ambiguous};
use super::word::word_at;

/// 強調の件数の上限（Monaco の `MAX_RESULT_LENGTH`）。これを超える 1 件を見つけたら探すのをやめ、
/// [`UnicodeHighlights::has_more`] を立てる。
pub const MAX_HIGHLIGHTS: usize = 1000;

/// U+FEFF。テキストの先頭にあるものは BOM で、Monaco はモデルを作るときに取り除く（tools/diff-oracle の
/// eol.json と highlights.json で確かめた。2 つ目以降と行の途中のものは残す）。
pub const BOM: u16 = 0xFEFF;

/// 強調の種類（Monaco の `SimpleHighlightReason`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HighlightKind {
    Invisible,
    Ambiguous,
    /// ASCII 以外の文字（設定の `nonBasicASCII`）。この設定がオンのときは、不可視・紛らわしい文字もこの種類になる。
    NonBasicAscii,
}

/// 強調する範囲。1 行の中に収まる。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HighlightRange {
    /// 行番号（1 始まり）。
    pub line: u32,
    /// 開始の列（1 始まりの UTF-16 の列）。
    pub start_column: u32,
    /// 終わりの列（含まない）。
    pub end_column: u32,
    pub kind: HighlightKind,
    /// 判定に使った文字（範囲の先頭の符号位置。孤立サロゲートならその単位の値）。説明（[`super::describe_highlight`]）を引く。
    pub code_point: u32,
}

impl HighlightRange {
    /// テキストの中のオフセットの範囲（UTF-16。`NSRange` にする前に使う）。行と列は `index` の範囲に丸める。
    #[must_use]
    pub fn offsets(&self, index: &LineIndex) -> Range<usize> {
        let at = |column| {
            index.offset_of_position(Position {
                line: self.line,
                column,
            })
        };
        at(self.start_column)..at(self.end_column)
    }
}

/// 検出の結果（Monaco の `IUnicodeHighlightsResult`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnicodeHighlights {
    /// 強調する範囲。行・列の順。Monaco と同じく、BMP の外の文字（サロゲートペア）は同じ範囲が 2 回入ることがある
    /// （上位と下位のサロゲートのそれぞれで見つけ、どちらも文字の全体に広げるため。行末の文字は 1 回）。
    pub ranges: Vec<HighlightRange>,
    /// 上限（[`MAX_HIGHLIGHTS`]）を超えて探すのをやめた。Monaco はこのとき範囲を 1 つも描かず、多すぎることを
    /// 知らせる帯を出す。
    pub has_more: bool,
    /// 種類ごとの件数。上限を超えた 1 件と、コメント・文字列の中で隠した範囲も数える（Monaco と同じ。帯の文言を
    /// 選ぶのに使う）。
    pub ambiguous_count: u32,
    pub invisible_count: u32,
    pub non_basic_ascii_count: u32,
}

/// 強調する範囲がどの種類のトークンの中にあるかを、呼び出し側に尋ねるときの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Comment,
    String,
}

/// テキストの不可視・紛らわしい文字を探す。
///
/// - `text` は LF に正規化したテキスト、`index` はその行の索引。
/// - `in_token(range, kind)` は、範囲が `kind` のトークンの中にあるかを答える。`include_comments`（または
///   `include_strings`）が偽のときだけ呼び、真を返した範囲を結果から除く。Monaco の判定（viewModelDecoration.js の
///   `testTokensInRange`）は、範囲の行で、開始の列のトークンから、終わりの列（含まない）ちょうどで始まるトークン
///   までのすべてが `kind` であること。Plain Text はトークンがないので、常に偽を返す。
#[must_use]
pub fn compute_highlights(
    text: &[u16],
    index: &LineIndex,
    options: UnicodeHighlight,
    in_token: impl FnMut(&HighlightRange, TokenKind) -> bool,
) -> UnicodeHighlights {
    compute(text, index, options, InvisibleTable::MonacoAndUcd, in_token)
}

pub(super) fn compute(
    text: &[u16],
    index: &LineIndex,
    options: UnicodeHighlight,
    table: InvisibleTable,
    mut in_token: impl FnMut(&HighlightRange, TokenKind) -> bool,
) -> UnicodeHighlights {
    let mut result = UnicodeHighlights::default();
    // 3 つともオフなら Monaco は検出を動かさない（unicodeHighlighter.js の _updateHighlighter）。
    if !options.non_basic_ascii && !options.invisible_characters && !options.ambiguous_characters {
        return result;
    }
    let highlighter = Highlighter { options, table };
    'lines: for line in 1..=index.line_count() {
        let content = index.line_text(text, line);
        // 1 行目は BOM の後ろを Monaco の行として調べる（単語の判定の窓の位置も Monaco と同じにするため）。
        let (content, column_base) = match content.strip_prefix(&[BOM]) {
            Some(rest) if line == 1 => (rest, 2),
            _ => (content, 1),
        };
        // Monaco は候補の文字の正規表現（u フラグなし）で、UTF-16 の単位を 1 つずつ照合する。
        for (matched_at, &unit) in content.iter().enumerate() {
            if !highlighter.is_candidate_unit(unit) {
                continue;
            }
            // 範囲を文字の全体に広げる。終わりの側の条件（`endIndex + 1 < lineLength`）は Monaco のままにする。
            // 行末の文字の上位サロゲートは広げないので、その範囲は孤立した上位サロゲートとして判定される。
            let mut start = matched_at;
            let mut end = matched_at + 1;
            if start > 0 && is_high_surrogate(content[start - 1]) {
                start -= 1;
            }
            if end + 1 < content.len() && is_high_surrogate(content[end - 1]) {
                end += 1;
            }
            let matched = &content[start..end];
            let code_point = first_code_point(matched);
            let Some(kind) = highlighter.classify(code_point, matched, content, start) else {
                continue;
            };
            match kind {
                HighlightKind::Ambiguous => result.ambiguous_count += 1,
                HighlightKind::Invisible => result.invisible_count += 1,
                HighlightKind::NonBasicAscii => result.non_basic_ascii_count += 1,
            }
            if result.ranges.len() >= MAX_HIGHLIGHTS {
                result.has_more = true;
                break 'lines;
            }
            result.ranges.push(HighlightRange {
                line,
                start_column: saturating_u32(start) + column_base,
                end_column: saturating_u32(end) + column_base,
                kind,
                code_point,
            });
        }
    }
    // Monaco はコメント・文字列の中の範囲も数えてから、描くときに隠す（hideInCommentTokens・hideInStringTokens）。
    if !options.include_comments || !options.include_strings {
        result.ranges.retain(|range| {
            let hidden_in_comment =
                !options.include_comments && in_token(range, TokenKind::Comment);
            let hidden_in_string = !options.include_strings && in_token(range, TokenKind::String);
            !hidden_in_comment && !hidden_in_string
        });
    }
    result
}

/// Monaco の `CodePointHighlighter`。許可する文字（`allowedCharacters`）は SnipDiff に設定がないので持たない。
struct Highlighter {
    options: UnicodeHighlight,
    table: InvisibleTable,
}

impl Highlighter {
    /// 単位が候補の文字の正規表現に一致するか（`getCandidateCodePoints`）。
    ///
    /// Monaco の正規表現は BMP の外の候補をサロゲートの単位に分けて入れるので、候補の文字のサロゲートだけが一致する。
    /// ここではサロゲートをすべて一致させる。候補でない文字のサロゲートに一致しても、範囲の文字が候補でないので
    /// `classify` が何も返さず、候補の文字のサロゲートは Monaco でも一致するので、結果は変わらない。
    fn is_candidate_unit(&self, unit: u16) -> bool {
        if self.options.non_basic_ascii {
            return !is_basic_ascii(u32::from(unit));
        }
        if is_surrogate(unit) {
            return true;
        }
        let code_point = u32::from(unit);
        (self.options.invisible_characters
            && !is_allowed_invisible(&[unit])
            && self.table.contains(code_point))
            || (self.options.ambiguous_characters && is_ambiguous(code_point))
    }

    /// 範囲の文字を強調するか（`shouldHighlightNonBasicASCII`）。`line` は行の中身、`start` は範囲の開始の位置。
    fn classify(
        &self,
        code_point: u32,
        matched: &[u16],
        line: &[u16],
        start: usize,
    ) -> Option<HighlightKind> {
        if self.options.non_basic_ascii {
            return Some(HighlightKind::NonBasicAscii);
        }
        let invisible = self.options.invisible_characters
            && !is_allowed_invisible(matched)
            && self.table.contains(code_point);
        let ambiguous = self.options.ambiguous_characters && is_ambiguous(code_point);
        // 単語の判定は強調を取り消すことしかしないので、どちらでもなければ単語を探さない（長い行で重いため）。
        if !invisible && !ambiguous {
            return None;
        }
        // 文字を含む単語に ASCII がなく、紛らわしくも不可視でもない ASCII 以外の文字（漢字・仮名など）があれば、
        // 強調しない。日本語の文中の全角の記号を強調しないのはこのため。単語の判定の表は設定によらない。
        if let Some(word) = word_at(line, start + 1).filter(|word| word.end > start) {
            let mut has_basic_ascii = false;
            let mut has_plain_non_ascii = false;
            for code_point in code_points(&line[word]) {
                let basic = is_basic_ascii(code_point);
                has_basic_ascii |= basic;
                if !basic && !is_ambiguous(code_point) && !self.table.contains(code_point) {
                    has_plain_non_ascii = true;
                }
            }
            if !has_basic_ascii && has_plain_non_ascii {
                return None;
            }
        }
        if invisible {
            Some(HighlightKind::Invisible)
        } else {
            Some(HighlightKind::Ambiguous)
        }
    }
}

/// 空白・LF・タブは不可視文字として強調しない（`isAllowedInvisibleCharacter`）。
fn is_allowed_invisible(matched: &[u16]) -> bool {
    matches!(matched, [0x0020 | 0x000A | 0x0009])
}

/// Monaco の `isBasicASCII`（`/^[\t\n\r\x20-\x7E]*$/`）を 1 文字に当てたもの。
fn is_basic_ascii(code_point: u32) -> bool {
    matches!(code_point, 0x09 | 0x0A | 0x0D | 0x20..=0x7E)
}

fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_surrogate(unit: u16) -> bool {
    (0xD800..=0xDFFF).contains(&unit)
}

/// JS の `codePointAt(0)`。孤立サロゲートはその単位の値。
fn first_code_point(units: &[u16]) -> u32 {
    code_points(units).next().unwrap_or_default()
}

/// JS の文字列の反復と同じく、符号位置を順に返す。孤立サロゲートは 1 単位で返す。
fn code_points(units: &[u16]) -> impl Iterator<Item = u32> {
    decode_utf16(units.iter().copied()).map(|decoded| {
        decoded.map_or_else(|error| u32::from(error.unpaired_surrogate()), u32::from)
    })
}
