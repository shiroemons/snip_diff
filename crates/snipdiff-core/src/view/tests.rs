//! 表示モデルのスナップショットテスト。手で書いた小さな差分で、射影・差し替え・位置の写し・描画命令を確かめる。
//!
//! スナップショットは行ごとの文字列で書く。射影は「段: 左のセル | 右のセル」で、セルは
//! 「行番号 種類 中身 文字範囲」（種類は 空白=変更なし、-=削除、+=追加、~=変更）、すき間は「////」。
//! 文字範囲は `[開始..終了]`、改行をまたいで行の右端まで塗るものは `[開始..終了>`、空の範囲の印は `[位置|]`。

use std::assert_matches;
use std::ops::Range;

use super::*;
use crate::diff::{DetailedLineRangeMapping, LineRange, LinesDiff, Position, RangeMapping};
use crate::text::LineIndex;

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// 左右のテキストとその索引。
struct Texts {
    original: Vec<u16>,
    modified: Vec<u16>,
    original_index: LineIndex,
    modified_index: LineIndex,
}

impl Texts {
    fn new(original: &str, modified: &str) -> Self {
        let original = utf16(original);
        let modified = utf16(modified);
        Self {
            original_index: LineIndex::new(&original),
            modified_index: LineIndex::new(&modified),
            original,
            modified,
        }
    }

    fn project(&self, diff: &LinesDiff) -> SideBySideModel {
        project_side_by_side(diff, &self.original_index, &self.modified_index)
    }

    fn pane_text(&self, side: Side) -> PaneText<'_> {
        match side {
            Side::Original => PaneText::new(&self.original, &self.original_index),
            Side::Modified => PaneText::new(&self.modified, &self.modified_index),
        }
    }

    fn both(&self) -> SideBySideText<'_> {
        SideBySideText {
            original: self.pane_text(Side::Original),
            modified: self.pane_text(Side::Modified),
        }
    }
}

fn change(original: (u32, u32), modified: (u32, u32)) -> DetailedLineRangeMapping {
    DetailedLineRangeMapping {
        original: LineRange::new(original.0, original.1),
        modified: LineRange::new(modified.0, modified.1),
        inner_changes: None,
    }
}

fn with_inner(
    mut mapping: DetailedLineRangeMapping,
    inner: Vec<RangeMapping>,
) -> DetailedLineRangeMapping {
    mapping.inner_changes = Some(inner);
    mapping
}

/// `[開始行, 開始列, 終了行, 終了列]`（Monaco の 1 始まり）の組から文字範囲の対応を作る。
fn inner(original: [u32; 4], modified: [u32; 4]) -> RangeMapping {
    let range = |[start_line, start_column, end_line, end_column]: [u32; 4]| crate::diff::Range {
        start: Position {
            line: start_line,
            column: start_column,
        },
        end: Position {
            line: end_line,
            column: end_column,
        },
    };
    RangeMapping {
        original: range(original),
        modified: range(modified),
    }
}

fn lines_diff(changes: Vec<DetailedLineRangeMapping>) -> LinesDiff {
    LinesDiff {
        changes,
        hit_timeout: false,
    }
}

fn cell(pane: &PaneModel, text: PaneText<'_>, row: u32) -> String {
    match pane.hit_row(row) {
        RowHit::Line(line) => {
            let view_line = pane.line(line).expect("表示行がある");
            let kind = match view_line.kind {
                LineKind::Unchanged => ' ',
                LineKind::Deleted => '-',
                LineKind::Inserted => '+',
                LineKind::Modified => '~',
            };
            let content = String::from_utf16_lossy(text.index.line_text(text.text, line));
            let ranges: String = view_line
                .char_ranges
                .iter()
                .map(|range| match range.kind {
                    CharRangeKind::Text => format!(" [{}..{}]", range.start, range.end),
                    CharRangeKind::ToLineEnd => format!(" [{}..{}>", range.start, range.end),
                    CharRangeKind::EmptyMarker => format!(" [{}|]", range.start),
                    CharRangeKind::Compact => format!(" ({}..{})", range.start, range.end),
                    CharRangeKind::CompactEmptyLine => " (空行)".to_owned(),
                })
                .collect();
            format!("{}{kind} {content}{ranges}", view_line.line)
        }
        RowHit::Gap { .. } => "////".to_owned(),
        RowHit::PastEnd => "(範囲外)".to_owned(),
    }
}

