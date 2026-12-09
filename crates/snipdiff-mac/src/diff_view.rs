//! 差分ペインの描画と、行の位置の計算（設計書 4・5 章）。
//!
//! 表示モデルと描画命令は core の `view` が作る。ここでは命令を矩形に直して塗るだけにする。
//! 色は命令の役割から `Palette` で引く。
//!
//! 行の y は「段 × 行の高さ」ではなく、実際の行の矩形（line fragment の used rect）から取る。
//! 非連続レイアウトでは、まだレイアウトしていない上の部分の高さが推定になり、推定には
//! すき間（段落の前後の間隔）が入らないため、段から計算すると文字と背景がずれる。

use std::ops::Range;
use std::sync::Arc;

use objc2_app_kit::{NSBezierPath, NSColor, NSGraphicsContext, NSLayoutManager, NSTextContainer};
use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize};
use snipdiff_core::text::LineIndex;
use snipdiff_core::view::{
    BackgroundCommand, ColorRole, DrawList, DrawOptions, LineKind, PaneModel, PaneText,
    RenderWhitespace, Side, ViewLine, WhitespaceKind, draw_pane,
};

use crate::colors::Palette;
use crate::ffi::diff_layout as layout_ffi;

/// すき間の斜線の間隔（pt）。Monaco の `diagonalFill` は 8px 四方の繰り返しの中に 2 本の帯を持ち、
/// 横に測ると 8px ごとに 1 本になる。
const DIAGONAL_STEP: f64 = 8.0;
/// 斜線の太さ（pt）。帯の幅は 8px の 12.5% を 45 度で測った値（約 1.4px）。
const DIAGONAL_WIDTH: f64 = 1.4;
/// 空の範囲の印の幅（Monaco の `diff-range-empty`）。
const EMPTY_RANGE_WIDTH: f64 = 3.0;
/// 空白の印（·）の半径。
const DOT_RADIUS: f64 = 1.0;

/// 現行の既定の描画の設定（renderWhitespace は all、tabSize は 4）。
pub(crate) const DEFAULT_DRAW_OPTIONS: DrawOptions = DrawOptions {
    render_whitespace: RenderWhitespace::All,
    tab_size: 4,
};

/// 差分ペイン 1 枚の、ある世代の表示のデータ。
///
/// 世代ごとに丸ごと差し替え、読む側は `Rc` を複製して使う。AppKit を呼んでいる間に
/// `RefCell` の借用を持たないため（設計書 6 章の 1 の再入の決まり）。
#[derive(Debug)]
pub(crate) struct PaneRender {
    pub(crate) model: PaneModel,
    pub(crate) text: Arc<[u16]>,
    pub(crate) index: LineIndex,
}

impl PaneRender {
    /// 空のテキスト（空の行が 1 行だけ）の表示のデータ。
    pub(crate) fn empty(side: Side) -> Self {
        let text: Arc<[u16]> = Arc::from([]);
        let index = LineIndex::new(&text);
        let line = ViewLine {
            line: 1,
            kind: LineKind::Unchanged,
            gap_before: 0,
            char_ranges: Vec::new(),
        };
        Self {
            model: PaneModel::new(side, vec![line], 0),
            text,
            index,
        }
    }

    pub(crate) fn pane_text(&self) -> PaneText<'_> {
        PaneText::new(&self.text, &self.index)
    }

    /// `offset` の文字を含む行の前のすき間の段数。`offset` が行頭でなければ 0。
    pub(crate) fn gap_rows_before(&self, offset: usize) -> u32 {
        let line = self.index.line_of_offset(offset);
        if self.index.line_start(line) == offset {
            self.model.gap_before(line)
        } else {
            0
        }
    }

    /// `offset` の文字を含む行の後ろのすき間の段数。最後の行の後ろにだけ、末尾のすき間を入れる。
    pub(crate) fn gap_rows_after(&self, offset: usize) -> u32 {
        let last = self.index.line_count();
        if self.index.line_of_offset(offset) == last {
            self.model.trailing_gap()
        } else {
            0
        }
    }

    /// 表示行の範囲（1 始まり、`end` は含まない）の文字の範囲。末尾のすき間（`line_count() + 1`）は
    /// 最後の行として扱う。
    pub(crate) fn chars_of_lines(&self, lines: &Range<u32>) -> NSRange {
        let count = self.index.line_count();
        let first = lines.start.clamp(1, count);
        let last = lines.end.saturating_sub(1).clamp(first, count);
        let start = self.index.line_start(first);
        let end = self.index.line_range_with_eol(last).end;
        NSRange::new(start, end - start)
    }

    /// 文字の範囲に掛かる表示行の範囲。最後の行に掛かるときは、末尾のすき間まで含める。
    fn lines_for(&self, chars: NSRange) -> Range<u32> {
        let first = self.index.line_of_offset(chars.location);
        let last = self.index.line_of_offset(chars.end());
        let end = if last == self.index.line_count() {
            last + 2
        } else {
            last + 1
        };
        first..end
    }

    fn draw_list(&self, chars: NSRange, options: DrawOptions) -> DrawList {
        draw_pane(
            &self.model,
            self.pane_text(),
            self.lines_for(chars),
            &[],
            options,
        )
    }
}

