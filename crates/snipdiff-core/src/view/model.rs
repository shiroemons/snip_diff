//! 表示モデルの型と、表示行と段の対応。

use std::ops::Range;

use crate::text::saturating_u32;

/// 差分のどちら側か。左が元（Before）、右が変更後（After）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// 元の側（左、Before）。
    Original,
    /// 変更後の側（右、After）。
    Modified,
}

/// 行の種類。Monaco の差分エディタが行に付ける装飾に対応する。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    /// 変更なし。
    Unchanged,
    /// 相手側が空の変更ブロック（純粋な削除）の、元の側の行。行の背景に加えて、行全体を文字の色で塗る。
    Deleted,
    /// 相手側が空の変更ブロック（純粋な追加）の、変更後の側の行。行の背景に加えて、行全体を文字の色で塗る。
    Inserted,
    /// 両側に行がある変更ブロックの行。行の背景と、`char_ranges` の文字範囲を塗る。
    Modified,
}

/// 文字範囲の描き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CharRangeKind {
    /// `start..end` の文字だけを塗る。
    Text,
    /// 範囲が改行をまたいで次の行へ続く。`start` の位置から行の右端（ビューの幅）まで塗る
    /// （Monaco の `shouldFillLineOnLineBreak`）。`end` はその行の末尾。
    ToLineEnd,
    /// 空の範囲（`start == end`）。その位置に細い縦棒を描く（Monaco の `diff-range-empty`、幅 3px）。
    EmptyMarker,
}

/// 行の中の文字範囲。
///
/// `start`・`end` はその行の先頭からの UTF-16 のオフセット（0 始まり、`end` は含まない）で、
/// 行の長さ（LF を含まない）の内側にある。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CharRange {
    /// 始まり（行頭からの UTF-16 のオフセット）。
    pub start: u32,
    /// 終わり（含まない）。
    pub end: u32,
    /// 描き方。
    pub kind: CharRangeKind,
}

/// 表示モデルの 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewLine {
    /// その側のテキストでの行番号（1 始まり）。ルーラーに出す行番号。
    pub line: u32,
    /// 行の種類。
    pub kind: LineKind,
    /// この行の直前のすき間の段数（0 ならすき間なし）。
    pub gap_before: u32,
    /// 行の中の文字範囲（左から順）。`kind` が `LineKind::Modified` の行にだけ入る。
    pub char_ranges: Vec<CharRange>,
}

impl ViewLine {
    /// 変更なしで、すき間も文字範囲もない行。
    #[must_use]
    pub const fn unchanged(line: u32) -> Self {
        Self {
            line,
            kind: LineKind::Unchanged,
            gap_before: 0,
            char_ranges: Vec::new(),
        }
    }
}

/// 段（行の高さの単位の縦の位置）が何に当たるか。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowHit {
    /// 表示行（番号は 1 始まり）。
    Line(u32),
    /// すき間の中。`before` はすき間の直後の表示行の番号（末尾のすき間なら `line_count() + 1`）、
    /// `offset` はすき間の先頭から数えた段（0 始まり）。
    Gap {
        /// すき間の直後の表示行の番号。
        before: u32,
        /// すき間の中の段。
        offset: u32,
    },
    /// 全体の段数より後ろ。
    PastEnd,
}

/// 1 つのペイン（差分ビューの片側）の表示モデル。
///
/// 座標の決まり:
/// - 表示行は 1 始まりの番号で表す。番号はペインのテキスト（`PaneText`）の行番号と同じで、
///   ペインのテキストは表示行を LF でつないだもの。Side by Side では、その側の全文と同じ。
/// - すき間はテキストに入れない。表示行 n の直前のすき間は `gap_before(n)` 段で、
///   末尾のすき間は `gap_before(line_count() + 1)`（= `trailing_gap()`）で表す。
/// - 段は 0 始まり。行の高さが固定なので、段 r の上端の y は `r × 行の高さ`。
///   表示行 n の段は「n − 1 + それより上のすき間の段数の合計」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneModel {
    side: Side,
    lines: Vec<ViewLine>,
    trailing_gap: u32,
    /// 各表示行の段（`lines` と同じ長さ）。
    line_rows: Vec<u32>,
    total_rows: u32,
}

impl PaneModel {
    /// 表示行の並びと末尾のすき間から作る。段の位置はここで計算しておく。
    ///
    /// 前提: `lines` は空でない（テキストは少なくとも 1 行ある）。
    #[must_use]
    pub fn new(side: Side, lines: Vec<ViewLine>, trailing_gap: u32) -> Self {
        debug_assert!(!lines.is_empty(), "表示行が 1 つもない");
        let mut line_rows = Vec::with_capacity(lines.len());
        let mut row: u32 = 0;
        for line in &lines {
            row = row.saturating_add(line.gap_before);
            line_rows.push(row);
            row = row.saturating_add(1);
        }
        Self {
            side,
            lines,
            trailing_gap,
            line_rows,
            total_rows: row.saturating_add(trailing_gap),
        }
    }

