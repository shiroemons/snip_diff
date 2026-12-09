// 移植元: monaco-editor 0.54.0 の
//   esm/vs/editor/common/diff/defaultLinesDiffComputer/linesSliceCharSequence.js
// Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.

//! 行の範囲を、改行を挟んだ 1 本の文字（UTF-16 のコードユニット）の列として見る。
//! Monaco の `LinesSliceCharSequence`。

use super::js;
use super::sequence::{OffsetRange, Sequence};
use super::types::{Position, Range};

const LINE_FEED: u16 = 0x0A;
const CARRIAGE_RETURN: u16 = 0x0D;

pub(crate) struct LinesSliceCharSequence {
    start_line_number: u32,
    elements: Vec<u16>,
    /// 各行の最初の要素の位置（先頭の行は 0）。行の間に入れた改行の直後の位置。
    first_element_offset_by_line_idx: Vec<isize>,
    /// 先頭の行の、範囲の始まりより前の文字数（2 行目以降は 0）。
    line_start_offsets: Vec<isize>,
    /// 空白を無視するときに、行頭から除いた空白の文字数。
    trimmed_ws_lengths_by_line_idx: Vec<isize>,
}

/// 位置を行と列に直すとき、行頭ちょうどの位置を除いた空白の前と後のどちらに置くか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Preference {
    Left,
    Right,
}

impl LinesSliceCharSequence {
    /// `range` の行と列は 1 始まりで、`lines` の中にあること（Monaco の `toRangeMapping2` が作る範囲）。
    pub(crate) fn new(lines: &[&[u16]], range: Range, consider_whitespace_changes: bool) -> Self {
        let mut elements = Vec::new();
        let mut first_element_offset_by_line_idx = vec![0];
        let mut line_start_offsets = Vec::new();
        let mut trimmed_ws_lengths_by_line_idx = Vec::new();

        for line_number in range.start.line..=range.end.line {
            let mut line: &[u16] = line_at(lines, line_number);
            let mut line_start_offset = 0;
            if line_number == range.start.line && range.start.column > 1 {
                line_start_offset = range.start.column as usize - 1;
                line = line.get(line_start_offset..).unwrap_or_default();
            }
            line_start_offsets.push(js::signed(line_start_offset));

            let mut trimmed_ws_length = 0;
            if !consider_whitespace_changes {
                let trimmed_start_line = js::trim_start(line);
                trimmed_ws_length = line.len().strict_sub(trimmed_start_line.len());
                line = js::trim_end(trimmed_start_line);
            }
            trimmed_ws_lengths_by_line_idx.push(js::signed(trimmed_ws_length));

            let line_length = if line_number == range.end.line {
                // 負になりうる（範囲の終わりが除いた空白の中にあるとき）。そのときは何も足さない。
                let skipped =
                    i64::try_from(line_start_offset + trimmed_ws_length).unwrap_or(i64::MAX);
                let available = i64::from(range.end.column) - 1 - skipped;
                usize::try_from(available).unwrap_or(0).min(line.len())
            } else {
                line.len()
            };
            elements.extend_from_slice(&line[..line_length]);
            if line_number < range.end.line {
                elements.push(LINE_FEED);
                first_element_offset_by_line_idx.push(js::signed(elements.len()));
            }
        }

        Self {
            start_line_number: range.start.line,
            elements,
            first_element_offset_by_line_idx,
            line_start_offsets,
            trimmed_ws_lengths_by_line_idx,
        }
    }

    /// 範囲の文字。Monaco の `getText` は文字列を作るが、ここでは要素の列をそのまま返す。
    pub(crate) fn text(&self, range: OffsetRange) -> &[u16] {
        let len = self.elements.len();
        let start = usize::try_from(range.start).unwrap_or(0).min(len);
        let end = usize::try_from(range.end_exclusive)
            .unwrap_or(0)
            .clamp(start, len);
        &self.elements[start..end]
    }

    fn translate_offset(&self, offset: isize, preference: Preference) -> Position {
        // offset 以下で最後の行頭（findLastIdxMonotonous）。offset は 0 以上なので必ず見つかる。
        let i = self
            .first_element_offset_by_line_idx
            .partition_point(|&start| start <= offset)
            .saturating_sub(1);
        let line_offset = offset - self.first_element_offset_by_line_idx[i];
        let trimmed = if line_offset == 0 && preference == Preference::Left {
            0
        } else {
            self.trimmed_ws_lengths_by_line_idx[i]
        };
        Position {
            line: self.start_line_number + js::to_u32(js::signed(i)),
            column: js::to_u32(1 + self.line_start_offsets[i] + line_offset + trimmed),
        }
    }

    /// 列の範囲を文書の範囲に直す。
    pub(crate) fn translate_range(&self, range: OffsetRange) -> Range {
        let pos1 = self.translate_offset(range.start, Preference::Right);
        let pos2 = self.translate_offset(range.end_exclusive, Preference::Left);
        if pos2 < pos1 {
            return Range {
                start: pos2,
                end: pos2,
            };
        }
        Range {
            start: pos1,
            end: pos2,
        }
    }

    /// `offset` の文字を含む単語（英数字の連続）。Monaco の `findWordContaining`。
    pub(crate) fn find_word_containing(&self, offset: isize) -> Option<OffsetRange> {
        let offset = usize::try_from(offset).ok()?;
        if !is_word_char(*self.elements.get(offset)?) {
            return None;
        }
        let mut start = offset;
        while start > 0 && is_word_char(self.elements[start - 1]) {
            start -= 1;
        }
        let mut end = offset;
        while end < self.elements.len() && is_word_char(self.elements[end]) {
            end += 1;
        }
        Some(OffsetRange::new(js::signed(start), js::signed(end)))
    }