/// 差分ペインの中の位置の計算。座標はテキストビューの座標（上から下へ y が増える）。
#[derive(Debug)]
pub(crate) struct Geometry<'a> {
    pub(crate) render: &'a PaneRender,
    pub(crate) layout: &'a NSLayoutManager,
    pub(crate) container: &'a NSTextContainer,
    /// テキストコンテナの原点。
    pub(crate) origin: NSPoint,
    pub(crate) line_height: f64,
}

impl Geometry<'_> {
    fn rows_height(&self, rows: u32) -> f64 {
        f64::from(rows) * self.line_height
    }

    /// 表示行 `line` の文字が載る段の上端の y。すき間はこの上（段落の前の間隔）にある。
    pub(crate) fn line_top(&self, line: u32) -> f64 {
        let render = self.render;
        let start = render.index.line_start(line.min(render.index.line_count()));
        // 末尾の空の行にはグリフがないので、最後の改行の後ろの extra line fragment を使う。
        let used = if start < render.text.len() {
            let glyph = self.layout.glyphIndexForCharacterAtIndex(start);
            layout_ffi::line_used_rect(self.layout, glyph)
        } else {
            self.layout.extraLineFragmentUsedRect()
        };
        self.origin.y + used.origin.y
    }

    /// 表示行 `line` の前のすき間（末尾のすき間は `line_count() + 1`）の上端の y。
    fn gap_top(&self, before_line: u32, rows: u32) -> f64 {
        let count = self.render.index.line_count();
        if before_line > count {
            self.line_top(count) + self.line_height
        } else {
            self.line_top(before_line) - self.rows_height(rows)
        }
    }

    /// 文字の範囲のグリフの矩形。
    fn chars_rect(&self, chars: Range<usize>) -> NSRect {
        let glyphs = layout_ffi::glyph_range_for_chars(
            self.layout,
            NSRange::new(chars.start, chars.end - chars.start),
        );
        let rect = self
            .layout
            .boundingRectForGlyphRange_inTextContainer(glyphs, self.container);
        NSRect::new(
            NSPoint::new(rect.origin.x + self.origin.x, rect.origin.y + self.origin.y),
            rect.size,
        )
    }

    /// y の位置にある段（小数）。スクロール同期で、表示の上端の段を求めるのに使う。
    pub(crate) fn row_at_y(&self, y: f64) -> f64 {
        let render = self.render;
        // 空かどうかはテキストで見る。numberOfGlyphs は全文のグリフを作らせるので、連続
        // レイアウトでは差し替えのたびに 2 万行で約 30ms かかる。
        let line = if render.text.is_empty() {
            1
        } else {
            let point = NSPoint::new(0.0, y - self.origin.y);
            let glyph = self
                .layout
                .glyphIndexForPoint_inTextContainer(point, self.container);
            render
                .index
                .line_of_offset(self.layout.characterIndexForGlyphAtIndex(glyph))
        };
        // すき間は直後の行の段落の前の間隔なので、すき間の中の y は行の上端より上（差が負）になる。
        f64::from(render.model.row_of_line(line)) + (y - self.line_top(line)) / self.line_height
    }

    /// 段（小数）の上端の y。すき間の中の段は直後の行から、末尾のすき間は最後の行から測る。
    pub(crate) fn y_of_row(&self, row: f64) -> f64 {
        let model = &self.render.model;
        let line = model.line_at_row(floor_row(row));
        (row - f64::from(model.row_of_line(line))).mul_add(self.line_height, self.line_top(line))
    }

    /// 段（小数）の行の文字の範囲。スクロールの前に、この範囲をレイアウトしておく。
    pub(crate) fn chars_at_row(&self, row: f64) -> NSRange {
        let line = self.render.model.line_at_row(floor_row(row));
        self.render.chars_of_lines(&(line..line + 1))
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "段は 0 以上で u32 に収まる。浮動小数から整数への as は範囲外を飽和させる"
)]
const fn floor_row(row: f64) -> u32 {
    row.floor() as u32
}

