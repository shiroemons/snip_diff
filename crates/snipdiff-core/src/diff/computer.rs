// 移植元: monaco-editor 0.54.0 の
//   esm/vs/editor/common/diff/defaultLinesDiffComputer/defaultLinesDiffComputer.js
//   esm/vs/editor/common/diff/rangeMapping.js（lineRangeMappingFromRangeMappings、getLineRangeMapping、
//   LineRangeMapping.toRangeMapping2、normalizePosition）
// Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.

//! 行の対応づけから文字単位の精緻化までをまとめる。Monaco の `DefaultLinesDiffComputer.computeDiff`。
//! 移動の検出（`computeMoves`）は現行の差分エディタが使っていないので移植しない（設計書 3 章）。

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use super::heuristics::{
    extend_diffs_to_entire_word_if_appropriate, optimize_sequence_diffs, remove_short_matches,
    remove_very_short_matching_lines_between_diffs,
    remove_very_short_matching_text_between_long_diffs,
};
use super::line_sequence::LineSequence;
use super::sequence::{OffsetRange, Sequence as _, SequenceDiff};
use super::slice_sequence::LinesSliceCharSequence;
use super::timeout::Deadline;
use super::types::{
    DetailedLineRangeMapping, DiffOptions, LineRange, LinesDiff, Position, Range, RangeMapping,
};
use super::{dynamic_programming, fdlibm, js, myers};

/// 行の対応づけを DP にする、左右の行数の合計の上限（未満なら DP、以上なら Myers）。
const LINE_DP_LIMIT: usize = 1700;
/// 文字の精緻化を DP にする、左右の文字数の合計の上限。
const CHAR_DP_LIMIT: usize = 500;

/// 差分を求める。`original`・`modified` は 1 行以上あること（呼び出し側で空の配列を 1 つの空の行にする）。
pub(crate) fn compute_diff<'a>(
    original: &'a [&'a [u16]],
    modified: &'a [&'a [u16]],
    options: &DiffOptions,
    deadline: &Deadline<'_>,
) -> LinesDiff {
    if original.len() <= 1 && original == modified {
        return LinesDiff::default();
    }
    if (original.len() == 1 && original[0].is_empty())
        || (modified.len() == 1 && modified[0].is_empty())
    {
        // 片方が空なら、全体を 1 つの置換にする。
        return LinesDiff {
            changes: vec![DetailedLineRangeMapping {
                original: LineRange::new(1, line_count(original) + 1),
                modified: LineRange::new(1, line_count(modified) + 1),
                inner_changes: Some(vec![RangeMapping {
                    original: whole_range(original),
                    modified: whole_range(modified),
                }]),
            }],
            hit_timeout: false,
        };
    }

    let consider_whitespace_changes = !options.ignore_trim_whitespace;

    // 前後の空白を除いた行の内容ごとに番号を振る（Monaco の perfectHashes）。番号は等しいかの比較にだけ使う。
    let mut perfect_hashes: HashMap<&[u16], u32, BuildHasherDefault<LineHasher>> =
        HashMap::default();
    let mut hashes = |lines: &'a [&'a [u16]]| -> Vec<u32> {
        lines
            .iter()
            .map(|line| {
                let next = u32::try_from(perfect_hashes.len()).unwrap_or(u32::MAX);
                *perfect_hashes.entry(js::trim(line)).or_insert(next)
            })
            .collect()
    };
    let original_hashes = hashes(original);
    let modified_hashes = hashes(modified);
    let sequence1 = LineSequence::new(original_hashes, original);
    let sequence2 = LineSequence::new(modified_hashes, modified);

    let line_alignment_result = if sequence1.len() + sequence2.len() < LINE_DP_LIMIT {
        // 小さいファイルには改良したアルゴリズムを使う（移植元のコメント）。
        // 空白を含めて同じ行は長いほど高く、空の行は低く、空白だけ違う行はその間にする。
        // スコアは右の行の長さだけで決まるので、対数は行ごとに 1 回だけ計算しておく（値は Monaco と同じ）。
        let equal_scores: Vec<f64> = modified
            .iter()
            .map(|line| {
                if line.is_empty() {
                    0.1
                } else {
                    1.0 + fdlibm::log(1.0 + js::number(line.len()))
                }
            })
            .collect();
        dynamic_programming::compute(&sequence1, &sequence2, deadline, |offset1, offset2| {
            if original[offset1] == modified[offset2] {
                equal_scores[offset2]
            } else {
                0.99
            }
        })
    } else {
        myers::compute(&sequence1, &sequence2, deadline)
    };

    let mut hit_timeout = line_alignment_result.hit_timeout;
    let mut line_alignments =
        optimize_sequence_diffs(&sequence1, &sequence2, line_alignment_result.diffs);
    line_alignments = remove_very_short_matching_lines_between_diffs(&sequence1, line_alignments);

    let refiner = Refiner {
        original,
        modified,
        options,
        deadline,
        consider_whitespace_changes,
    };
    let mut alignments = Vec::new();
    let mut seq1_last_start = 0;
    let mut seq2_last_start = 0;
    for diff in &line_alignments {
        let equal_lines_count = diff.seq1.start - seq1_last_start;
        hit_timeout |= refiner.scan_for_whitespace_changes(
            equal_lines_count,
            seq1_last_start,
            seq2_last_start,
            &mut alignments,
        );
        seq1_last_start = diff.seq1.end_exclusive;
        seq2_last_start = diff.seq2.end_exclusive;

        let (mappings, refine_hit_timeout) = refiner.refine_diff(*diff);
        hit_timeout |= refine_hit_timeout;
        alignments.extend(mappings);
    }
    hit_timeout |= refiner.scan_for_whitespace_changes(
        js::signed(original.len()) - seq1_last_start,
        seq1_last_start,
        seq2_last_start,
        &mut alignments,
    );

    LinesDiff {
        changes: line_range_mapping_from_range_mappings(&alignments, original, modified),
        hit_timeout,
    }
}

