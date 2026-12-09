//! 古い世代の位置を新しい世代の位置に写す: 差分を計算し直したときに、選択とスクロール位置を保つ（設計書 4 章）。

use std::ops::Range;

use crate::diff::Position;

use super::model::{PaneModel, RowHit};
use super::update::{LineMap, PaneText};

/// 古いペインのテキストのオフセット `offset` を、新しいペインのテキストのオフセットに写す。
///
/// - 中身の変わらなかった行の中は、同じ行の同じ列に写す。
/// - 置き換わった行の中は、置き換わった範囲の中の同じ順番の行（範囲より後ろなら最後の行）の、
///   同じ列（行の長さで頭打ち）に写す。1 行の中を打ち直したときに、選択が同じ行に残るようにするため。
/// - 置き換わった範囲が空（行が消えた）なら、直後の行の先頭（なければテキストの末尾）に写す。
///
/// オフセットは UTF-16 のコードユニットで、`map` は `diff_pane` が返したもの。
#[must_use]
pub fn map_offset(map: &LineMap, old: PaneText<'_>, new: PaneText<'_>, offset: usize) -> usize {
    let position = old.index.position_of_offset(offset);
    if let Some(line) = map.kept_line(position.line) {
        return new.index.offset_of_position(Position { line, ..position });
    }
    let replaced = map.replaced_new();
    if !replaced.is_empty() {
        let line = (replaced.start + (position.line - map.prefix() - 1)).min(replaced.end - 1);
        return new.index.offset_of_position(Position { line, ..position });
    }
    if map.suffix() > 0 {
        new.index.line_start(replaced.start)
    } else {
        new.index.text_len()
    }
}

/// 古いペインの選択範囲を新しいペインに写す（両端を `map_offset` で写す）。
#[must_use]
pub fn map_range(
    map: &LineMap,
    old: PaneText<'_>,
    new: PaneText<'_>,
    range: Range<usize>,
) -> Range<usize> {
    let start = map_offset(map, old, new, range.start);
    let end = map_offset(map, old, new, range.end).max(start);
    start..end
}

/// 古い世代の段 `row`（スクロール位置の表示先頭など）を、新しい世代の段に写す。
///
/// 行の段はその行（`LineMap::nearest_new_line` で写した行）の段に、すき間の中の段は写した行の直前の
/// すき間の中の同じ段（新しいすき間が短ければその最後の段、すき間がなくなれば行の段）に写す。
/// 戻り値は新しい世代の全体の段数より小さい。
///
/// Side by Side では左右の段がそろっているので、どちらのペインで写しても新しい段は左右で使える。
/// 片側だけテキストが変わったときは、変わらなかった側で写すと、その側の行が動かない。
#[must_use]
pub fn map_row(map: &LineMap, old: &PaneModel, new: &PaneModel, row: u32) -> u32 {
    let last_row = new.total_rows().saturating_sub(1);
    let mapped = match old.hit_row(row) {
        RowHit::Line(line) => new.row_of_line(map.nearest_new_line(line)),
        RowHit::Gap { before, offset } => {
            let new_before = if before > old.line_count() {
                new.line_count() + 1
            } else {
                map.nearest_new_line(before)
            };
            match new.gap_before(new_before) {
                0 => new.row_of_line(new_before),
                gap => new.gap_start_row(new_before) + offset.min(gap - 1),
            }
        }
        RowHit::PastEnd => last_row,
    };
    mapped.min(last_row)
}
