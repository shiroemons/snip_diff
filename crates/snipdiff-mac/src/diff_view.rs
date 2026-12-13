//! 差分ペインの描画と、行の位置の計算（設計書 4・5 章）。
//!
//! 表示モデルと描画命令は core の `view` が作る。ここでは命令を矩形に直して塗るだけにする。
//! 色は命令の役割から `Palette` で引く。
//!
//! 行の y は「段 × 行の高さ」ではなく、実際の行の矩形（line fragment の used rect）から取る。
//! 非連続レイアウトでは、まだレイアウトしていない上の部分の高さが推定になり、推定には
//! すき間（段落の前後の間隔）が入らないため、段から計算すると文字と背景がずれる。

use std::cell::OnceCell;
use std::ops::{Range, RangeInclusive};
use std::sync::Arc;

use objc2::runtime::AnyObject;
use objc2_app_kit::{NSBezierPath, NSColor, NSGraphicsContext, NSLayoutManager, NSTextContainer};
use objc2_foundation::{
    NSAttributedStringKey, NSDictionary, NSPoint, NSRange, NSRect, NSSize, NSString,
};
use snipdiff_core::text::LineIndex;
use snipdiff_core::view::{
    BackgroundCommand, ColorRole, DrawList, DrawOptions, Fold, Layout, LineSources, PaneModel,
    PaneText, ProjectedPane, RenderWhitespace, Side, ViewLine, WhitespaceKind, draw_pane,
};

use crate::colors::Palette;
use crate::ffi;
use crate::ffi::diff_layout as layout_ffi;

/// すき間の斜線の間隔（pt）。Monaco の `diagonalFill` は 8px 四方の繰り返しの中に 2 本の帯を持ち、
/// 横に測ると 8px ごとに 1 本になる。
const DIAGONAL_STEP: f64 = 8.0;
/// 斜線の太さ（pt）。帯の幅は 8px の 12.5% を 45 度で測った値（約 1.4px）。
const DIAGONAL_WIDTH: f64 = 1.4;
/// 空の範囲の印の幅（Monaco の `diff-range-empty`）。
const EMPTY_RANGE_WIDTH: f64 = 3.0;
/// Compact の範囲の角丸の半径（現行の DiffEditor.css の `border-radius: 2px`）。
const COMPACT_CORNER_RADIUS: f64 = 2.0;
/// 空白の印（·）の半径。
const DOT_RADIUS: f64 = 1.0;
/// 折りたたみの帯の上下の影の線の太さ（pt）。Monaco の帯は内側の影（`box-shadow: inset 0 ±5px 5px -7px`）で、
/// 縁に 1px ほどの線として見える。
const FOLD_BAND_EDGE: f64 = 1.0;

/// 差分ペイン 1 枚の、ある世代の表示のデータ。
///
/// 世代ごとに丸ごと差し替え、読む側は `Rc` を複製して使う。AppKit を呼んでいる間に
/// `RefCell` の借用を持たないため（設計書 6 章の 1 の再入の決まり）。
#[derive(Debug)]
pub(crate) struct PaneRender {
    pub(crate) model: PaneModel,
    /// ペインのテキスト（表示行を LF でつないだもの）。
    pub(crate) text: Arc<[u16]>,
    pub(crate) index: Arc<LineIndex>,
    /// 表示行と、元にした左右のテキストの行の対応。`None` なら、ペインのテキストはその側の全文。
    /// 色は、`Some` のときだけ表示行から元の行へ引き直す（Unified と折りたたみ）。
    pub(crate) sources: Option<Arc<LineSources>>,
    /// 射影した表示の形。Unified の行番号は 2 列にする。
    pub(crate) layout: Layout,
}

impl PaneRender {
    /// 射影したペイン `pane`（表示の形は `layout`）の表示のデータ。
    pub(crate) fn projected(pane: ProjectedPane, layout: Layout) -> Self {
        Self {
            model: pane.model,
            text: pane.text.text,
            index: pane.text.index,
            sources: pane.sources,
            layout,
        }
    }

    /// 空のテキスト（空の行が 1 行だけ）の表示のデータ。
    pub(crate) fn empty(side: Side) -> Self {
        let text: Arc<[u16]> = Arc::from([]);
        let index = Arc::new(LineIndex::new(&text));
        Self {
            model: PaneModel::new(side, vec![ViewLine::unchanged(side, 1)], 0),
            text,
            index,
            sources: None,
            layout: Layout::SideBySide,
        }
    }

