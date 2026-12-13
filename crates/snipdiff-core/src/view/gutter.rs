//! 行番号のガター（ペインの左の行番号と +/- の印）に出すもの（設計書 5 章）。
//!
//! 描く側はここが返す行番号と印を写すだけにする。自作部品の不具合を、core のテストで固めるため
//! （設計書 18 章）。

use std::ops::Range;

use super::draw::ColorRole;
use super::model::{LineKind, PaneModel, Side, ViewLine};
use super::projection::line_numbers;
use super::update::{PaneUpdate, collect_lines, rows_shift};

/// 行数が少なくても確保する桁数。行が増えるたびにガターの幅が変わり、文字が横に動かないように。
pub const MIN_GUTTER_DIGITS: u32 = 3;

/// 変更の行の印。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeSign {
    /// 削除した行（左の純粋な削除と、左の書き換えた行）。
    Removed,
    /// 追加した行（右の純粋な追加と、右の書き換えた行）。
    Inserted,
}

impl ChangeSign {
    /// その側のその種類の行の印。変更のない行は `None`。
    #[must_use]
    pub const fn of(kind: LineKind, side: Side) -> Option<Self> {
        match (kind, side) {
            (LineKind::Unchanged, _) => None,
            (LineKind::Deleted, _) | (LineKind::Modified, Side::Original) => Some(Self::Removed),
            (LineKind::Inserted, _) | (LineKind::Modified, Side::Modified) => Some(Self::Inserted),
        }
    }

    /// ガターに出す記号（Monaco の差分エディタの `renderIndicators` と同じく + と −）。
    #[must_use]
    pub const fn symbol(self) -> char {
        match self {
            Self::Removed => '−',
            Self::Inserted => '+',
        }
    }

    /// 行の背景の色の役割。ガターも本文の行と同じ色で塗る（Monaco の `diffEditorGutter.*` の既定は
    /// 行の背景と同じ）。
    #[must_use]
    pub const fn line_background(self) -> ColorRole {
        match self {
            Self::Removed => ColorRole::RemovedLineBackground,
            Self::Inserted => ColorRole::InsertedLineBackground,
        }
    }
}

/// ガターの 1 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GutterLine {
    /// 表示行の番号（行の位置を求めるのに使う）。
    pub line: u32,
    /// 出す行番号（元にした側のテキストでの行番号）。
    pub number: u32,
    /// Unified の 2 列に出す行番号（元の側, 変更後の側）。行のない列は `None`。Side by Side は 1 列で、
    /// `number` を使う。
    pub columns: (Option<u32>, Option<u32>),
    /// 変更の印。変更のない行と、Compact のペインは `None`（現行の renderIndicators: !compactMode）。
    pub sign: Option<ChangeSign>,
}

/// 差分ペインの表示行 `lines`（1 始まり、`end` は含まない）のガター。末尾のすき間
/// （`line_count() + 1`）と範囲の外の行は含めない。すき間と折りたたみの帯には何も出さない。
#[must_use]
pub fn diff_gutter(model: &PaneModel, lines: Range<u32>) -> Vec<GutterLine> {
    let end = lines.end.min(model.line_count() + 1);
    (lines.start.max(1)..end)
        .filter_map(|line| Some(gutter_line(model, line, model.line(line)?)))
        .collect()
}

fn gutter_line(model: &PaneModel, line: u32, view_line: &ViewLine) -> GutterLine {
    GutterLine {
        line,
        number: view_line.line,
        columns: line_numbers(view_line),
        sign: if model.compact() {
            None
        } else {
            ChangeSign::of(view_line.kind, view_line.source)
        },
    }
}

/// 差し替えでガターを描き直す表示行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Redraw {
    /// 行の位置がずれるので、全体を描き直す。
    All,
    /// この表示行（新しい世代の番号、1 始まり、`end` は含まない、昇順）だけを描き直す。空なら
    /// 何も描き直さない。
    Lines(Vec<Range<u32>>),
}

