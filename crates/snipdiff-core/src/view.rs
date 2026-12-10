//! 差分を「見える行 + すき間」の表示モデルに写す射影、表示モデルどうしの差分、古い世代の位置の写し、
//! 描画命令（設計書 4 章・5 章）。
//!
//! 座標の決まり（このモジュールの公開 API で共通）:
//! - 表示行は 1 始まりの番号で表す。番号はペインのテキストの行番号と同じ。ペインのテキストは表示行を
//!   LF でつないだもので、Side by Side ではその側の全文と同じ（表示行の番号 = その側の行番号）。
//! - すき間（空き）はテキストに入れず、行の前の段数で持つ。末尾のすき間は表示行の番号
//!   `line_count() + 1` で表す。
//! - 段（row）は行の高さの単位の縦の位置で、0 始まり。段 r の上端の y は `r × 行の高さ`。
//!   Side by Side の左右は段がそろっている。
//! - テキストの位置は UTF-16 のオフセット（0 始まり、`NSRange` と同じ）。行の中の文字範囲だけは、
//!   行頭からの UTF-16 のオフセット（`CharRange`）。
//!
//! 折りたたみと Unified は段階 2 で足す。そのときは表示行が元の行を飛ばしたり、両側の行を混ぜたりするので、
//! ここの関数は「表示行の番号」と「ペインのテキスト」で動き、Side by Side の行番号と同じだとは仮定しない。

mod draw;
mod gutter;
mod model;
mod navigation;
mod remap;
mod side_by_side;
mod update;
mod whitespace;

#[cfg(test)]
mod tests;

pub use draw::{BackgroundCommand, ColorRole, DrawList, DrawOptions, WhitespaceMark, draw_pane};
pub use gutter::{ChangeSign, GutterLine, MIN_GUTTER_DIGITS, diff_gutter, gutter_digits};
pub use model::{
    CharRange, CharRangeKind, LineKind, PaneModel, RowHit, Side, SideBySideModel, ViewLine,
};
pub use navigation::{Anchor, Direction, Hunk, announcement, hunks, step};
pub use remap::{map_offset, map_range, map_row};
pub use side_by_side::project_side_by_side;
pub use update::{
    LineMap, PaneText, PaneUpdate, SideBySideText, SideBySideUpdate, TextEdit, diff_pane,
    diff_side_by_side,
};
pub use whitespace::{LineWhitespace, RenderWhitespace, WhitespaceKind, line_whitespace};