    pub(crate) fn pane_text(&self) -> PaneText<'_> {
        PaneText::new(&self.text, &self.index)
    }

    /// `offset` の文字を含む行の前のすき間の段数。`offset` が行頭でなければ 0。
    ///
    /// 1 行目の前（文書の先頭）は 0 を返す。TextKit は文書の先頭の段落の前の間隔を、いったん
    /// 行の矩形に含めて提案しても最後に捨てるので、テキストビューの上の余白で取る（`edge_rows`）。
    pub(crate) fn gap_rows_before(&self, offset: usize) -> u32 {
        let line = self.index.line_of_offset(offset);
        if line > 1 && self.index.line_start(line) == offset {
            self.model.gap_before(line)
        } else {
            0
        }
    }

    /// `offset` の文字を含む行の後ろのすき間の段数。最後の行の後ろにだけ、末尾のすき間を入れる。
    ///
    /// 最後の行が空なら 0 を返す。その行は文字のない extra line fragment で、TextKit はその後ろの
    /// 間隔を入れないので、テキストビューの下の余白で取る（`edge_rows`）。
    pub(crate) fn gap_rows_after(&self, offset: usize) -> u32 {
        let last = self.index.line_count();
        if !self.ends_with_empty_line() && self.index.line_of_offset(offset) == last {
            self.model.trailing_gap()
        } else {
            0
        }
    }

    /// テキストビューの余白で取るすき間の段数（1 行目の前、空の最後の行の後ろ）。
    pub(crate) fn edge_rows(&self) -> (u32, u32) {
        let bottom = if self.ends_with_empty_line() {
            self.model.trailing_gap()
        } else {
            0
        };
        (self.model.gap_before(1), bottom)
    }

    /// すき間（`before_line` の直前。末尾のすき間は `line_count() + 1`）を、グリフの範囲ごとの描画で
    /// なく、テキストビューの背景として描くか。1 行目の前と、空の最後の行の前後が当たる。前者は
    /// どの行の矩形にも入らず、後者は extra line fragment（グリフがない）の中と後ろにある。
    pub(crate) fn gap_drawn_by_view(&self, before_line: u32) -> bool {
        before_line == 1 || (self.ends_with_empty_line() && before_line >= self.index.line_count())
    }

    /// 2 行以上の文書の、空の最後の行の前後に、テキストビューの背景で描くすき間があるか。
    /// 1 行だけの空の文書は、`draw_edge_gaps` が丸ごと描く。
    fn has_end_gaps(&self) -> bool {
        let count = self.index.line_count();
        count > 1
            && self.ends_with_empty_line()
            && (self.model.gap_before(count) > 0 || self.model.trailing_gap() > 0)
    }

    /// 最後の行に文字がないか（空の文書か、改行で終わる）。その行は extra line fragment になる。
    fn ends_with_empty_line(&self) -> bool {
        self.index.line_start(self.index.line_count()) == self.text.len()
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

    /// `selections` はテキストビューの選択範囲で、空白の表示が「選択範囲だけ」のときだけ使う。
    fn draw_list(
        &self,
        chars: NSRange,
        selections: &[Range<usize>],
        options: DrawOptions,
    ) -> DrawList {
        draw_pane(
            &self.model,
            self.pane_text(),
            self.lines_for(chars),
            selections,
            options,
        )
    }
}

/// 行 `line` の文字が載る部分の上端の y（テキストビューの座標）。`origin_y` はテキストコンテナの
/// 原点の y。入力ペインと差分ペインの両方で、行番号を本文の行に合わせるのにも使う。
pub(crate) fn line_top(
    layout: &NSLayoutManager,
    index: &LineIndex,
    origin_y: f64,
    line: u32,
) -> f64 {
    let start = index.line_start(line.min(index.line_count()));
    // 末尾の空の行にはグリフがないので、最後の改行の後ろの extra line fragment を使う。
    let used = if start < index.text_len() {
        let glyph = layout.glyphIndexForCharacterAtIndex(start);
        layout_ffi::line_used_rect(layout, glyph)
    } else {
        layout.extraLineFragmentUsedRect()
    };
    origin_y + used.origin.y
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
    /// 文字が載る部分の高さ（`LineMetrics::text_height`）。
    pub(crate) text_height: f64,
}