/// 射影を段ごとの文字列にする。左右の段数がそろっていることもここで確かめる。
fn snapshot(model: &SideBySideModel, texts: &Texts) -> Vec<String> {
    let (left, right) = (model.original(), model.modified());
    assert_eq!(
        left.total_rows(),
        right.total_rows(),
        "左右の段数がそろっていない"
    );
    (0..left.total_rows())
        .map(|row| {
            let line = format!(
                "{row}: {} | {}",
                cell(left, texts.pane_text(Side::Original), row),
                cell(right, texts.pane_text(Side::Modified), row)
            );
            // 右のセルが空のときに書式が足した行末のスペースだけを落とす。
            line.trim_end_matches(' ').to_owned()
        })
        .collect()
}

mod projection {
    use super::*;

    #[test]
    fn no_changes() {
        let texts = Texts::new("a\nb", "a\nb");
        let model = texts.project(&lines_diff(vec![]));
        assert_eq!(
            snapshot(&model, &texts),
            ["0: 1  a | 1  a", "1: 2  b | 2  b"]
        );
    }

    #[test]
    fn deletion_puts_a_gap_on_the_modified_side() {
        let texts = Texts::new("a\nb\nc", "a\nc");
        let model = texts.project(&lines_diff(vec![change((2, 3), (2, 2))]));
        assert_eq!(
            snapshot(&model, &texts),
            ["0: 1  a | 1  a", "1: 2- b | ////", "2: 3  c | 2  c"]
        );
    }

    #[test]
    fn gap_at_the_top_of_the_document() {
        let texts = Texts::new("b", "a\nb");
        let model = texts.project(&lines_diff(vec![change((1, 1), (1, 2))]));
        assert_eq!(
            snapshot(&model, &texts),
            ["0: //// | 1+ a", "1: 1  b | 2  b"]
        );
        // 先頭が空きのとき、行番号 1 は段 1 に描く。
        let left = model.original();
        assert_eq!(left.gap_before(1), 1);
        assert_eq!(left.row_of_line(1), 1);
        assert_eq!(left.gap_start_row(1), 0);
        assert_eq!(left.line_at_row(0), 1);
    }

    #[test]
    fn gap_at_the_end_of_the_document() {
        let texts = Texts::new("a", "a\nb\nc");
        let model = texts.project(&lines_diff(vec![change((2, 2), (2, 4))]));
        assert_eq!(
            snapshot(&model, &texts),
            ["0: 1  a | 1  a", "1: //// | 2+ b", "2: //// | 3+ c"]
        );
        assert_eq!(model.original().trailing_gap(), 2);
        assert_eq!(model.original().gap_before(2), 2);
        assert_eq!(model.original().line_at_row(2), 1);
    }

    #[test]
    fn consecutive_gaps() {
        let texts = Texts::new("a\nb\nc", "a\nX\nb\nY\nc");
        let model = texts.project(&lines_diff(vec![
            change((2, 2), (2, 3)),
            change((3, 3), (4, 5)),
        ]));
        assert_eq!(
            snapshot(&model, &texts),
            [
                "0: 1  a | 1  a",
                "1: //// | 2+ X",
                "2: 2  b | 3  b",
                "3: //// | 4+ Y",
                "4: 3  c | 5  c",
            ]
        );
    }

    #[test]
    fn multi_row_gap_after_a_modified_block_reaches_the_end() {
        let texts = Texts::new("a\nb", "a\nc\nd\ne");
        let model = texts.project(&lines_diff(vec![change((2, 3), (2, 5))]));
        assert_eq!(
            snapshot(&model, &texts),
            [
                "0: 1  a | 1  a",
                "1: 2~ b | 2~ c",
                "2: //// | 3~ d",
                "3: //// | 4~ e",
            ]
        );
    }

    #[test]
    fn gaps_on_both_sides_back_to_back() {
        let texts = Texts::new("a\nb\nc", "X\nY\nc");
        let model = texts.project(&lines_diff(vec![
            change((1, 1), (1, 3)),
            change((1, 3), (3, 3)),
        ]));
        assert_eq!(
            snapshot(&model, &texts),
            [
                "0: //// | 1+ X",
                "1: //// | 2+ Y",
                "2: 1- a | ////",
                "3: 2- b | ////",
                "4: 3  c | 3  c",
            ]
        );
    }