/// 文字単位の精緻化。計算全体で共有する値をまとめる。
struct Refiner<'a, 'd> {
    original: &'a [&'a [u16]],
    modified: &'a [&'a [u16]],
    options: &'a DiffOptions,
    deadline: &'a Deadline<'d>,
    consider_whitespace_changes: bool,
}

impl Refiner<'_, '_> {
    /// 行の対応づけで等しいとした行のうち、空白の違う行の文字の差分をとる（空白を無視しないときだけ）。
    /// 時間の上限に当たったかを返す。
    fn scan_for_whitespace_changes(
        &self,
        equal_lines_count: isize,
        seq1_last_start: isize,
        seq2_last_start: isize,
        alignments: &mut Vec<RangeMapping>,
    ) -> bool {
        if !self.consider_whitespace_changes {
            return false;
        }
        let mut hit_timeout = false;
        for i in 0..equal_lines_count {
            let seq1_offset = seq1_last_start + i;
            let seq2_offset = seq2_last_start + i;
            let original_line = usize::try_from(seq1_offset)
                .ok()
                .and_then(|o| self.original.get(o));
            let modified_line = usize::try_from(seq2_offset)
                .ok()
                .and_then(|o| self.modified.get(o));
            if original_line != modified_line {
                // 空白の違いなので、この行の差分をとる（移植元のコメント）。
                let (mappings, refine_hit_timeout) = self.refine_diff(SequenceDiff::new(
                    OffsetRange::new(seq1_offset, seq1_offset + 1),
                    OffsetRange::new(seq2_offset, seq2_offset + 1),
                ));
                alignments.extend(mappings);
                hit_timeout |= refine_hit_timeout;
            }
        }
        hit_timeout
    }

    /// 行の差分 1 件の中の、文字単位の変更。Monaco の `refineDiff`。
    fn refine_diff(&self, diff: SequenceDiff) -> (Vec<RangeMapping>, bool) {
        let original_lines = LineRange::new(
            js::to_u32(diff.seq1.start + 1),
            js::to_u32(diff.seq1.end_exclusive + 1),
        );
        let modified_lines = LineRange::new(
            js::to_u32(diff.seq2.start + 1),
            js::to_u32(diff.seq2.end_exclusive + 1),
        );
        let range_mapping =
            to_range_mapping2(original_lines, modified_lines, self.original, self.modified);

        let slice1 = LinesSliceCharSequence::new(
            self.original,
            range_mapping.original,
            self.consider_whitespace_changes,
        );
        let slice2 = LinesSliceCharSequence::new(
            self.modified,
            range_mapping.modified,
            self.consider_whitespace_changes,
        );

        let diff_result = if slice1.len() + slice2.len() < CHAR_DP_LIMIT {
            dynamic_programming::compute(&slice1, &slice2, self.deadline, |_, _| 1.0)
        } else {
            myers::compute(&slice1, &slice2, self.deadline)
        };

        let mut diffs = optimize_sequence_diffs(&slice1, &slice2, diff_result.diffs);
        diffs = extend_diffs_to_entire_word_if_appropriate(
            &slice1,
            &slice2,
            &diffs,
            LinesSliceCharSequence::find_word_containing,
            false,
        );
        if self.options.extend_to_subwords {
            diffs = extend_diffs_to_entire_word_if_appropriate(
                &slice1,
                &slice2,
                &diffs,
                LinesSliceCharSequence::find_sub_word_containing,
                true,
            );
        }
        diffs = remove_short_matches(diffs);
        diffs = remove_very_short_matching_text_between_long_diffs(&slice1, &slice2, diffs);

        let mappings = diffs
            .iter()
            .map(|d| RangeMapping {
                original: slice1.translate_range(d.seq1),
                modified: slice2.translate_range(d.seq2),
            })
            .collect();
        (mappings, diff_result.hit_timeout)
    }
}