impl Geometry<'_> {
    fn rows_height(&self, rows: u32) -> f64 {
        f64::from(rows) * self.line_height
    }

    /// 表示行 `line` の文字が載る段の上端の y。すき間はこの上（段落の前の間隔）にある。
    pub(crate) fn line_top(&self, line: u32) -> f64 {
        line_top(self.layout, &self.render.index, self.origin.y, line)
    }

    /// 空の最後の行の前後のすき間（テキストビューの背景で描く）の上端の y。なければ `None`。
    /// 末尾までレイアウトが済んでから呼ぶ。
    pub(crate) fn end_gaps_top(&self) -> Option<f64> {
        let render = self.render;
        let count = render.index.line_count();
        render
            .has_end_gaps()
            .then(|| self.gap_top(count, render.model.gap_before(count)))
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

    /// 行 `line` の中の文字の x を求める道具。行ごとに 1 回作り、その行の命令に使い回す。
    fn line_spans(&self, line: u32) -> LineSpans<'_> {
        let index = &self.render.index;
        let start = index.line_start(line);
        let end = index.line_end(line);
        let text_len = self.render.text.len();
        // 終わりの x も引くので、終わりの位置にもグリフ（改行のグリフ）が要る。末尾の改行のない行は、
        // 最後の文字の後ろにグリフがないので 1 文字手前までにする。
        let last = if end < text_len {
            Some(end)
        } else {
            end.checked_sub(1)
        };
        let lookup = last
            .filter(|&last| last >= start && !has_right_to_left(&self.render.text[start..end]))
            .map(|last| {
                let glyph = self.layout.glyphIndexForCharacterAtIndex(start);
                let fragment = layout_ffi::line_fragment_rect(self.layout, glyph);
                let used = layout_ffi::line_used_rect(self.layout, glyph);
                Lookup {
                    chars: start..=last,
                    fragment_x: self.origin.x + fragment.origin.x,
                    middle_y: used.origin.y + used.size.height / 2.0,
                }
            });
        LineSpans {
            geometry: self,
            line,
            lookup,
            drawn: OnceCell::new(),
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

/// 1 行の中の文字の x と幅を求める。
///
/// `boundingRectForGlyphRange` は 1 回ごとに行の全体を処理し、1 万文字の行では 1 回 50〜100µs かかる
/// （空白の多い 1 万文字の行が 10 行あると、空白の印を描くだけでメインスレッドが 2〜3 秒止まった）。
/// グリフの行の中の位置（`locationForGlyphAtIndex`）は 1 回 1µs 以下で引けるので、これから求める。
/// グリフの位置が文字の順に左から並ぶのは右から左の文字を含まない行だけなので、含む行と、行の外に
/// かかる範囲は bounding rect で求める。
struct LineSpans<'g> {
    geometry: &'g Geometry<'g>,
    line: u32,
    /// グリフの位置から求められないときは `None`。
    lookup: Option<Lookup>,
    /// 描いている矩形に横に掛かる文字の位置（`None` は行の全体）。空白の印で初めて要るときに求める。
    drawn: OnceCell<Option<RangeInclusive<usize>>>,
}

#[derive(Debug)]
struct Lookup {
    /// x を引ける文字の位置（行頭から、改行の位置か末尾の文字まで）。
    chars: RangeInclusive<usize>,
    /// 行の line fragment の左端の x（テキストビューの座標）。グリフの位置はここから測る。
    fragment_x: f64,
    /// 行の文字が載る部分の縦の中央（テキストコンテナの座標）。
    middle_y: f64,
}

impl LineSpans<'_> {
    /// 文字の範囲の左端の x と幅（テキストビューの座標）。
    fn span(&self, chars: Range<usize>) -> (f64, f64) {
        if let Some(lookup) = &self.lookup
            && lookup.chars.contains(&chars.start)
            && lookup.chars.contains(&chars.end)
        {
            // 端が絵文字のサロゲートペアや結合文字の途中にあっても、bounding rect と同じくグリフの
            // 区切りまで広げる（グリフの範囲の終わりは、次の区切りの最初のグリフ）。
            let glyphs = layout_ffi::glyph_range_for_chars(
                self.geometry.layout,
                NSRange::new(chars.start, chars.end - chars.start),
            );
            let x = self.x_of(lookup, glyphs.location);
            let right = if glyphs.length == 0 {
                x
            } else {
                self.x_of(lookup, glyphs.end())
            };
            return (x, right - x);
        }
        let rect = self.geometry.chars_rect(chars);
        (rect.origin.x, rect.size.width)
    }

    fn x_of(&self, lookup: &Lookup, glyph: usize) -> f64 {
        lookup.fragment_x + self.geometry.layout.locationForGlyphAtIndex(glyph).x
    }

    /// 文字 `offset` が、描いている矩形 `drawing` に横に掛かるか。分からなければ掛かるとみなす。
    fn is_drawn(&self, offset: usize, drawing: Option<NSRect>) -> bool {
        self.drawn
            .get_or_init(|| drawing.and_then(|drawing| self.chars_between(drawing)))
            .as_ref()
            .is_none_or(|chars| chars.contains(&offset))
    }

    /// 描いている矩形の左端から右端までに掛かる文字の位置。両端の文字は一部だけ掛かることがある。
    fn chars_between(&self, drawing: NSRect) -> Option<RangeInclusive<usize>> {
        let lookup = self.lookup.as_ref()?;
        let geometry = self.geometry;
        let char_at = |x: f64| {
            let point = NSPoint::new(x - geometry.origin.x, lookup.middle_y);
            let glyph = geometry
                .layout
                .glyphIndexForPoint_inTextContainer(point, geometry.container);
            geometry.layout.characterIndexForGlyphAtIndex(glyph)
        };
        Some(char_at(drawing.min().x)..=char_at(drawing.max().x))
    }
}