    #[test]
    fn original_side_is_empty() {
        let texts = Texts::new("", "a\nb\nc");
        let model = texts.project(&lines_diff(vec![with_inner(
            change((1, 2), (1, 4)),
            vec![inner([1, 1, 1, 1], [1, 1, 3, 2])],
        )]));
        assert_eq!(
            snapshot(&model, &texts),
            [
                "0: 1~  [0|] | 1~ a [0..1>",
                "1: //// | 2~ b [0..1>",
                "2: //// | 3~ c [0..1]",
            ]
        );
    }

    #[test]
    fn modified_side_is_empty() {
        let texts = Texts::new("a\nb", "");
        let model = texts.project(&lines_diff(vec![with_inner(
            change((1, 3), (1, 2)),
            vec![inner([1, 1, 2, 2], [1, 1, 1, 1])],
        )]));
        assert_eq!(
            snapshot(&model, &texts),
            ["0: 1~ a [0..1> | 1~  [0|]", "1: 2~ b [0..1] | ////"]
        );
    }

    #[test]
    fn inner_changes_realign_inside_a_block_like_monaco() {
        // "x" と "x1"、"y" と "y1" の行頭に変わらない文字があるので、Monaco は "y" を "y1" にそろえ、
        // 空きをブロックの末尾ではなく途中（"x" の後ろ）に入れる。
        let texts = Texts::new("x\ny", "x1\nnew\ny1");
        let model = texts.project(&lines_diff(vec![with_inner(
            change((1, 3), (1, 4)),
            vec![
                inner([1, 2, 1, 2], [1, 2, 1, 3]),
                inner([2, 1, 2, 1], [2, 1, 3, 1]),
                inner([2, 2, 2, 2], [3, 2, 3, 3]),
            ],
        )]));
        assert_eq!(
            snapshot(&model, &texts),
            [
                "0: 1~ x [1|] | 1~ x1 [1..2]",
                "1: //// | 2~ new [0..3>",
                "2: 2~ y [0|] [1|] | 3~ y1 [1..2]",
            ]
        );
    }

    #[test]
    fn without_inner_changes_the_gap_goes_after_the_shorter_side() {
        let texts = Texts::new("x\ny", "x1\nnew\ny1");
        let model = texts.project(&lines_diff(vec![change((1, 3), (1, 4))]));
        assert_eq!(
            snapshot(&model, &texts),
            ["0: 1~ x | 1~ x1", "1: 2~ y | 2~ new", "2: //// | 3~ y1"]
        );
    }

    #[test]
    fn inner_changes_outside_the_block_are_ignored() {
        let texts = Texts::new("ab\ncd", "aX\ncd");
        let model = texts.project(&lines_diff(vec![with_inner(
            change((1, 2), (1, 2)),
            vec![
                inner([1, 2, 1, 3], [1, 2, 1, 3]),
                inner([2, 1, 2, 2], [2, 1, 2, 2]),
            ],
        )]));
        assert_eq!(
            snapshot(&model, &texts),
            ["0: 1~ ab [1..2] | 1~ aX [1..2]", "1: 2  cd | 2  cd"]
        );
    }

    #[test]
    fn broken_diffs_do_not_break_the_alignment() {
        // 重なる変更は捨て、範囲外の行番号は丸め、左右の段数は末尾のすき間で揃える。
        let texts = Texts::new("a\nb", "a");
        let model = texts.project(&lines_diff(vec![
            change((2, 3), (2, 2)),
            change((1, 9), (1, 1)),
            with_inner(
                change((7, 9), (5, 6)),
                vec![inner([9, 9, 9, 9], [9, 9, 9, 9])],
            ),
        ]));
        assert_eq!(
            snapshot(&model, &texts),
            ["0: 1  a | 1  a", "1: 2- b | ////"]
        );

        let unequal = Texts::new("a\nb", "a");
        let model = unequal.project(&lines_diff(vec![]));
        assert_eq!(model.modified().trailing_gap(), 1);
        assert_eq!(
            snapshot(&model, &unequal),
            ["0: 1  a | 1  a", "1: 2  b | ////"]
        );
    }