    /// どちら側のペインか。
    #[must_use]
    pub const fn side(&self) -> Side {
        self.side
    }

    /// 表示行の並び（添字は表示行の番号 − 1）。
    #[must_use]
    pub fn lines(&self) -> &[ViewLine] {
        &self.lines
    }

    /// 表示行 `line`（1 始まり）。範囲外なら `None`。
    #[must_use]
    pub fn line(&self, line: u32) -> Option<&ViewLine> {
        self.lines.get(slot(line)?)
    }

    /// 表示行の数。
    #[must_use]
    pub fn line_count(&self) -> u32 {
        saturating_u32(self.lines.len())
    }

    /// 末尾のすき間の段数。
    #[must_use]
    pub const fn trailing_gap(&self) -> u32 {
        self.trailing_gap
    }

    /// 全体の段数（表示行とすき間の合計）。Side by Side では左右で同じになる。
    #[must_use]
    pub const fn total_rows(&self) -> u32 {
        self.total_rows
    }

    /// 表示行 `line` の直前のすき間の段数。`line_count() + 1` は末尾のすき間。範囲外は 0。
    #[must_use]
    pub fn gap_before(&self, line: u32) -> u32 {
        if line == self.line_count() + 1 {
            return self.trailing_gap;
        }
        self.line(line).map_or(0, |view_line| view_line.gap_before)
    }

    /// 表示行 `line` の段。`line_count() + 1` は末尾のすき間の後ろ（= `total_rows()`）を返す。
    /// 範囲外は最も近い表示行に丸める（0 は 1 行目、大きすぎる番号は末尾）。
    #[must_use]
    pub fn row_of_line(&self, line: u32) -> u32 {
        match slot(line).and_then(|index| self.line_rows.get(index)) {
            Some(&row) => row,
            None if line == 0 => self.line_rows.first().copied().unwrap_or(0),
            None => self.total_rows,
        }
    }

    /// 表示行 `line` の直前のすき間の、先頭の段（すき間がなければ `row_of_line(line)`）。
    /// `line_count() + 1` は末尾のすき間の先頭。
    #[must_use]
    pub fn gap_start_row(&self, line: u32) -> u32 {
        if line == self.line_count() + 1 {
            return self.total_rows - self.trailing_gap;
        }
        self.row_of_line(line) - self.gap_before(line)
    }

    /// 段 `row` が何に当たるか。
    #[must_use]
    pub fn hit_row(&self, row: u32) -> RowHit {
        if row >= self.total_rows {
            return RowHit::PastEnd;
        }
        let index = self.line_rows.partition_point(|&line_row| line_row < row);
        let line = saturating_u32(index) + 1;
        match self.line_rows.get(index) {
            Some(&line_row) if line_row == row => RowHit::Line(line),
            Some(&line_row) => RowHit::Gap {
                before: line,
                offset: row - (line_row - self.lines[index].gap_before),
            },
            None => RowHit::Gap {
                before: line,
                offset: row - (self.total_rows - self.trailing_gap),
            },
        }
    }

    /// 段 `row` に対応する表示行。決まり: 行の段ならその行、すき間の中ならすき間の直後の行、
    /// 末尾のすき間と全体より後ろは最後の行。左右の同期や「表示先頭の行」を求めるのに使う。
    #[must_use]
    pub fn line_at_row(&self, row: u32) -> u32 {
        match self.hit_row(row) {
            RowHit::Line(line) => line,
            RowHit::Gap { before, .. } => before.min(self.line_count()),
            RowHit::PastEnd => self.line_count(),
        }
    }

    /// 段の範囲 `rows` と重なる表示行の範囲（`start..end`、1 始まり）。すき間だけが見えているときは
    /// その直後の行を含める。末尾のすき間が見えていれば `end` は `line_count() + 2` になり、
    /// 描画命令で末尾のすき間も描く（`draw_pane` の `lines` にそのまま渡せる）。
    #[must_use]
    pub fn lines_in_rows(&self, rows: Range<u32>) -> Range<u32> {
        if rows.is_empty() {
            return 1..1;
        }
        let first = match self.hit_row(rows.start) {
            RowHit::Line(line) | RowHit::Gap { before: line, .. } => line,
            RowHit::PastEnd => self.line_count() + 1,
        };
        let last = match self.hit_row(rows.end - 1) {
            RowHit::Line(line) | RowHit::Gap { before: line, .. } => line,
            RowHit::PastEnd => self.line_count() + 1,
        };
        first..last + 1
    }
}