/// 右から左に書く文字か、右から左を指示する制御文字を含むか。含む行では、グリフの位置が文字の順に
/// 左から並ばない。判定は広めにとる（含むとみなした行は遅い求め方になるだけで、位置は正しい）。
fn has_right_to_left(text: &[u16]) -> bool {
    text.iter().any(|&unit| {
        matches!(
            unit,
            // ヘブライ文字からアラビア文字拡張 A まで（シリア文字、ターナ文字、ンコ文字などを含む）
            0x0590..=0x08FF
                // ヘブライ文字とアラビア文字の表示形
                | 0xFB1D..=0xFDFF
                | 0xFE70..=0xFEFF
                // RLM、RLE、RLO、RLI
                | 0x200F
                | 0x202B
                | 0x202E
                | 0x2067
                // 補助面の右から左の文字（U+10800〜U+10FFF と U+1E800〜U+1EFFF）の上位サロゲート
                | 0xD802..=0xD803
                | 0xD83A..=0xD83B
        )
    })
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
    /// 折りたたみの帯の文字の書式。
    pub(crate) band_attributes: &'a NSDictionary<NSAttributedStringKey, AnyObject>,
    pub(crate) options: DrawOptions,
    /// テキストビューの選択範囲（UTF-16）。空白の表示が「選択範囲だけ」でなければ空。
    pub(crate) selections: &'a [Range<usize>],
    /// テキストビューの幅。行の背景とすき間は、この幅いっぱいに塗る。
    pub(crate) view_width: f64,
    /// いま描いている矩形（テキストビューの座標）。分からなければ `None`。
    pub(crate) drawing: Option<NSRect>,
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

/// 背景（行の背景・文字範囲・空の範囲の印・すき間の斜線・折りたたみの帯）を描く。文字より先に描く。
pub(crate) fn draw_background(context: &DrawContext<'_>, glyphs: NSRange) {
    let geometry = &context.geometry;
    let chars = layout_ffi::char_range_for_glyphs(geometry.layout, glyphs);
    // 空白の印は文字の後に描く（`draw_whitespace`）ので、ここでは求めない。
    let options = DrawOptions {
        render_whitespace: RenderWhitespace::None,
        ..context.options
    };
    let list = geometry.render.draw_list(chars, &[], options);
    let mut spans: Option<LineSpans<'_>> = None;
    for command in &list.backgrounds {
        // 文書の端のすき間は、テキストビューの背景の描画で描く（`draw_edge_gaps`）。
        if gap_line(command).is_some_and(|line| geometry.render.gap_drawn_by_view(line)) {
            continue;
        }
        fill_background(context, &mut spans, command);
    }
}

/// すき間に描く命令（斜線と折りたたみの帯）なら、そのすき間の直後の表示行。
const fn gap_line(command: &BackgroundCommand) -> Option<u32> {
    match command {
        BackgroundCommand::GapFill { before_line, .. }
        | BackgroundCommand::FoldBand { before_line, .. } => Some(*before_line),
        _ => None,
    }
}

/// 文書の端のすき間（`PaneRender::gap_drawn_by_view`）を描く。グリフの範囲ごとの描画とは別に、
/// テキストビューの背景の描画から呼ぶ。
///
/// 空の文書はグリフが 1 つもなく、グリフの範囲ごとの描画が呼ばれないので、行の背景と空の範囲の
/// 印もここで描く。
pub(crate) fn draw_edge_gaps(context: &DrawContext<'_>) {
    let render = context.geometry.render;
    let empty = render.text.is_empty();
    // 空の最後の行の前後のすき間は、末尾までレイアウトが済むまで位置が決まらない（extra line
    // fragment の矩形がまだなく、y が 0 になる）。済むまでは飛ばし、済んだときに描き直させる
    // （`DiffLayoutManager` の layoutManager:didCompleteLayoutForTextContainer:atEnd:）。
    let end_laid_out = context.geometry.layout.firstUnlaidCharacterIndex() >= render.text.len();
    // 描画のたびに（スクロールのたびにも）呼ばれるので、描くものがない端の命令は作らない。
    let top = empty || render.model.gap_before(1) > 0;
    let end = end_laid_out && render.has_end_gaps();
    if !top && !end {
        return;
    }
    let count = render.index.line_count();
    // 端の行の命令だけを作る（各行の命令の前に、その行の直前のすき間の命令が来る）。色の役割は
    // core の描画命令から取る。
    let edges = if count <= 2 {
        [1..count + 2, 0..0]
    } else {
        [
            if top { 1..2 } else { 0..0 },
            if end { count..count + 2 } else { 0..0 },
        ]
    };
    let mut spans: Option<LineSpans<'_>> = None;
    for lines in edges.into_iter().filter(|lines| !lines.is_empty()) {
        let list = draw_pane(
            &render.model,
            render.pane_text(),
            lines,
            &[],
            context.options,
        );
        for command in &list.backgrounds {
            let by_view = gap_line(command).map_or(empty, |line| {
                render.gap_drawn_by_view(line) && (line == 1 || end_laid_out)
            });
            if by_view {
                fill_background(context, &mut spans, command);
            }
        }
    }
}

/// 背景の命令を 1 つ描く。
fn fill_background<'g>(
    context: &'g DrawContext<'g>,
    spans: &mut Option<LineSpans<'g>>,
    command: &BackgroundCommand,
) {
    let geometry = &context.geometry;
    let height = geometry.line_height;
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
            let (x, glyph_width) = spans_of(spans, geometry, *line).span(range.clone());
            let width = if *to_line_end {
                context.view_width - x
            } else {
                glyph_width
            };
            let rect = NSRect::new(
                NSPoint::new(x, geometry.line_top(*line)),
                NSSize::new(width, height),
            );
            context.fill(rect, *role);
        }
        BackgroundCommand::CompactBackground {
            line,
            range,
            whole_line,
            role,
            ..
        } => {
            let top = geometry.line_top(*line);
            // 空行の印は行の全幅・全高（現行の isWholeLine の装飾）。文字の範囲は、現行の CSS の
            // インラインの背景と同じく、文字が載る部分の高さで塗る（行の中央に置く）。
            let rect = if *whole_line {
                context.full_width(top, height)
            } else {
                let (x, width) = spans_of(spans, geometry, *line).span(range.clone());
                let text_height = geometry.text_height.min(height);
                NSRect::new(
                    NSPoint::new(x, top + (height - text_height) / 2.0),
                    NSSize::new(width, text_height),
                )
            };
            context.palette.color(*role).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                rect,
                COMPACT_CORNER_RADIUS,
                COMPACT_CORNER_RADIUS,
            )
            .fill();
        }
        BackgroundCommand::EmptyRangeMarker {
            line, offset, role, ..
        } => {
            let (x, _) = spans_of(spans, geometry, *line).span(*offset..*offset);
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
        } => fill_gap(context, *before_line, *rows, *role),
        BackgroundCommand::FoldBand {
            before_line, fold, ..
        } => draw_fold_band(context, *before_line, *fold),
    }
}