/// 古い世代 `old` から新しい世代 `new` への差し替え `update` で、ガターを描き直す表示行。行の位置が
/// ずれなければ、行番号か印の変わった行だけを描き直せばよい。打鍵では、打った行の印が付くか外れる
/// ときの 1 行だけになる（ガターの全体を描き直すと、見えている行の行番号を全部描く）。
///
/// 前提: `update` は `diff_pane(old, …, new, …)` の結果。
#[must_use]
pub fn gutter_redraw(old: &PaneModel, new: &PaneModel, update: &PaneUpdate) -> Redraw {
    // Compact では印を出さないので、切り替えるとどの変更の行の印も変わる。
    if old.compact() != new.compact() || rows_shift(old, new, update) {
        return Redraw::All;
    }
    // 行の位置がずれないので、置き換えた行と装飾の変わった行を、前後の世代の同じ番号で比べる。
    // 装飾の変わった行のうち、文字範囲だけが変わった行はガターに出ない。
    let row = |model: &PaneModel, line: u32| {
        model
            .line(line)
            .map(|view_line| gutter_line(model, line, view_line))
    };
    Redraw::Lines(collect_lines(
        update
            .line_map
            .replaced_new()
            .chain(update.decoration_changed.iter().cloned().flatten())
            .filter(|&line| row(old, line) != row(new, line)),
    ))
}

/// 行番号 `max_number` までを出すのに確保する桁数（`MIN_GUTTER_DIGITS` 以上）。
#[must_use]
pub const fn gutter_digits(max_number: u32) -> u32 {
    let digits = match max_number.checked_ilog10() {
        Some(log) => log + 1,
        None => 1,
    };
    if digits < MIN_GUTTER_DIGITS {
        MIN_GUTTER_DIGITS
    } else {
        digits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DetailedLineRangeMapping, LineRange, LinesDiff};
    use crate::text::LineIndex;
    use crate::view::project_side_by_side;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// 左 "a b c d"、右 "a B c d e"（2 行目の書き換えと、末尾の追加）。
    fn panes() -> (PaneModel, PaneModel) {
        let original = utf16("a\nb\nc\nd");
        let modified = utf16("a\nB\nc\nd\ne");
        let diff = LinesDiff {
            changes: vec![
                DetailedLineRangeMapping {
                    original: LineRange::new(2, 3),
                    modified: LineRange::new(2, 3),
                    inner_changes: None,
                },
                DetailedLineRangeMapping {
                    original: LineRange::new(5, 5),
                    modified: LineRange::new(5, 6),
                    inner_changes: None,
                },
            ],
            hit_timeout: false,
        };
        project_side_by_side(
            &diff,
            &LineIndex::new(&original),
            &LineIndex::new(&modified),
        )
        .into_panes()
    }

    #[test]
    fn 書き換えた行は左に削除の印と右に追加の印が付く() {
        let (left, right) = panes();
        let signs = |model: &PaneModel| {
            diff_gutter(model, 1..model.line_count() + 2)
                .into_iter()
                .map(|line| (line.number, line.sign))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            signs(&left),
            [
                (1, None),
                (2, Some(ChangeSign::Removed)),
                (3, None),
                (4, None)
            ]
        );
        assert_eq!(
            signs(&right),
            [
                (1, None),
                (2, Some(ChangeSign::Inserted)),
                (3, None),
                (4, None),
                (5, Some(ChangeSign::Inserted))
            ]
        );
    }

    #[test]
    fn 末尾のすき間と範囲の外の行は出さない() {
        let (left, _) = panes();
        // 左は 4 行で、右の 5 行目の分の末尾のすき間がある。
        assert_eq!(left.trailing_gap(), 1);
        let lines: Vec<u32> = diff_gutter(&left, 0..9)
            .iter()
            .map(|line| line.line)
            .collect();
        assert_eq!(lines, [1, 2, 3, 4]);
        assert_eq!(diff_gutter(&left, 5..6), []);
        assert_eq!(diff_gutter(&left, 3..4)[0].number, 3);
    }

    #[test]
    fn 印は純粋な追加と削除ではその側にだけ付く() {
        assert_eq!(
            ChangeSign::of(LineKind::Deleted, Side::Original),
            Some(ChangeSign::Removed)
        );
        assert_eq!(
            ChangeSign::of(LineKind::Inserted, Side::Modified),
            Some(ChangeSign::Inserted)
        );
        assert_eq!(ChangeSign::of(LineKind::Unchanged, Side::Modified), None);
        assert_eq!(
            ChangeSign::Removed.line_background(),
            ColorRole::RemovedLineBackground
        );
    }

    #[test]
    fn 桁数は最小の桁数より小さくならない() {
        assert_eq!(gutter_digits(0), MIN_GUTTER_DIGITS);
        assert_eq!(gutter_digits(9), MIN_GUTTER_DIGITS);
        assert_eq!(gutter_digits(999), 3);
        assert_eq!(gutter_digits(1_000), 4);
        assert_eq!(gutter_digits(20_000), 5);
        assert_eq!(gutter_digits(u32::MAX), 10);
    }
}