/// 1 始まりの表示行の番号を、`Vec` の添字にする。0 は `None`。
pub(super) const fn slot(line: u32) -> Option<usize> {
    (line as usize).checked_sub(1)
}

/// Side by Side の表示モデル。左右の段はそろっていて、全体の段数も同じ。
///
/// 左右のスクロール同期は段で写せる（同じ段は同じ y）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideBySideModel {
    original: PaneModel,
    modified: PaneModel,
}

impl SideBySideModel {
    /// 左右のペインから作る。
    ///
    /// 前提: 左右の全体の段数が同じ（`project_side_by_side` はそうなるように作る）。
    #[must_use]
    pub fn new(original: PaneModel, modified: PaneModel) -> Self {
        debug_assert_eq!(
            original.total_rows(),
            modified.total_rows(),
            "左右の段数がそろっていない"
        );
        Self { original, modified }
    }

    /// 元の側（左）のペイン。
    #[must_use]
    pub const fn original(&self) -> &PaneModel {
        &self.original
    }

    /// 変更後の側（右）のペイン。
    #[must_use]
    pub const fn modified(&self) -> &PaneModel {
        &self.modified
    }

    /// `side` の側のペイン。
    #[must_use]
    pub const fn pane(&self, side: Side) -> &PaneModel {
        match side {
            Side::Original => &self.original,
            Side::Modified => &self.modified,
        }
    }

    /// 左右のペインに分ける（GUI はペインごとに表示中のモデルを持つため）。
    #[must_use]
    pub fn into_panes(self) -> (PaneModel, PaneModel) {
        (self.original, self.modified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(gaps: &[u32], trailing_gap: u32) -> PaneModel {
        let lines = gaps
            .iter()
            .zip(1..)
            .map(|(&gap_before, line)| ViewLine {
                gap_before,
                ..ViewLine::unchanged(line)
            })
            .collect();
        PaneModel::new(Side::Original, lines, trailing_gap)
    }

    #[test]
    fn rows_include_gaps_above() {
        // 段: 0-1 すき間, 2 行1, 3 行2, 4 すき間, 5 行3, 6-8 末尾のすき間
        let pane = pane(&[2, 0, 1], 3);
        assert_eq!(pane.total_rows(), 9);
        assert_eq!(pane.row_of_line(1), 2);
        assert_eq!(pane.row_of_line(2), 3);
        assert_eq!(pane.row_of_line(3), 5);
        assert_eq!(pane.row_of_line(4), 9);
        assert_eq!(pane.gap_start_row(1), 0);
        assert_eq!(pane.gap_start_row(3), 4);
        assert_eq!(pane.gap_start_row(4), 6);
        assert_eq!(pane.gap_before(4), 3);
    }

    #[test]
    fn hit_row_distinguishes_lines_and_gaps() {
        let pane = pane(&[2, 0, 1], 3);
        let hits: Vec<RowHit> = (0..10).map(|row| pane.hit_row(row)).collect();
        assert_eq!(
            hits,
            vec![
                RowHit::Gap {
                    before: 1,
                    offset: 0
                },
                RowHit::Gap {
                    before: 1,
                    offset: 1
                },
                RowHit::Line(1),
                RowHit::Line(2),
                RowHit::Gap {
                    before: 3,
                    offset: 0
                },
                RowHit::Line(3),
                RowHit::Gap {
                    before: 4,
                    offset: 0
                },
                RowHit::Gap {
                    before: 4,
                    offset: 1
                },
                RowHit::Gap {
                    before: 4,
                    offset: 2
                },
                RowHit::PastEnd,
            ]
        );
    }

    #[test]
    fn line_at_row_uses_the_line_after_a_gap() {
        let pane = pane(&[2, 0, 1], 3);
        let lines: Vec<u32> = (0..10).map(|row| pane.line_at_row(row)).collect();
        assert_eq!(lines, vec![1, 1, 1, 2, 3, 3, 3, 3, 3, 3]);
    }

    #[test]
    fn row_and_line_round_trip_without_gaps() {
        let pane = pane(&[0, 0, 0], 0);
        for line in 1..=3 {
            assert_eq!(pane.line_at_row(pane.row_of_line(line)), line);
        }
    }

    #[test]
    fn lines_in_rows_covers_gaps_and_trailing_gap() {
        let pane = pane(&[2, 0, 1], 3);
        assert_eq!(pane.lines_in_rows(0..1), 1..2);
        assert_eq!(pane.lines_in_rows(3..5), 2..4);
        assert_eq!(pane.lines_in_rows(5..7), 3..5);
        assert_eq!(pane.lines_in_rows(7..20), 4..5);
        assert_eq!(pane.lines_in_rows(4..4), 1..1);
    }
}
