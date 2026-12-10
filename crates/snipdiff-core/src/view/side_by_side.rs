//! Side by Side の射影: 差分から、左右の表示行と、行の高さをそろえるすき間（空き）を作る。
//!
//! 空きの位置は Monaco 0.54 の差分エディタ（`diffEditorViewZones.js` の `computeRangeAlignment`）と
//! 同じにする。Side by Side では `innerHunkAlignment` が有効なので、変更ブロックの末尾だけでなく、
//! ブロックの中でも文字単位の変更（`inner_changes`）の前後に変わらない文字がある行で揃え直す。

use crate::diff::{DetailedLineRangeMapping, LineRange, LinesDiff, Range};
use crate::text::LineIndex;

use super::model::{
    CharRange, CharRangeKind, LineKind, PaneModel, Side, SideBySideModel, ViewLine, slot,
};

/// 差分 `diff` を Side by Side の表示モデルに写す。
///
/// - `original`・`modified` は左右のテキストの行頭位置の索引。行数と、行の長さ（文字範囲を行ごとに
///   分けるのと、Monaco の揃え方の判定に使う）をここから読む。
/// - 表示行は、その側のテキストの全行（表示行の番号 = 行番号）。
/// - 空きは、相手側にしかない行の高さ分を、短い側に入れる（Monaco と同じ位置）。左右の全体の段数は同じになる。
/// - 前提: `diff.changes` は行の順に並び、重ならない。壊れた差分（前の変更と重なるもの）は捨て、
///   行番号と列は行数・行の長さの内側に丸める（範囲外の `NSRange` を作らないため）。
#[must_use]
pub fn project_side_by_side(
    diff: &LinesDiff,
    original: &LineIndex,
    modified: &LineIndex,
) -> SideBySideModel {
    let mut left = PaneBuilder::new(Side::Original, original);
    let mut right = PaneBuilder::new(Side::Modified, modified);
    for (change, line_ranges) in
        validated_changes(&diff.changes, original.line_count(), modified.line_count())
    {
        apply_change(change, line_ranges, &mut left, &mut right);
    }
    // 正しい差分なら左右の段数は一致する。食い違うのは壊れた差分のときだけなので、末尾のすき間で
    // 揃えて、スクロール同期が段の写しで済むという前提を守る。
    let (left_rows, right_rows) = (left.total_rows(), right.total_rows());
    if left_rows < right_rows {
        left.add_gap_after(left.line_count(), right_rows - left_rows);
    } else if right_rows < left_rows {
        right.add_gap_after(right.line_count(), left_rows - right_rows);
    }
    SideBySideModel::new(left.build(), right.build())
}

/// 片側の表示モデルを組み立てる途中の状態。
struct PaneBuilder<'a> {
    side: Side,
    index: &'a LineIndex,
    lines: Vec<ViewLine>,
    /// `gaps[k]` は行 k の後ろ（= 行 k + 1 の前）のすき間の段数。`gaps[0]` は文書の先頭、
    /// `gaps[行数]` は末尾のすき間。Monaco の `afterLineNumber` と同じ数え方。
    gaps: Vec<u32>,
}

impl<'a> PaneBuilder<'a> {
    fn new(side: Side, index: &'a LineIndex) -> Self {
        let line_count = index.line_count();
        Self {
            side,
            index,
            lines: (1..=line_count)
                .map(|line| ViewLine::unchanged(side, line))
                .collect(),
            gaps: vec![0; line_count as usize + 1],
        }
    }

    fn line_count(&self) -> u32 {
        self.index.line_count()
    }

    fn total_rows(&self) -> u32 {
        self.gaps
            .iter()
            .fold(self.line_count(), |rows, &gap| rows.saturating_add(gap))
    }

    fn view_line(&mut self, line: u32) -> Option<&mut ViewLine> {
        self.lines.get_mut(slot(line)?)
    }