    #[test]
    fn rows_are_aligned_for_scroll_sync() {
        let texts = Texts::new("a\nb\nc\nd", "a\nX\nY\nd");
        let model = texts.project(&lines_diff(vec![change((2, 4), (2, 4))]));
        for row in 0..model.original().total_rows() {
            assert_eq!(
                model.original().line_at_row(row),
                model.modified().line_at_row(row),
                "段 {row}"
            );
        }
        assert_matches!(model.original().hit_row(4), RowHit::PastEnd);
    }
}

/// 差し替えの結果を古いテキストに当てると、新しいテキストになることを確かめる。
fn assert_edit_reproduces(update: &PaneUpdate, old: &[u16], new: &[u16]) {
    let mut text = old.to_vec();
    if let Some(edit) = &update.text_edit {
        text.splice(
            edit.old_range.clone(),
            new[edit.new_range.clone()].iter().copied(),
        );
    }
    assert_eq!(
        String::from_utf16_lossy(&text),
        String::from_utf16_lossy(new),
        "置換を当てた結果が新しいテキストと違う"
    );
}

fn plain_pane(side: Side, text: &[u16]) -> PaneModel {
    let line_count = LineIndex::new(text).line_count();
    let lines = (1..=line_count)
        .map(|line| ViewLine::unchanged(side, line))
        .collect();
    PaneModel::new(side, lines, 0)
}

fn diff_plain(old: &str, new: &str) -> PaneUpdate {
    let (old, new) = (utf16(old), utf16(new));
    let (old_index, new_index) = (LineIndex::new(&old), LineIndex::new(&new));
    let update = diff_pane(
        &plain_pane(Side::Modified, &old),
        PaneText::new(&old, &old_index),
        &plain_pane(Side::Modified, &new),
        PaneText::new(&new, &new_index),
    );
    assert_edit_reproduces(&update, &old, &new);
    update
}

/// 表示行の範囲の並び（`(start, end)` の組から作る）。
fn spans(pairs: &[(u32, u32)]) -> Vec<Range<u32>> {
    pairs.iter().map(|&(start, end)| start..end).collect()
}

/// （古いテキスト, 新しいテキスト, 古い範囲, 新しい範囲, 古い行, 新しい行）
type EditCase = (
    &'static str,
    &'static str,
    Range<usize>,
    Range<usize>,
    Range<u32>,
    Range<u32>,
);

mod update {
    use super::*;

    #[test]
    fn typing_a_new_line_changes_only_gaps_on_the_other_side() {
        let old = Texts::new("a\nb\nc", "a\nb\nc");
        let new = Texts::new("a\nb\nc", "a\nX\nb\nc");
        let old_model = old.project(&lines_diff(vec![]));
        let new_model = new.project(&lines_diff(vec![change((2, 2), (2, 3))]));
        let update = diff_side_by_side(&old_model, old.both(), &new_model, new.both());

        assert_eq!(update.original.text_edit, None);
        assert_eq!(update.original.line_map, LineMap::identity(3));
        assert_eq!(update.original.gap_changed, spans(&[(2, 3)]));
        assert_eq!(update.original.decoration_changed, spans(&[]));

        assert_eq!(
            update.modified.text_edit,
            Some(TextEdit {
                old_range: 2..2,
                new_range: 2..4,
                old_lines: 2..2,
                new_lines: 2..3,
            })
        );
        assert_eq!(update.modified.gap_changed, spans(&[]));
        assert_eq!(update.modified.decoration_changed, spans(&[]));
        assert_edit_reproduces(&update.modified, &old.modified, &new.modified);
    }

    #[test]
    fn editing_a_line_redecorates_the_other_side() {
        let old = Texts::new("a\nb\nc", "a\nb\nc");
        let new = Texts::new("a\nb\nc", "a\nB\nc");
        let old_model = old.project(&lines_diff(vec![]));
        let new_model = new.project(&lines_diff(vec![with_inner(
            change((2, 3), (2, 3)),
            vec![inner([2, 1, 2, 2], [2, 1, 2, 2])],
        )]));
        let update = diff_side_by_side(&old_model, old.both(), &new_model, new.both());

        assert_eq!(update.original.text_edit, None);
        assert_eq!(update.original.gap_changed, spans(&[]));
        assert_eq!(update.original.decoration_changed, spans(&[(2, 3)]));

        assert_eq!(
            update.modified.text_edit,
            Some(TextEdit {
                old_range: 2..4,
                new_range: 2..4,
                old_lines: 2..3,
                new_lines: 2..3,
            })
        );
        // 置き換えた行は TextKit が描き直すので含めない。
        assert_eq!(update.modified.decoration_changed, spans(&[]));
    }