/// 行の範囲の対応を、文字の範囲の対応にする。Monaco の `LineRangeMapping.toRangeMapping2`。
///
/// 範囲が最後の行を越えるときは、前の行の末尾から始める（存在しない行番号を指さないため）。
fn to_range_mapping2(
    original: LineRange,
    modified: LineRange,
    original_lines: &[&[u16]],
    modified_lines: &[&[u16]],
) -> RangeMapping {
    if is_valid_line_number(original.end_exclusive, original_lines)
        && is_valid_line_number(modified.end_exclusive, modified_lines)
    {
        return RangeMapping {
            original: range(original.start, 1, original.end_exclusive, 1),
            modified: range(modified.start, 1, modified.end_exclusive, 1),
        };
    }
    let last_of = |lines: LineRange, content: &[&[u16]]| {
        normalize_position(
            position(lines.end_exclusive.saturating_sub(1), u32::MAX),
            content,
        )
    };
    if !original.is_empty() && !modified.is_empty() {
        return RangeMapping {
            original: from_positions(
                position(original.start, 1),
                last_of(original, original_lines),
            ),
            modified: from_positions(
                position(modified.start, 1),
                last_of(modified, modified_lines),
            ),
        };
    }
    if original.start > 1 && modified.start > 1 {
        let before = |lines: LineRange, content: &[&[u16]]| {
            normalize_position(position(lines.start - 1, u32::MAX), content)
        };
        return RangeMapping {
            original: from_positions(
                before(original, original_lines),
                last_of(original, original_lines),
            ),
            modified: from_positions(
                before(modified, modified_lines),
                last_of(modified, modified_lines),
            ),
        };
    }
    // Monaco はここで BugIndicatingError を投げる（片方が空で、片方が最後の行に触れ、片方が 1 行目から始まる。
    // 有効な差分では起きない）。panic させず、範囲の行の全体を対応させる。
    RangeMapping {
        original: from_positions(
            normalize_position(position(original.start, 1), original_lines),
            last_of(original, original_lines),
        ),
        modified: from_positions(
            normalize_position(position(modified.start, 1), modified_lines),
            last_of(modified, modified_lines),
        ),
    }
}

fn normalize_position(position: Position, content: &[&[u16]]) -> Position {
    if position.line < 1 {
        return self::position(1, 1);
    }
    let Some(line) = (position.line as usize)
        .checked_sub(1)
        .and_then(|i| content.get(i))
    else {
        let last = content.last().map_or(0, |l| l.len());
        return self::position(line_count(content), column_after(last));
    };
    if position.column > column_after(line.len()) {
        return self::position(position.line, column_after(line.len()));
    }
    position
}

const fn is_valid_line_number(line_number: u32, lines: &[&[u16]]) -> bool {
    line_number >= 1 && (line_number as usize) <= lines.len()
}

/// 文字の範囲の対応 1 件を、行の範囲の対応にする。Monaco の `getLineRangeMapping`。
fn get_line_range_mapping(
    range_mapping: RangeMapping,
    original: &[&[u16]],
    modified: &[&[u16]],
) -> (LineRange, LineRange) {
    let o = range_mapping.original;
    let m = range_mapping.modified;

    // original: ]xxx \n <- この行は変わっていない
    // modified: ]xx  \n
    // 範囲がまだ空でないときだけ縮める（Monaco の lineStartDelta はこの時点では 0）。
    let line_end_delta: i64 = if m.end.column == 1
        && o.end.column == 1
        && o.start.line <= o.end.line
        && m.start.line <= m.end.line
    {
        -1
    } else {
        0
    };

    // original: xxx[ \n <- この行は変わっていない
    // modified: xxx[ \n
    // Monaco の `startColumn - 1 >= getLineLength(...)`（行末かその後ろから始まる）。
    let starts_at_line_end = i64::from(m.start.column) > line_length(modified, m.start.line)
        && i64::from(o.start.column) > line_length(original, o.start.line)
        && i64::from(o.start.line) <= i64::from(o.end.line) + line_end_delta
        && i64::from(m.start.line) <= i64::from(m.end.line) + line_end_delta;
    let line_start_delta = i64::from(starts_at_line_end);

    let line_range = |r: Range| {
        LineRange::new(
            shifted(r.start.line, line_start_delta),
            shifted(r.end.line, 1 + line_end_delta),
        )
    };
    (line_range(o), line_range(m))
}

