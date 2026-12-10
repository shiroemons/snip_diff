//! 変更箇所の移動（次の変更 / 前の変更。F7 / ⇧F7）と、移った先の読み上げの文（設計書 13 章）。
//!
//! 移動先は、差分の結果の変更のまとまり（ハンク）の並びから決める。表示の上端の段は、左右の段が
//! そろった Side by Side の表示モデルから求める。

use std::ops::Range;

use super::model::{Side, SideBySideModel};
use crate::diff::DetailedLineRangeMapping;

/// 変更のまとまり 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// 左の行の範囲（1 始まり、終わりは含まない）。削除がなければ空で、`start` はすき間の直後の行。
    pub original: Range<u32>,
    /// 右の行の範囲。追加がなければ空。
    pub modified: Range<u32>,
    /// 先頭の段。左右の段はそろっているので、どちらのペインでも同じ段に当たる。
    pub top_row: u32,
}

impl Hunk {
    /// 削除した行の数（左にだけある行）。
    #[must_use]
    pub const fn removed(&self) -> u32 {
        self.original.end - self.original.start
    }

    /// 追加した行の数（右にだけある行）。
    #[must_use]
    pub const fn added(&self) -> u32 {
        self.modified.end - self.modified.start
    }

    /// `side` の側の行の範囲。
    #[must_use]
    pub const fn lines(&self, side: Side) -> &Range<u32> {
        match side {
            Side::Original => &self.original,
            Side::Modified => &self.modified,
        }
    }
}

/// 差分の結果の変更から、移動に使うまとまりの並びを作る。
#[must_use]
pub fn hunks(changes: &[DetailedLineRangeMapping], model: &SideBySideModel) -> Vec<Hunk> {
    changes
        .iter()
        .map(|change| {
            let original = change.original.start..change.original.end_exclusive;
            let modified = change.modified.start..change.modified.end_exclusive;
            // 行のある側の先頭の段で決める。行のない側のすき間は、前の変更のすき間と続いている
            // ことがあり、その先頭はこのまとまりの先頭とは限らない。
            let top_row = [(Side::Original, &original), (Side::Modified, &modified)]
                .into_iter()
                .filter(|(_, lines)| !lines.is_empty())
                .map(|(side, lines)| model.pane(side).row_of_line(lines.start))
                .min()
                .unwrap_or_else(|| model.original().gap_start_row(original.start));
            Hunk {
                original,
                modified,
                top_row,
            }
        })
        .collect()
}

/// 移動の向き。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Next,
    Previous,
}

/// 移動の起点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// 直前に移ったまとまり（添字）。移った後にカーソルを動かしていないときに使う。行のない側では
    /// カーソルがすき間の直後の行にあり、段から探すと同じまとまりへ戻ってしまうため。
    Hunk(usize),
    /// カーソルのある段。
    Row(u32),
}

/// 移る先のまとまりの添字。末尾の次は先頭に、先頭の前は末尾に回る。まとまりがなければ `None`。
///
/// 段から探すときは、次はカーソルより下で始まる最初のまとまり、前はカーソルより上で始まる最後の
/// まとまりとする（カーソルがまとまりの途中にあれば、そのまとまりの先頭へ戻る）。
#[must_use]
pub fn step(hunks: &[Hunk], from: Anchor, direction: Direction) -> Option<usize> {
    let count = hunks.len();
    if count == 0 {
        return None;
    }
    let index = match (from, direction) {
        (Anchor::Hunk(index), Direction::Next) => (index + 1) % count,
        (Anchor::Hunk(index), Direction::Previous) => (index + count - 1) % count,
        (Anchor::Row(row), Direction::Next) => {
            let below = hunks.partition_point(|hunk| hunk.top_row <= row);
            if below == count { 0 } else { below }
        }
        (Anchor::Row(row), Direction::Previous) => hunks
            .partition_point(|hunk| hunk.top_row < row)
            .checked_sub(1)
            .unwrap_or(count - 1),
    };
    Some(index)
}

