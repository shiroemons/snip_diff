//! 変更箇所の移動（次の変更 / 前の変更。F7 / ⇧F7）と、移った先の読み上げの文（設計書 13 章）。
//!
//! 移動先は、差分の結果の変更のまとまり（ハンク）の並びから決める。まとまりの並びは射影
//! （`project`）が表示の形と折りたたみに合わせて作る。

use std::ops::Range;

use super::model::Side;

/// 変更のまとまり 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// 左の行の範囲（1 始まり、終わりは含まない）。削除がなければ空で、`start` はすき間の直後の行。
    pub original: Range<u32>,
    /// 右の行の範囲。追加がなければ空。
    pub modified: Range<u32>,
    /// 移った先でカーソルを置く表示行（左の差分ペイン、右の差分ペインの順）。その側に行がなければ、
    /// すき間の直後の表示行（末尾の後ろなら表示行の数 + 1）。Unified では 2 つとも、1 枚のペインで
    /// まとまりの最初の行。
    pub starts: [u32; 2],
    /// 先頭の段。Side by Side の左右の段はそろっているので、どちらのペインでも同じ段に当たる。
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

    /// `side` の差分ペインで、移った先でカーソルを置く表示行。
    #[must_use]
    pub const fn start(&self, side: Side) -> u32 {
        match side {
            Side::Original => self.starts[0],
            Side::Modified => self.starts[1],
        }
    }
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
    use crate::diff::{DetailedLineRangeMapping, LineRange, LinesDiff};
    use crate::view::{Layout, SideText, project};

    fn change(original: Range<u32>, modified: Range<u32>) -> DetailedLineRangeMapping {
        DetailedLineRangeMapping {
            original: LineRange::new(original.start, original.end),
            modified: LineRange::new(modified.start, modified.end),
            inner_changes: None,
        }
    }

    fn text(text: &str) -> SideText {
        SideText::new(text.encode_utf16().collect())
    }

    /// 左右のテキストと変更から、表示の形 `layout` のまとまりを作る（折りたたまない）。
    fn hunks_of(
        left: &str,
        right: &str,
        changes: Vec<DetailedLineRangeMapping>,
        layout: Layout,
    ) -> Vec<Hunk> {
        let diff = LinesDiff {
            changes,
            hit_timeout: false,
        };
        project(&diff, &text(left), &text(right), layout, &[], None).hunks
    }

    fn at_rows(rows: &[u32]) -> Vec<Hunk> {
        rows.iter()
            .map(|&top_row| Hunk {
                original: 1..1,
                modified: 1..1,
                starts: [1, 1],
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
            Layout::SideBySide,
        );
        let tops: Vec<u32> = hunks.iter().map(|hunk| hunk.top_row).collect();
        // 段は 0 始まり。削除の後ろは右にすき間が 1 段入るので、追加は段 5 に来る。
        assert_eq!(tops, [1, 3, 5]);
        assert_eq!((hunks[1].removed(), hunks[1].added()), (1, 0));
        // 行のない側は、すき間の直後の表示行（末尾の後ろなら表示行の数 + 1）。
        assert_eq!(hunks[1].start(Side::Modified), 4);
        assert_eq!(hunks[2].start(Side::Original), 6);
    }

    #[test]
    fn unifiedではまとまりの最初の行に移る() {
        // Unified の並び: a, b(削除), B(追加), c, d(削除), e, x(追加)。
        let hunks = hunks_of(
            "a\nb\nc\nd\ne",
            "a\nB\nc\ne\nx",
            vec![change(2..3, 2..3), change(4..5, 4..4), change(6..6, 5..6)],
            Layout::Unified,
        );
        let starts: Vec<[u32; 2]> = hunks.iter().map(|hunk| hunk.starts).collect();
        assert_eq!(starts, [[2, 2], [5, 5], [7, 7]]);
        let tops: Vec<u32> = hunks.iter().map(|hunk| hunk.top_row).collect();
        assert_eq!(tops, [1, 4, 6]);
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
                starts: [2, 2],
                top_row: 1,
            },
            Hunk {
                original: 7..7,
                modified: 8..9,
                starts: [7, 8],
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