/// すき間の上端の y。すき間の段は、斜線の段（上）と折りたたみの帯の段（最後の 1 段）の順に並ぶ。
fn gap_top_of(geometry: &Geometry<'_>, before_line: u32) -> f64 {
    geometry.gap_top(before_line, geometry.render.model.gap_before(before_line))
}

fn fill_gap(context: &DrawContext<'_>, before_line: u32, rows: u32, role: ColorRole) {
    let geometry = &context.geometry;
    let top = gap_top_of(geometry, before_line);
    let rect = context.full_width(top, geometry.rows_height(rows));
    fill_diagonal(rect, context.palette.color(role));
}

/// 折りたたみの帯を描く。現行（Monaco 単体）と同じく背景は塗らず、上下の縁に影の線を引き、
/// 「⋯ N 行を非表示」を本文の左端に置く。
fn draw_fold_band(context: &DrawContext<'_>, before_line: u32, fold: Fold) {
    let geometry = &context.geometry;
    let blank = geometry.render.model.blank_rows_before(before_line);
    let top = gap_top_of(geometry, before_line) + geometry.rows_height(blank);
    let height = geometry.line_height;
    context.palette.fold_band_shadow().setFill();
    for y in [top, top + height - FOLD_BAND_EDGE] {
        NSBezierPath::fillRect(context.full_width(y, FOLD_BAND_EDGE));
    }
    // 横にスクロールしても描き直さずに済むよう、文書の座標の決まった位置（行の先頭）に描く。
    let x = geometry.origin.x + geometry.container.lineFragmentPadding();
    ffi::appkit::draw_string(
        &NSString::from_str(&fold_label(fold.hidden)),
        NSPoint::new(x, top),
        context.band_attributes,
    );
}