    #[test]
    fn trailing_gap_changes_are_reported_as_the_line_after_the_last() {
        let old = Texts::new("a", "a");
        let new = Texts::new("a", "a\nb");
        let old_model = old.project(&lines_diff(vec![]));
        let new_model = new.project(&lines_diff(vec![change((2, 2), (2, 3))]));
        let update = diff_side_by_side(&old_model, old.both(), &new_model, new.both());
        assert_eq!(update.original.gap_changed, spans(&[(2, 3)]));
        assert_eq!(
            update.modified.text_edit,
            Some(TextEdit {
                old_range: 1..1,
                new_range: 1..3,
                old_lines: 2..2,
                new_lines: 2..3,
            })
        );
        assert_edit_reproduces(&update.modified, &old.modified, &new.modified);
    }

    #[test]
    fn unchanged_models_need_nothing() {
        let texts = Texts::new("a\nb", "a\nc");
        let model = texts.project(&lines_diff(vec![change((2, 3), (2, 3))]));
        let update = diff_side_by_side(&model, texts.both(), &model, texts.both());
        assert!(update.original.is_empty());
        assert!(update.modified.is_empty());
    }

    #[test]
    fn text_edits_are_line_aligned() {
        let cases: [EditCase; 6] = [
            // 全文の置換
            ("a\nb", "x\ny\nz", 0..3, 0..5, 1..3, 1..4),
            // 末尾の行の削除（直前の LF から消す）
            ("a\nb\nc", "a", 1..5, 1..1, 2..4, 2..2),
            // 先頭の行の削除（各行の後ろの LF ごと消す）
            ("a\nb\nc", "c", 0..4, 0..0, 1..3, 1..1),
            // 同じ行の繰り返し
            ("a\na", "a\na\na", 3..3, 3..5, 3..3, 3..4),
            // 空のテキストへ
            ("a\nb", "", 0..3, 0..0, 1..3, 1..2),
            // 途中の行の中身だけ
            ("a\n日本\nc", "a\n日本語\nc", 2..5, 2..6, 2..3, 2..3),
        ];
        for (old, new, old_range, new_range, old_lines, new_lines) in cases {
            let update = diff_plain(old, new);
            assert_eq!(
                update.text_edit,
                Some(TextEdit {
                    old_range,
                    new_range,
                    old_lines,
                    new_lines,
                }),
                "{old:?} → {new:?}"
            );
        }
    }

    #[test]
    fn edits_keep_lone_surrogates() {
        let old = [0x61, 0x0A, 0xD800, 0x0A, 0x63];
        let new = [0x61, 0x0A, 0xDC00, 0xD800, 0x0A, 0x63];
        let (old_index, new_index) = (LineIndex::new(&old), LineIndex::new(&new));
        let update = diff_pane(
            &plain_pane(Side::Original, &old),
            PaneText::new(&old, &old_index),
            &plain_pane(Side::Original, &new),
            PaneText::new(&new, &new_index),
        );
        let edit = update.text_edit.clone().expect("置換がある");
        assert_eq!((edit.old_range, edit.new_range), (2..4, 2..5));
        assert_edit_reproduces(&update, &old, &new);
    }
}

mod gutter_redraws {
    use super::*;

    /// 左右のペインそれぞれで、ガターを描き直す行（左, 右）。
    fn gutter_redraws(
        old: &Texts,
        old_diff: &LinesDiff,
        new: &Texts,
        new_diff: &LinesDiff,
    ) -> (Redraw, Redraw) {
        let (old_model, new_model) = (old.project(old_diff), new.project(new_diff));
        let update = diff_side_by_side(&old_model, old.both(), &new_model, new.both());
        (
            gutter_redraw(old_model.original(), new_model.original(), &update.original),
            gutter_redraw(old_model.modified(), new_model.modified(), &update.modified),
        )
    }