    /// `offset` の文字を含む部分語（fooBar なら foo と Bar）。Monaco の `findSubWordContaining`。
    pub(crate) fn find_sub_word_containing(&self, offset: isize) -> Option<OffsetRange> {
        let offset = usize::try_from(offset).ok()?;
        if !is_word_char(*self.elements.get(offset)?) {
            return None;
        }
        let mut start = offset;
        // 移植元のとおり、大文字かどうかは 1 つ前ではなく今の位置の文字で見る。
        while start > 0
            && is_word_char(self.elements[start - 1])
            && !is_upper_case(self.elements[start])
        {
            start -= 1;
        }
        let mut end = offset;
        while end < self.elements.len()
            && is_word_char(self.elements[end])
            && !is_upper_case(self.elements[end])
        {
            end += 1;
        }
        Some(OffsetRange::new(js::signed(start), js::signed(end)))
    }

    /// 範囲がまたぐ行の数（終わりの行番号 - 始まりの行番号）。
    pub(crate) fn count_lines_in(&self, range: OffsetRange) -> isize {
        let end = self
            .translate_offset(range.end_exclusive, Preference::Right)
            .line;
        let start = self.translate_offset(range.start, Preference::Right).line;
        isize::try_from(i64::from(end) - i64::from(start)).unwrap_or(0)
    }

    /// 範囲を、含まれる行の全体に広げる。Monaco の `extendToFullLines`。
    pub(crate) fn extend_to_full_lines(&self, range: OffsetRange) -> OffsetRange {
        let starts = &self.first_element_offset_by_line_idx;
        // findLastMonotonous(x <= range.start) ?? 0
        let start_idx = starts.partition_point(|&x| x <= range.start);
        let start = if start_idx == 0 {
            0
        } else {
            starts[start_idx - 1]
        };
        // findFirstMonotonous(range.endExclusive <= x) ?? elements.length
        let end_idx = starts.partition_point(|&x| x < range.end_exclusive);
        let end = starts
            .get(end_idx)
            .copied()
            .unwrap_or_else(|| js::signed(self.elements.len()));
        OffsetRange::new(start, end)
    }
}

impl Sequence for LinesSliceCharSequence {
    fn len(&self) -> usize {
        self.elements.len()
    }

    fn element(&self, offset: isize) -> Option<u32> {
        usize::try_from(offset)
            .ok()
            .and_then(|i| self.elements.get(i))
            .map(|&unit| u32::from(unit))
    }

    fn boundary_score(&self, length: isize) -> i32 {
        //   a   b   c   ,           d   e   f
        // 11  0   0   12  15  6   13  0   0   11
        // 列の端は End（Monaco の -1）。端の判定の後で範囲の外を読んだとき（Monaco の undefined）は Other になる。
        let unit_at = |offset: isize| {
            usize::try_from(offset)
                .ok()
                .and_then(|i| self.elements.get(i))
                .copied()
        };
        let prev_category = if length > 0 {
            category(unit_at(length - 1))
        } else {
            Category::End
        };
        let next_category = if length < self.signed_len() {
            category(unit_at(length))
        } else {
            Category::End
        };

        if prev_category == Category::LineBreakCr && next_category == Category::LineBreakLf {
            // \r と \n の間では区切らない。
            return 0;
        }
        if prev_category == Category::LineBreakLf {
            // 変更の前に改行がある位置を好む。
            return 150;
        }
        let mut score = 0;
        if prev_category != next_category {
            score += 10;
            if prev_category == Category::WordLower && next_category == Category::WordUpper {
                score += 1;
            }
        }
        score + prev_category.score() + next_category.score()
    }

    fn is_strongly_equal(&self, offset1: isize, offset2: isize) -> bool {
        self.element(offset1) == self.element(offset2)
    }
}

/// 1 始まりの行番号の行。範囲の外は空の行として扱う（toRangeMapping2 は範囲の中しか渡さない）。
fn line_at<'a>(lines: &[&'a [u16]], line_number: u32) -> &'a [u16] {
    (line_number as usize)
        .checked_sub(1)
        .and_then(|i| lines.get(i))
        .copied()
        .unwrap_or_default()
}

const fn is_word_char(unit: u16) -> bool {
    matches!(unit, 0x61..=0x7A | 0x41..=0x5A | 0x30..=0x39)
}

const fn is_upper_case(unit: u16) -> bool {
    matches!(unit, 0x41..=0x5A)
}

/// Monaco の `CharBoundaryCategory`。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    WordLower,
    WordUpper,
    WordNumber,
    End,
    Other,
    Separator,
    Space,
    LineBreakCr,
    LineBreakLf,
}

impl Category {
    const fn score(self) -> i32 {
        match self {
            Self::WordLower | Self::WordUpper | Self::WordNumber => 0,
            Self::End | Self::LineBreakCr | Self::LineBreakLf => 10,
            Self::Other => 2,
            Self::Separator => 30,
            Self::Space => 3,
        }
    }
}

/// Monaco の `getCategory`。`None` は範囲の外を読んだ値（JS の `undefined`）で、どの比較にも当たらず Other になる。
const fn category(unit: Option<u16>) -> Category {
    match unit {
        Some(LINE_FEED) => Category::LineBreakLf,
        Some(CARRIAGE_RETURN) => Category::LineBreakCr,
        // Monaco の isSpace はスペースとタブだけ。
        Some(0x20 | 0x09) => Category::Space,
        Some(0x61..=0x7A) => Category::WordLower,
        Some(0x41..=0x5A) => Category::WordUpper,
        Some(0x30..=0x39) => Category::WordNumber,
        // カンマとセミコロン。
        Some(0x2C | 0x3B) => Category::Separator,
        Some(_) | None => Category::Other,
    }
}