    /// 行 `after_line` の後ろに `rows` 段のすき間を足す（0 は文書の先頭）。
    fn add_gap_after(&mut self, after_line: u32, rows: u32) {
        if let Some(gap) = self.gaps.get_mut(after_line as usize) {
            *gap = gap.saturating_add(rows);
        }
    }

    fn set_kind(&mut self, lines: LineRange, kind: LineKind) {
        for line in lines.start..lines.end_exclusive {
            if let Some(view_line) = self.view_line(line) {
                view_line.kind = kind;
            }
        }
    }

    /// 文字範囲 `range`（Monaco の座標）を行ごとに分けて、`within` の行に付ける。
    ///
    /// Monaco の描き方に合わせる: 改行をまたぐ行は行の右端まで塗り（`ToLineEnd`）、範囲全体が空なら
    /// 縦棒の印にする。最後の行の幅 0 の部分（次の行の 1 列目で終わる範囲）は描かれないので捨てる。
    fn add_char_range(&mut self, range: Range, within: LineRange) {
        let index = self.index;
        if range.start == range.end {
            let line = range.start.line;
            if line >= within.start && line < within.end_exclusive {
                let column = range
                    .start
                    .column
                    .saturating_sub(1)
                    .min(index.line_len(line));
                if let Some(view_line) = self.view_line(line) {
                    view_line.char_ranges.push(CharRange {
                        start: column,
                        end: column,
                        kind: CharRangeKind::EmptyMarker,
                    });
                }
            }
            return;
        }
        let first = range.start.line.max(within.start);
        let last = range.end.line.min(within.end_exclusive.saturating_sub(1));
        for line in first..=last {
            let len = index.line_len(line);
            let continues = line < range.end.line;
            let start = if line == range.start.line {
                range.start.column.saturating_sub(1).min(len)
            } else {
                0
            };
            let end = if continues {
                len
            } else {
                range.end.column.saturating_sub(1).min(len).max(start)
            };
            if start == end && !continues {
                continue;
            }
            let kind = if continues {
                CharRangeKind::ToLineEnd
            } else {
                CharRangeKind::Text
            };
            if let Some(view_line) = self.view_line(line) {
                view_line.char_ranges.push(CharRange { start, end, kind });
            }
        }
    }

    fn build(self) -> PaneModel {
        let mut lines = self.lines;
        for (view_line, &gap) in lines.iter_mut().zip(&self.gaps) {
            view_line.gap_before = gap;
        }
        let trailing_gap = self.gaps.last().copied().unwrap_or(0);
        PaneModel::new(self.side, lines, trailing_gap)
    }
}

/// 射影に使う変更と、その左右の行の範囲（上から順）。
///
/// 行の範囲は行数の内側に丸め、前の変更と重なる変更（壊れた差分）は捨てる。範囲外の `NSRange` を
/// 作らず、どの射影でも同じ変更を同じ範囲で扱うため。
pub(super) fn validated_changes(
    changes: &[DetailedLineRangeMapping],
    original_count: u32,
    modified_count: u32,
) -> Vec<(&DetailedLineRangeMapping, (LineRange, LineRange))> {
    let clamp = |range: LineRange, line_count: u32| {
        let start = range.start.clamp(1, line_count + 1);
        LineRange::new(start, range.end_exclusive.clamp(start, line_count + 1))
    };
    let mut previous_end = (1, 1);
    let mut validated = Vec::with_capacity(changes.len());
    for change in changes {
        let original = clamp(change.original, original_count);
        let modified = clamp(change.modified, modified_count);
        if original.start < previous_end.0 || modified.start < previous_end.1 {
            continue;
        }
        previous_end = (original.end_exclusive, modified.end_exclusive);
        validated.push((change, (original, modified)));
    }
    validated
}

const fn contains(range: LineRange, line: u32) -> bool {
    range.start <= line && line < range.end_exclusive
}