    fn lines(ranges: &[(u32, u32)]) -> Redraw {
        Redraw::Lines(spans(ranges))
    }

    #[test]
    fn typing_inside_a_changed_line_redraws_nothing() {
        let diff = lines_diff(vec![change((2, 3), (2, 3))]);
        let redraws = gutter_redraws(
            &Texts::new("a\nb\nc", "a\nB\nc"),
            &diff,
            &Texts::new("a\nb\nc", "a\nBx\nc"),
            &diff,
        );
        assert_eq!(redraws, (lines(&[]), lines(&[])));
    }

    #[test]
    fn changing_only_char_ranges_redraws_nothing() {
        let (old, new) = (Texts::new("ab", "aB"), Texts::new("ab", "aBC"));
        let old_model = old.project(&lines_diff(vec![with_inner(
            change((1, 2), (1, 2)),
            vec![inner([1, 2, 1, 2], [1, 2, 1, 3])],
        )]));
        let new_model = new.project(&lines_diff(vec![with_inner(
            change((1, 2), (1, 2)),
            vec![inner([1, 2, 1, 3], [1, 2, 1, 4])],
        )]));
        let update = diff_side_by_side(&old_model, old.both(), &new_model, new.both());
        // 左はテキストが同じで、文字範囲だけが変わる。
        assert_eq!(update.original.text_edit, None);
        assert_eq!(update.original.decoration_changed, spans(&[(1, 2)]));

        assert_eq!(
            gutter_redraw(old_model.original(), new_model.original(), &update.original),
            lines(&[])
        );
        assert_eq!(
            gutter_redraw(old_model.modified(), new_model.modified(), &update.modified),
            lines(&[])
        );
    }

    #[test]
    fn changing_an_unchanged_line_redraws_only_that_line_on_both_sides() {
        let redraws = gutter_redraws(
            &Texts::new("a\nb\nc", "a\nb\nc"),
            &lines_diff(vec![]),
            &Texts::new("a\nb\nc", "a\nB\nc"),
            &lines_diff(vec![change((2, 3), (2, 3))]),
        );
        assert_eq!(redraws, (lines(&[(2, 3)]), lines(&[(2, 3)])));
    }

    #[test]
    fn adding_a_line_redraws_all_on_both_sides() {
        // 右は行数が変わって下の行番号がずれ、左は向かいのすき間が増えて下の行が下がる。
        let redraws = gutter_redraws(
            &Texts::new("a\nb\nc", "a\nb\nc"),
            &lines_diff(vec![]),
            &Texts::new("a\nb\nc", "a\nX\nb\nc"),
            &lines_diff(vec![change((2, 2), (2, 3))]),
        );
        assert_eq!(redraws, (Redraw::All, Redraw::All));
    }
}

mod remap {
    use super::*;

    fn mapped(old: &str, new: &str, offsets: &[usize]) -> Vec<usize> {
        let (old, new) = (utf16(old), utf16(new));
        let (old_index, new_index) = (LineIndex::new(&old), LineIndex::new(&new));
        let (old_text, new_text) = (
            PaneText::new(&old, &old_index),
            PaneText::new(&new, &new_index),
        );
        let update = diff_pane(
            &plain_pane(Side::Original, &old),
            old_text,
            &plain_pane(Side::Original, &new),
            new_text,
        );
        offsets
            .iter()
            .map(|&offset| map_offset(&update.line_map, old_text, new_text, offset))
            .collect()
    }

    #[test]
    fn offsets_in_kept_lines_follow_their_line() {
        // "cd" の前に 1 行入ったので、"cd" の中の位置は 4 単位後ろへずれる。
        assert_eq!(
            mapped("ab\ncd\nef", "ab\nXYZ\ncd\nef", &[0, 2, 3, 4, 8]),
            [0, 2, 7, 8, 12]
        );
    }

    #[test]
    fn offsets_in_replaced_lines_keep_the_column() {
        assert_eq!(mapped("ab\ncd", "ab\ncdef", &[4, 5]), [4, 5]);
        // 新しい行が短ければ、行末で頭打ちにする。
        assert_eq!(mapped("ab\ncdef", "ab\ncd", &[7]), [5]);
    }