/// 帯の文言。
pub(crate) fn fold_label(hidden: u32) -> String {
    format!("⋯ {hidden} 行を非表示")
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

/// 行 `line` の文字の x を求める道具。前の命令と同じ行なら作り直さずに使う（命令は行の順に並ぶ）。
fn spans_of<'s, 'g>(
    spans: &'s mut Option<LineSpans<'g>>,
    geometry: &'g Geometry<'g>,
    line: u32,
) -> &'s LineSpans<'g> {
    if spans.as_ref().is_some_and(|spans| spans.line != line) {
        *spans = None;
    }
    spans.get_or_insert_with(|| geometry.line_spans(line))
}

/// 空白の印（スペースは ·、タブは次のタブ位置まで伸ばした →）を描く。
///
/// 印は 1 回の描画でまとめて 1 本のパスにし、塗りと線を 1 回ずつで済ませる。差分ペインは折り返さない
/// ので、描くグリフの範囲には横にはみ出した行の全体が入る。描いている矩形の外の印は、位置を求めずに
/// 飛ばす（1 万文字の行でも、求めるのは見えている分だけになる）。
pub(crate) fn draw_whitespace(context: &DrawContext<'_>, glyphs: NSRange) {
    let geometry = &context.geometry;
    let chars = layout_ffi::char_range_for_glyphs(geometry.layout, glyphs);
    let list = geometry
        .render
        .draw_list(chars, context.selections, context.options);
    if list.whitespace.is_empty() {
        return;
    }
    let dots = NSBezierPath::bezierPath();
    let arrows = NSBezierPath::bezierPath();
    let mut spans: Option<LineSpans<'_>> = None;
    #[cfg(feature = "e2e-driver")]
    let mut drawn = 0_usize;
    for mark in &list.whitespace {
        let line_spans = spans_of(&mut spans, geometry, mark.line);
        if !line_spans.is_drawn(mark.offset, context.drawing) {
            continue;
        }
        #[cfg(feature = "e2e-driver")]
        {
            drawn += 1;
        }
        let (x, width) = line_spans.span(mark.offset..mark.offset + 1);
        let center_y = geometry.line_top(mark.line) + geometry.line_height / 2.0;
        match mark.kind {
            WhitespaceKind::Space => {
                let center_x = x + width / 2.0;
                dots.appendBezierPathWithOvalInRect(NSRect::new(
                    NSPoint::new(center_x - DOT_RADIUS, center_y - DOT_RADIUS),
                    NSSize::new(DOT_RADIUS * 2.0, DOT_RADIUS * 2.0),
                ));
            }
            WhitespaceKind::Tab => {
                let start = x + 2.0;
                let end = x + width - 2.0;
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
    #[cfg(feature = "e2e-driver")]
    crate::e2e::whitespace_drawn(geometry.render.model.side(), drawn);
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
        let lines = (1..=3)
            .map(|line| ViewLine::unchanged(Side::Original, line))
            .collect();
        let render = PaneRender {
            model: PaneModel::new(Side::Original, lines, 2),
            text,
            index: Arc::new(index),
            sources: None,
            layout: Layout::SideBySide,
        };
        assert_eq!(render.chars_of_lines(&(2..3)), NSRange::new(2, 3));
        // 4 は末尾のすき間（line_count + 1）。
        assert_eq!(render.chars_of_lines(&(3..5)), NSRange::new(5, 3));
        assert_eq!(render.gap_rows_after(6), 2);
        assert_eq!(render.gap_rows_after(1), 0);
    }

    #[test]
    fn 右から左の文字か制御文字を含む行だけを右から左とみなす() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        for text in [
            "const a = 1;",
            "日本語 と 한국어",
            "😀 絵文字 👨‍👩‍👧",
            "cafe\u{301}",
            "",
        ] {
            assert!(!has_right_to_left(&units(text)), "{text}");
        }
        for text in [
            "const h = \"שלום\";",
            "مرحبا",
            "a\u{202E}b",
            "a\u{200F}",
            "a\u{2067}b",
            // 補助面のアドラム文字
            "\u{1E900}",
        ] {
            assert!(has_right_to_left(&units(text)), "{text}");
        }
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
            index: Arc::new(original_index),
            sources: None,
            layout: Layout::SideBySide,
        };
        // 左の 2 行目（"b"、オフセット 2）の前に、右の 2 行分の空きが入る。
        assert_eq!(render.gap_rows_before(2), 2);
        assert_eq!(render.gap_rows_before(1), 0);
    }

    fn unchanged_render(text: &str, trailing: u32) -> PaneRender {
        let text = utf16(text);
        let index = LineIndex::new(&text);
        let lines = (1..=index.line_count())
            .map(|line| ViewLine::unchanged(Side::Original, line))
            .collect();
        PaneRender {
            model: PaneModel::new(Side::Original, lines, trailing),
            text,
            index: Arc::new(index),
            sources: None,
            layout: Layout::SideBySide,
        }
    }

    #[test]
    fn 文書の先頭のすき間は段落の間隔でなくビューの上の余白で取る() {
        let original = utf16("a\nb");
        let modified = utf16("x\ny\na\nb");
        let original_index = LineIndex::new(&original);
        let modified_index = LineIndex::new(&modified);
        let diff = snipdiff_core::diff::LinesDiff {
            changes: vec![snipdiff_core::diff::DetailedLineRangeMapping {
                original: snipdiff_core::diff::LineRange::new(1, 1),
                modified: snipdiff_core::diff::LineRange::new(1, 3),
                inner_changes: None,
            }],
            hit_timeout: false,
        };
        let (left, _) = project_side_by_side(&diff, &original_index, &modified_index).into_panes();
        let render = PaneRender {
            model: left,
            text: original,
            index: Arc::new(original_index),
            sources: None,
            layout: Layout::SideBySide,
        };
        assert_eq!(render.gap_rows_before(0), 0);
        assert_eq!(render.edge_rows(), (2, 0));
        assert!(render.gap_drawn_by_view(1));
        assert!(!render.gap_drawn_by_view(2));
    }

    #[test]
    fn 空の最後の行の後ろのすき間はビューの下の余白で取る() {
        let render = unchanged_render("a\n", 3);
        assert_eq!(render.gap_rows_after(0), 0);
        assert_eq!(render.gap_rows_after(2), 0);
        assert_eq!(render.edge_rows(), (0, 3));
        // 空の最後の行（2 行目）の前と、末尾のすき間（3）は、ビューの背景で描く。
        assert!(render.gap_drawn_by_view(2));
        assert!(render.gap_drawn_by_view(3));
        assert!(render.has_end_gaps());
        assert!(!unchanged_render("a\n", 0).has_end_gaps());

        // 空の文書は 1 行だけで、背景の描画が行の背景も含めて丸ごと描く。
        let empty = unchanged_render("", 2);
        assert_eq!(empty.edge_rows(), (0, 2));
        assert!(empty.gap_drawn_by_view(2));
        assert!(!empty.has_end_gaps());
    }

    #[test]
    fn 文字のある最後の行の後ろのすき間は段落の間隔で取る() {
        let render = unchanged_render("a\nb", 2);
        assert_eq!(render.gap_rows_after(2), 2);
        assert_eq!(render.edge_rows(), (0, 0));
        assert!(!render.gap_drawn_by_view(2));
        assert!(!render.gap_drawn_by_view(3));
        assert!(!render.has_end_gaps());
    }
}