/// 移った先の読み上げの文。例: 「変更 2/5: 削除 2 行、追加 3 行」。0 行の側は言わない。
/// `index` が範囲外なら `None`。
#[must_use]
pub fn announcement(hunks: &[Hunk], index: usize) -> Option<String> {
    let hunk = hunks.get(index)?;
    let parts: Vec<String> = [("削除", hunk.removed()), ("追加", hunk.added())]
        .into_iter()
        .filter(|&(_, lines)| lines > 0)
        .map(|(label, lines)| format!("{label} {lines} 行"))
        .collect();
    Some(format!(
        "変更 {}/{}: {}",
        index + 1,
        hunks.len(),
        parts.join("、")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{LineRange, LinesDiff};
    use crate::text::LineIndex;
    use crate::view::project_side_by_side;

    fn change(original: Range<u32>, modified: Range<u32>) -> DetailedLineRangeMapping {
        DetailedLineRangeMapping {
            original: LineRange::new(original.start, original.end),
            modified: LineRange::new(modified.start, modified.end),
            inner_changes: None,
        }
    }

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// 左右のテキストと変更から、Side by Side の表示モデルとまとまりを作る。
    fn hunks_of(left: &str, right: &str, changes: Vec<DetailedLineRangeMapping>) -> Vec<Hunk> {
        let (left, right) = (utf16(left), utf16(right));
        let diff = LinesDiff {
            changes,
            hit_timeout: false,
        };
        let model = project_side_by_side(&diff, &LineIndex::new(&left), &LineIndex::new(&right));
        hunks(&diff.changes, &model)
    }

    fn at_rows(rows: &[u32]) -> Vec<Hunk> {
        rows.iter()
            .map(|&top_row| Hunk {
                original: 1..1,
                modified: 1..1,
                top_row,
            })
            .collect()
    }

    #[test]
    fn 書き換え_削除_追加の先頭の段は左右でそろった段になる() {
        // 左 a b c d e / 右 a B c e x: 2 行目の書き換え、4 行目の削除、末尾の追加。
        let hunks = hunks_of(
            "a\nb\nc\nd\ne",
            "a\nB\nc\ne\nx",
            vec![change(2..3, 2..3), change(4..5, 4..4), change(6..6, 5..6)],
        );
        let tops: Vec<u32> = hunks.iter().map(|hunk| hunk.top_row).collect();
        // 段は 0 始まり。削除の後ろは右にすき間が 1 段入るので、追加は段 5 に来る。
        assert_eq!(tops, [1, 3, 5]);
        assert_eq!((hunks[1].removed(), hunks[1].added()), (1, 0));
        assert_eq!(hunks[2].lines(Side::Original), &(6..6));
    }

    #[test]
    fn 次と前は端で反対の端に回る() {
        let hunks = at_rows(&[3, 10, 20]);
        assert_eq!(step(&hunks, Anchor::Hunk(2), Direction::Next), Some(0));
        assert_eq!(step(&hunks, Anchor::Hunk(0), Direction::Previous), Some(2));
        assert_eq!(step(&hunks, Anchor::Row(25), Direction::Next), Some(0));
        assert_eq!(step(&hunks, Anchor::Row(0), Direction::Previous), Some(2));
    }

    #[test]
    fn 段から探すとカーソルの位置のまとまりは次に含めず_前は先頭へ戻る() {
        let hunks = at_rows(&[3, 10, 20]);
        assert_eq!(step(&hunks, Anchor::Row(0), Direction::Next), Some(0));
        // まとまりの先頭の段にいるときの次は、その次のまとまり。
        assert_eq!(step(&hunks, Anchor::Row(10), Direction::Next), Some(2));
        assert_eq!(step(&hunks, Anchor::Row(10), Direction::Previous), Some(0));
        // まとまりの途中にいるときの前は、そのまとまりの先頭。
        assert_eq!(step(&hunks, Anchor::Row(12), Direction::Previous), Some(1));
    }

    #[test]
    fn まとまりがなければ移らない() {
        assert_eq!(step(&[], Anchor::Row(0), Direction::Next), None);
        assert_eq!(announcement(&[], 0), None);
    }

    #[test]
    fn 読み上げの文は0行の側を言わない() {
        let hunks = vec![
            Hunk {
                original: 2..4,
                modified: 2..5,
                top_row: 1,
            },
            Hunk {
                original: 7..7,
                modified: 8..9,
                top_row: 8,
            },
        ];
        assert_eq!(
            announcement(&hunks, 0).as_deref(),
            Some("変更 1/2: 削除 2 行、追加 3 行")
        );
        assert_eq!(
            announcement(&hunks, 1).as_deref(),
            Some("変更 2/2: 追加 1 行")
        );
    }
}