    #[test]
    fn offsets_in_deleted_lines_move_to_the_next_line() {
        assert_eq!(mapped("a\nb\nc", "a\nc", &[2, 3]), [2, 2]);
        // 後ろに行がなければテキストの末尾。
        assert_eq!(mapped("a\nb", "a", &[2, 3]), [1, 1]);
    }

    #[test]
    fn selections_keep_their_order() {
        let (old, new) = (utf16("a\nb\nc"), utf16("a\nc"));
        let (old_index, new_index) = (LineIndex::new(&old), LineIndex::new(&new));
        let (old_text, new_text) = (
            PaneText::new(&old, &old_index),
            PaneText::new(&new, &new_index),
        );
        let update = diff_pane(
            &plain_pane(Side::Original, &old),
            old_text,
            &plain_pane(Side::Original, &new),
            new_text,
        );
        assert_eq!(map_range(&update.line_map, old_text, new_text, 0..4), 0..2);
        assert_eq!(map_range(&update.line_map, old_text, new_text, 2..3), 2..2);
    }

    #[test]
    fn rows_map_through_the_unchanged_side() {
        // 右で "b" が消えていた状態から、右に "b" を打ち直した。
        let old = Texts::new("a\nb\nc", "a\nc");
        let new = Texts::new("a\nb\nc", "a\nb\nc");
        let old_model = old.project(&lines_diff(vec![change((2, 3), (2, 2))]));
        let new_model = new.project(&lines_diff(vec![]));
        let update = diff_side_by_side(&old_model, old.both(), &new_model, new.both());

        // 左（テキストが変わらない側）で写すと、"b" の段にとどまる。
        let via_original = |row| {
            map_row(
                &update.original.line_map,
                old_model.original(),
                new_model.original(),
                row,
            )
        };
        assert_eq!([0, 1, 2].map(via_original), [0, 1, 2]);

        // 右で写すと、すき間の段は直後の行（"c"）の段になる。
        let via_modified = |row| {
            map_row(
                &update.modified.line_map,
                old_model.modified(),
                new_model.modified(),
                row,
            )
        };
        assert_eq!([0, 1, 2, 9].map(via_modified), [0, 2, 2, 2]);
    }

    #[test]
    fn rows_inside_a_gap_keep_their_offset() {
        let old = Texts::new("a", "a\nb\nc\nd");
        let new = Texts::new("a", "a\nb\nc");
        let old_model = old.project(&lines_diff(vec![change((2, 2), (2, 5))]));
        let new_model = new.project(&lines_diff(vec![change((2, 2), (2, 4))]));
        let update = diff_side_by_side(&old_model, old.both(), &new_model, new.both());
        let map = |row| {
            map_row(
                &update.original.line_map,
                old_model.original(),
                new_model.original(),
                row,
            )
        };
        // 末尾のすき間は 3 段から 2 段になるので、3 段目は 2 段目に詰める。
        assert_eq!([0, 1, 2, 3].map(map), [0, 1, 2, 2]);
    }
}

mod draw {
    use super::*;

    const ALL: DrawOptions = DrawOptions {
        render_whitespace: RenderWhitespace::All,
        tab_size: 4,
    };

    fn commands(list: &DrawList) -> Vec<String> {
        list.backgrounds
            .iter()
            .map(|command| format!("{command:?}"))
            .chain(list.whitespace.iter().map(|mark| format!("{mark:?}")))
            .collect()
    }

    fn sample() -> (Texts, SideBySideModel) {
        let texts = Texts::new("ab\nc d\nz", "aXb\nz");
        let model = texts.project(&lines_diff(vec![with_inner(
            change((1, 3), (1, 2)),
            vec![
                inner([1, 2, 1, 2], [1, 2, 1, 3]),
                inner([1, 3, 2, 4], [1, 4, 1, 4]),
            ],
        )]));
        (texts, model)
    }