/// 描画の 1 回分に要るもの。
#[derive(Debug)]
pub(crate) struct DrawContext<'a> {
    pub(crate) geometry: Geometry<'a>,
    pub(crate) palette: &'a Palette,
    pub(crate) options: DrawOptions,
    /// テキストビューの幅。行の背景とすき間は、この幅いっぱいに塗る。
    pub(crate) view_width: f64,
}

impl DrawContext<'_> {
    fn full_width(&self, top: f64, height: f64) -> NSRect {
        NSRect::new(NSPoint::new(0.0, top), NSSize::new(self.view_width, height))
    }

    fn fill(&self, rect: NSRect, role: ColorRole) {
        self.palette.color(role).setFill();
        NSBezierPath::fillRect(rect);
    }
}

/// 背景（行の背景・文字範囲・空の範囲の印・すき間の斜線）を描く。文字より先に描く。
pub(crate) fn draw_background(context: &DrawContext<'_>, glyphs: NSRange) {
    let geometry = &context.geometry;
    let chars = layout_ffi::char_range_for_glyphs(geometry.layout, glyphs);
    let list = geometry.render.draw_list(chars, context.options);
    let height = geometry.line_height;
    for command in &list.backgrounds {
        match command {
            BackgroundCommand::LineBackground { line, role, .. } => {
                context.fill(context.full_width(geometry.line_top(*line), height), *role);
            }
            BackgroundCommand::TextBackground {
                line,
                range,
                to_line_end,
                role,
                ..
            } => {
                let glyph_rect = geometry.chars_rect(range.clone());
                let width = if *to_line_end {
                    context.view_width - glyph_rect.origin.x
                } else {
                    glyph_rect.size.width
                };
                let rect = NSRect::new(
                    NSPoint::new(glyph_rect.origin.x, geometry.line_top(*line)),
                    NSSize::new(width, height),
                );
                context.fill(rect, *role);
            }
            BackgroundCommand::EmptyRangeMarker {
                line, offset, role, ..
            } => {
                let x = geometry.chars_rect(*offset..*offset).origin.x;
                let rect = NSRect::new(
                    NSPoint::new(x, geometry.line_top(*line)),
                    NSSize::new(EMPTY_RANGE_WIDTH, height),
                );
                context.fill(rect, *role);
            }
            BackgroundCommand::GapFill {
                before_line,
                rows,
                role,
                ..
            } => {
                let top = geometry.gap_top(*before_line, *rows);
                let rect = context.full_width(top, geometry.rows_height(*rows));
                fill_diagonal(rect, context.palette.color(*role));
            }
        }
    }
}

/// すき間を斜線（／）で塗る。
fn fill_diagonal(rect: NSRect, color: &NSColor) {
    NSGraphicsContext::saveGraphicsState_class();
    NSBezierPath::clipRect(rect);
    color.setStroke();
    let path = NSBezierPath::bezierPath();
    path.setLineWidth(DIAGONAL_WIDTH);
    let top = rect.origin.y;
    let height = rect.size.height;
    let right = rect.origin.x + rect.size.width;
    // テキストビューは上から下へ y が増えるので、(x, 下端) から (x + 高さ, 上端) へ引くと「／」になる。
    // 左端より高さの分だけ手前から並べて、矩形の全体を覆う。
    let starts = std::iter::successors(Some(rect.origin.x - height), |x| Some(x + DIAGONAL_STEP));
    for x in starts.take_while(|&x| x < right) {
        path.moveToPoint(NSPoint::new(x, top + height));
        path.lineToPoint(NSPoint::new(x + height, top));
    }
    path.stroke();
    NSGraphicsContext::restoreGraphicsState_class();
}