/// 1 つの変更ブロックを、左右の行の種類・文字範囲・空きに写す。
fn apply_change(
    change: &DetailedLineRangeMapping,
    (original, modified): (LineRange, LineRange),
    left: &mut PaneBuilder<'_>,
    right: &mut PaneBuilder<'_>,
) {
    let both_sides = !original.is_empty() && !modified.is_empty();
    left.set_kind(
        original,
        if both_sides {
            LineKind::Modified
        } else {
            LineKind::Deleted
        },
    );
    right.set_kind(
        modified,
        if both_sides {
            LineKind::Modified
        } else {
            LineKind::Inserted
        },
    );
    let inner_changes = change.inner_changes.as_deref().unwrap_or_default();
    // 純粋な追加・削除では、Monaco は文字範囲を付けず、行全体を塗る。
    if both_sides {
        for inner in inner_changes {
            // Monaco と同じく、変更ブロックの外から始まる文字範囲は付けない。
            if contains(original, inner.original.start.line) {
                left.add_char_range(inner.original, original);
            }
            if contains(modified, inner.modified.start.line) {
                right.add_char_range(inner.modified, modified);
            }
        }
    }

    let mut aligner = HunkAligner {
        first: true,
        last_original: original.start,
        last_modified: modified.start,
        original_end: original.end_exclusive,
        modified_end: modified.end_exclusive,
    };
    let original_line_count = left.line_count();
    for inner in inner_changes {
        if inner.original.start.column > 1 && inner.modified.start.column > 1 {
            // 行頭から変更の前まで変わらない文字があるので、その行の手前で揃える。
            aligner.emit(
                inner.original.start.line,
                inner.modified.start.line,
                false,
                left,
                right,
            );
        }
        let max_column = if inner.original.end.line <= original_line_count {
            left.index.line_len(inner.original.end.line) + 1
        } else {
            u32::MAX
        };
        if inner.original.end.column < max_column {
            // 変更の後ろから行末まで変わらない文字があるので、その行の手前で揃える。
            aligner.emit(
                inner.original.end.line,
                inner.modified.end.line,
                false,
                left,
                right,
            );
        }
    }
    aligner.emit(
        original.end_exclusive,
        modified.end_exclusive,
        true,
        left,
        right,
    );
}

/// Monaco の `computeRangeAlignment` の中の `emitAlignment`。変更ブロックを、左右で高さを揃える
/// 区切りに分け、区切りごとに短い側の後ろへ空きを入れる。
struct HunkAligner {
    first: bool,
    last_original: u32,
    last_modified: u32,
    original_end: u32,
    modified_end: u32,
}

impl HunkAligner {
    fn emit(
        &mut self,
        original_exclusive: u32,
        modified_exclusive: u32,
        force: bool,
        left: &mut PaneBuilder<'_>,
        right: &mut PaneBuilder<'_>,
    ) {
        // 文字範囲がブロックの外へはみ出す壊れた差分でも、最後の揃え（force）が飛ばされないように
        // ブロックの終わりで頭打ちにする。正しい差分では効かない。
        let original_exclusive = original_exclusive.min(self.original_end);
        let modified_exclusive = modified_exclusive.min(self.modified_end);
        if original_exclusive < self.last_original || modified_exclusive < self.last_modified {
            return;
        }
        if self.first {
            self.first = false;
        } else if !force
            && (original_exclusive == self.last_original
                || modified_exclusive == self.last_modified)
        {
            // 揃え済みの行をもう一度揃えることになるので飛ばす（Monaco と同じ）。
            return;
        }
        let original_len = original_exclusive - self.last_original;
        let modified_len = modified_exclusive - self.last_modified;
        if original_len == 0 && modified_len == 0 {
            return;
        }
        if modified_len > original_len {
            left.add_gap_after(original_exclusive - 1, modified_len - original_len);
        } else if original_len > modified_len {
            right.add_gap_after(modified_exclusive - 1, original_len - modified_len);
        }
        self.last_original = original_exclusive;
        self.last_modified = modified_exclusive;
    }
}