    #[test]
    fn modified_lines_draw_line_and_text_backgrounds() {
        let (texts, model) = sample();
        assert_eq!(
            snapshot(&model, &texts),
            [
                "0: 1~ ab [1|] [2..2> | 1~ aXb [1..2] [3|]",
                "1: 2~ c d [0..3] | ////",
                "2: 3  z | 2  z",
            ]
        );
        let left = draw_pane(
            model.original(),
            texts.pane_text(Side::Original),
            1..5,
            &[],
            ALL,
        );
        assert_eq!(
            commands(&left),
            [
                "LineBackground { line: 1, row: 0, role: RemovedLineBackground }",
                "EmptyRangeMarker { line: 1, row: 0, offset: 1, role: RemovedTextBackground }",
                "TextBackground { line: 1, row: 0, range: 2..2, to_line_end: true, role: RemovedTextBackground }",
                "LineBackground { line: 2, row: 1, role: RemovedLineBackground }",
                "TextBackground { line: 2, row: 1, range: 3..6, to_line_end: false, role: RemovedTextBackground }",
                "WhitespaceMark { line: 2, row: 1, offset: 4, kind: Space, visible_column: 1, visible_width: 1, role: Whitespace }",
            ]
        );
    }

    #[test]
    fn gaps_are_drawn_before_their_line() {
        let (texts, model) = sample();
        let right = draw_pane(
            model.modified(),
            texts.pane_text(Side::Modified),
            1..4,
            &[],
            ALL,
        );
        assert_eq!(
            commands(&right),
            [
                "LineBackground { line: 1, row: 0, role: InsertedLineBackground }",
                "TextBackground { line: 1, row: 0, range: 1..2, to_line_end: false, role: InsertedTextBackground }",
                "EmptyRangeMarker { line: 1, row: 0, offset: 3, role: InsertedTextBackground }",
                "GapFill { before_line: 2, first_row: 1, rows: 1, role: DiagonalFill }",
            ]
        );
    }

    #[test]
    fn pure_insertions_and_deletions_fill_the_whole_line_twice() {
        let texts = Texts::new("a\nb", "a\nX\nY");
        let model = texts.project(&lines_diff(vec![
            change((2, 3), (2, 2)),
            change((3, 3), (2, 4)),
        ]));
        assert_eq!(
            snapshot(&model, &texts),
            [
                "0: 1  a | 1  a",
                "1: 2- b | ////",
                "2: //// | 2+ X",
                "3: //// | 3+ Y"
            ]
        );
        let none = DrawOptions {
            render_whitespace: RenderWhitespace::None,
            tab_size: 4,
        };
        let left = draw_pane(
            model.original(),
            texts.pane_text(Side::Original),
            model.original().lines_in_rows(0..4),
            &[],
            none,
        );
        assert_eq!(
            commands(&left),
            [
                "LineBackground { line: 2, row: 1, role: RemovedLineBackground }",
                "LineBackground { line: 2, row: 1, role: RemovedTextBackground }",
                "GapFill { before_line: 3, first_row: 2, rows: 2, role: DiagonalFill }",
            ]
        );
        let right = draw_pane(
            model.modified(),
            texts.pane_text(Side::Modified),
            3..4,
            &[],
            none,
        );
        assert_eq!(
            commands(&right),
            [
                "LineBackground { line: 3, row: 3, role: InsertedLineBackground }",
                "LineBackground { line: 3, row: 3, role: InsertedTextBackground }",
            ]
        );
    }

    #[test]
    fn selection_mode_uses_selections_across_lines() {
        let texts = Texts::new(" a \n b \n c ", " a \n b \n c ");
        let model = texts.project(&lines_diff(vec![]));
        let options = DrawOptions {
            render_whitespace: RenderWhitespace::Selection,
            tab_size: 4,
        };
        // 1 行目の "a" の後ろから 3 行目の "c" の手前まで。途中の 2 行目は行全体。
        let list = draw_pane(
            model.original(),
            texts.pane_text(Side::Original),
            1..4,
            &[2..9, 5..5],
            options,
        );
        let offsets: Vec<usize> = list.whitespace.iter().map(|mark| mark.offset).collect();
        assert_eq!(offsets, [2, 4, 6, 8]);
    }

    #[test]
    fn out_of_range_line_numbers_are_ignored() {
        let (texts, model) = sample();
        let list = draw_pane(
            model.original(),
            texts.pane_text(Side::Original),
            0..99,
            &[],
            ALL,
        );
        let within = draw_pane(
            model.original(),
            texts.pane_text(Side::Original),
            1..5,
            &[],
            ALL,
        );
        assert_eq!(list, within);
    }
}