/// 文字の範囲の対応を、隣り合う・重なる行どうしでまとめる。Monaco の `lineRangeMappingFromRangeMappings`。
fn line_range_mapping_from_range_mappings(
    alignments: &[RangeMapping],
    original: &[&[u16]],
    modified: &[&[u16]],
) -> Vec<DetailedLineRangeMapping> {
    let mut changes = Vec::new();
    let mut group: Vec<RangeMapping> = Vec::new();
    let mut first: Option<(LineRange, LineRange)> = None;
    let mut last: Option<(LineRange, LineRange)> = None;
    for &alignment in alignments {
        let item = get_line_range_mapping(alignment, original, modified);
        // groupAdjacentBy は、まとめた全体ではなく直前の 1 件と比べる。
        let joins_previous = last.is_some_and(|previous| {
            intersects_or_touches(previous.0, item.0) || intersects_or_touches(previous.1, item.1)
        });
        if !joins_previous {
            if let (Some(f), Some(l)) = (first, last) {
                changes.push(detailed(f, l, std::mem::take(&mut group)));
            }
            first = Some(item);
        }
        group.push(alignment);
        last = Some(item);
    }
    if let (Some(f), Some(l)) = (first, last) {
        changes.push(detailed(f, l, group));
    }
    changes
}

/// まとめた組の最初と最後の行の範囲をつなぐ（Monaco は `first.original.join(last.original)`）。
fn detailed(
    first: (LineRange, LineRange),
    last: (LineRange, LineRange),
    inner_changes: Vec<RangeMapping>,
) -> DetailedLineRangeMapping {
    DetailedLineRangeMapping {
        original: join(first.0, last.0),
        modified: join(first.1, last.1),
        inner_changes: Some(inner_changes),
    }
}

fn join(a: LineRange, b: LineRange) -> LineRange {
    LineRange::new(a.start.min(b.start), a.end_exclusive.max(b.end_exclusive))
}

const fn intersects_or_touches(a: LineRange, b: LineRange) -> bool {
    a.start <= b.end_exclusive && b.start <= a.end_exclusive
}

/// Monaco の `Range` のコンストラクタと同じく、始まりが終わりより後ろなら入れ替える。
fn range(start_line: u32, start_column: u32, end_line: u32, end_column: u32) -> Range {
    from_positions(
        position(start_line, start_column),
        position(end_line, end_column),
    )
}

fn from_positions(start: Position, end: Position) -> Range {
    if start > end {
        Range {
            start: end,
            end: start,
        }
    } else {
        Range { start, end }
    }
}

const fn position(line: u32, column: u32) -> Position {
    Position { line, column }
}

fn whole_range(lines: &[&[u16]]) -> Range {
    let last = lines.last().map_or(0, |l| l.len());
    range(1, 1, line_count(lines), column_after(last))
}

fn line_count(lines: &[&[u16]]) -> u32 {
    js::to_u32(js::signed(lines.len()))
}

/// 長さ `len` の行の末尾の列（1 始まり）。
fn column_after(len: usize) -> u32 {
    js::to_u32(js::signed(len) + 1)
}

/// `ArrayText.getLineLength`。範囲の外は 0 にする（Monaco は例外を投げるが、有効な範囲しか来ない）。
fn line_length(lines: &[&[u16]], line_number: u32) -> i64 {
    (line_number as usize)
        .checked_sub(1)
        .and_then(|i| lines.get(i))
        .map_or(0, |l| i64::try_from(l.len()).unwrap_or(i64::MAX))
}

fn shifted(line: u32, delta: i64) -> u32 {
    u32::try_from((i64::from(line) + delta).max(0)).unwrap_or(u32::MAX)
}

/// 行の内容から番号を引く表のハッシュ（`FxHash` と同じ乗算と回転を 8 バイトずつ）。
///
/// 表は同じ入力の行どうしを比べるだけで、衝突しても内容で比べ直すので結果は変わらない。
/// 標準の `SipHash` は悪意のある入力での衝突（HashDoS）に備えた分だけ遅く、ここではその備えが要らない。
#[derive(Default)]
struct LineHasher {
    hash: u64,
}

impl LineHasher {
    const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

    const fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(Self::SEED);
    }
}

impl Hasher for LineHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.add(u64::from_le_bytes(*chunk));
        }
        if !rest.is_empty() {
            let mut last = [0_u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(last));
        }
    }

    fn finish(&self) -> u64 {
        self.hash
    }
}