/// 空白の印（スペースは ·、タブは次のタブ位置まで伸ばした →）を描く。
///
/// 印は 1 回の描画でまとめて 1 本のパスにし、塗りと線を 1 回ずつで済ませる。
pub(crate) fn draw_whitespace(context: &DrawContext<'_>, glyphs: NSRange) {
    let geometry = &context.geometry;
    let chars = layout_ffi::char_range_for_glyphs(geometry.layout, glyphs);
    let list = geometry.render.draw_list(chars, context.options);
    if list.whitespace.is_empty() {
        return;
    }
    let dots = NSBezierPath::bezierPath();
    let arrows = NSBezierPath::bezierPath();
    for mark in &list.whitespace {
        let cell = geometry.chars_rect(mark.offset..mark.offset + 1);
        let center_y = geometry.line_top(mark.line) + geometry.line_height / 2.0;
        match mark.kind {
            WhitespaceKind::Space => {
                let center_x = cell.origin.x + cell.size.width / 2.0;
                dots.appendBezierPathWithOvalInRect(NSRect::new(
                    NSPoint::new(center_x - DOT_RADIUS, center_y - DOT_RADIUS),
                    NSSize::new(DOT_RADIUS * 2.0, DOT_RADIUS * 2.0),
                ));
            }
            WhitespaceKind::Tab => {
                let start = cell.origin.x + 2.0;
                let end = cell.origin.x + cell.size.width - 2.0;
                arrows.moveToPoint(NSPoint::new(start, center_y));
                arrows.lineToPoint(NSPoint::new(end, center_y));
                arrows.moveToPoint(NSPoint::new(end - 3.0, center_y - 3.0));
                arrows.lineToPoint(NSPoint::new(end, center_y));
                arrows.lineToPoint(NSPoint::new(end - 3.0, center_y + 3.0));
            }
        }
    }
    let color = context.palette.color(ColorRole::Whitespace);
    color.setFill();
    dots.fill();
    color.setStroke();
    arrows.stroke();
}

#[cfg(test)]
mod tests {
    use super::*;
    use snipdiff_core::view::project_side_by_side;

    fn utf16(text: &str) -> Arc<[u16]> {
        text.encode_utf16().collect()
    }

    #[test]
    fn 空のペインは空の行が_1_行だけ() {
        let render = PaneRender::empty(Side::Original);
        assert_eq!(render.index.line_count(), 1);
        assert_eq!(render.chars_of_lines(&(1..3)), NSRange::new(0, 0));
    }

    #[test]
    fn 行の範囲の文字は改行まで含み_末尾のすき間は最後の行になる() {
        let text = utf16("a\nbb\nccc");
        let index = LineIndex::new(&text);
        let lines = (1..=3).map(ViewLine::unchanged).collect();
        let render = PaneRender {
            model: PaneModel::new(Side::Original, lines, 2),
            text,
            index,
        };
        assert_eq!(render.chars_of_lines(&(2..3)), NSRange::new(2, 3));
        // 4 は末尾のすき間（line_count + 1）。
        assert_eq!(render.chars_of_lines(&(3..5)), NSRange::new(5, 3));
        assert_eq!(render.gap_rows_after(6), 2);
        assert_eq!(render.gap_rows_after(1), 0);
    }

    #[test]
    fn すき間は行頭の文字にだけ付く() {
        let original = utf16("a\nb");
        let modified = utf16("a\nx\ny\nb");
        let original_index = LineIndex::new(&original);
        let modified_index = LineIndex::new(&modified);
        let diff = snipdiff_core::diff::LinesDiff {
            changes: vec![snipdiff_core::diff::DetailedLineRangeMapping {
                original: snipdiff_core::diff::LineRange::new(2, 2),
                modified: snipdiff_core::diff::LineRange::new(2, 4),
                inner_changes: None,
            }],
            hit_timeout: false,
        };
        let (left, _) = project_side_by_side(&diff, &original_index, &modified_index).into_panes();
        let render = PaneRender {
            model: left,
            text: original,
            index: original_index,
        };
        // 左の 2 行目（"b"、オフセット 2）の前に、右の 2 行分の空きが入る。
        assert_eq!(render.gap_rows_before(2), 2);
        assert_eq!(render.gap_rows_before(1), 0);
    }
}
