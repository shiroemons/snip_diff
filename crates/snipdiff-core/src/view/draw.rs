//! 表示モデルから描画命令を作る純関数（設計書 5 章、15 章の 3）。
//!
//! 命令には RGBA の値でなく色の役割を入れる。外観や色の調整で命令のスナップショットが揺れないようにし、
//! 役割と色の対応は mac 側の 1 か所の表で決める。

use std::ops::Range;

use crate::text::LineIndex;

use super::gutter::ChangeSign;
use super::model::{CharRangeKind, Fold, LineKind, PaneModel, Side, ViewLine};
use super::update::PaneText;
use super::whitespace::{RenderWhitespace, WhitespaceKind, for_each_whitespace};

/// 色の役割。対応する色は設計書 5 章の表（Monaco 0.54 の既定値）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorRole {
    /// 追加行の背景（`diffEditor.insertedLineBackground`）。
    InsertedLineBackground,
    /// 削除行の背景（`diffEditor.removedLineBackground`）。
    RemovedLineBackground,
    /// 追加文字の背景（`diffEditor.insertedTextBackground`）。
    InsertedTextBackground,
    /// 削除文字の背景（`diffEditor.removedTextBackground`）。
    RemovedTextBackground,
    /// 空きの斜線（`diffEditor.diagonalFill`）。
    DiagonalFill,
    /// 空白の印（`editorWhitespace.foreground`）。
    Whitespace,
    /// ガターの行番号と +/- の印。色は行番号の色（`editorLineNumber.foreground`）を印にも使う。
    LineNumber,
    /// 折りたたみの帯の背景と文字（Monaco の `diffEditor.unchangedRegionBackground` と
    /// `diffEditor.unchangedRegionForeground`）。
    FoldBand,
    /// Compact の追加文字（現行の DiffEditor.css の `.compact-diff-insert`）。
    CompactInsertedText,
    /// Compact の削除文字（`.compact-diff-delete`）。
    CompactRemovedText,
    /// Compact の追加の空行（`.compact-diff-empty-line-insert`）。
    CompactInsertedEmptyLine,
    /// Compact の削除の空行（`.compact-diff-empty-line-delete`）。
    CompactRemovedEmptyLine,
}

/// 描画の設定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DrawOptions {
    /// 空白の表示のモード。
    pub render_whitespace: RenderWhitespace,
    /// タブ位置の間隔（桁）。
    pub tab_size: u32,
}

/// 背景の描画命令。並びの順に重ねて描く（後の命令が上）。
///
/// どの命令も `line`（表示行の番号、1 始まり）と `row`（段、0 始まり）を持つ。段の上端の y は
/// `row × 行の高さ`。範囲はペインのテキストの UTF-16 のオフセットで、そのまま `NSRange` にできる。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BackgroundCommand {
    /// 行の全幅を塗る。
    LineBackground {
        /// 表示行の番号。
        line: u32,
        /// 段。
        row: u32,
        /// 色の役割。
        role: ColorRole,
    },
    /// 文字範囲を塗る。
    TextBackground {
        /// 表示行の番号。
        line: u32,
        /// 段。
        row: u32,
        /// 塗る文字の範囲（ペインのテキストの UTF-16 のオフセット）。この行の中に収まる。
        range: Range<usize>,
        /// `true` なら `range` の始まりから行の右端（ビューの幅）まで塗る（改行をまたぐ範囲）。
        to_line_end: bool,
        /// 色の役割。
        role: ColorRole,
    },
    /// Compact の範囲を角丸 2pt の矩形で塗る（現行の CSS の `border-radius: 2px`）。
    CompactBackground {
        /// 表示行の番号。
        line: u32,
        /// 段。
        row: u32,
        /// 塗る文字の範囲（ペインのテキストの UTF-16 のオフセット）。この行の中に収まる。
        range: Range<usize>,
        /// `true` なら `range` によらず行の全幅を塗る（空行の印）。
        whole_line: bool,
        /// 色の役割。
        role: ColorRole,
    },
    /// 空の範囲の印。`offset` の文字の左端に幅 3pt の縦棒を描く（Monaco の `diff-range-empty`）。
    EmptyRangeMarker {
        /// 表示行の番号。
        line: u32,
        /// 段。
        row: u32,
        /// 位置（ペインのテキストの UTF-16 のオフセット）。
        offset: usize,
        /// 色の役割。
        role: ColorRole,
    },
    /// すき間（空き）を斜線で塗る。段 `first_row` から `rows` 段。
    GapFill {
        /// すき間の直後の表示行の番号（末尾のすき間は `line_count() + 1`）。
        before_line: u32,
        /// すき間の先頭の段。
        first_row: u32,
        /// すき間の段数。
        rows: u32,
        /// 色の役割。
        role: ColorRole,
    },
    /// 折りたたみの帯。段 `row` の 1 段に、隠した行の数（「⋯ N 行を非表示」）を描く。
    FoldBand {
        /// 帯の直後の表示行の番号（末尾の帯は `line_count() + 1`）。
        before_line: u32,
        /// 帯の段。
        row: u32,
        /// 隠した範囲と行の数。
        fold: Fold,
        /// 色の役割。
        role: ColorRole,
    },
}

/// 空白の印の描画命令（前景。文字を描いた後に重ねる）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WhitespaceMark {
    /// 表示行の番号。
    pub line: u32,
    /// 段。
    pub row: u32,
    /// 空白の文字の位置（ペインのテキストの UTF-16 のオフセット）。印の x と幅は、この文字のグリフの矩形から求める。
    pub offset: usize,
    /// 空白の種類（スペースは「·」、タブは「→」を次のタブ位置まで伸ばす）。
    pub kind: WhitespaceKind,
    /// 行頭からの見た目の桁（`LineWhitespace::visible_column`）。
    pub visible_column: u32,
    /// 見た目の幅（桁）。タブは次のタブ位置までの桁数。
    pub visible_width: u32,
    /// 色の役割（常に `ColorRole::Whitespace`）。
    pub role: ColorRole,
}

/// 表示範囲の描画命令。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct DrawList {
    /// 背景（文字より先に、並びの順に描く）。
    pub backgrounds: Vec<BackgroundCommand>,
    /// 空白の印（文字の後に描く）。
    pub whitespace: Vec<WhitespaceMark>,
}

/// 表示範囲 `lines`（表示行の番号、1 始まり、`end` は含まない）の描画命令を作る。
///
/// - 各行の命令の前に、その行の直前のすき間（空き）の命令を入れる。`lines` が `line_count() + 1` を
///   含むと、末尾のすき間も描く（`PaneModel::lines_in_rows` の結果をそのまま渡せる）。
/// - `selections` はペインのテキストの選択範囲（UTF-16 のオフセット）。空白の表示が
///   `RenderWhitespace::Selection` のときだけ使う。
/// - 前提: `text` はこのペインのテキスト（行数が表示行の数と同じ）。
#[must_use]
pub fn draw_pane(
    pane: &PaneModel,
    text: PaneText<'_>,
    lines: Range<u32>,
    selections: &[Range<usize>],
    options: DrawOptions,
) -> DrawList {
    debug_assert_eq!(
        pane.line_count(),
        text.index.line_count(),
        "ペインのテキストと表示行の数が違う"
    );
    let mut list = DrawList::default();
    // 末尾のすき間は、最後の行の次の番号の行の前のすき間として描く。
    let trailing = pane.line_count() + 1;
    for line in lines.start.max(1)..lines.end.min(trailing + 1) {
        let blank = pane.blank_rows_before(line);
        let first_row = pane.gap_start_row(line);
        // Compact はすき間を斜線で塗らない（現行の CSS が diagonal-fill を透明にしている）。
        if blank > 0 && !pane.compact() {
            list.backgrounds.push(BackgroundCommand::GapFill {
                before_line: line,
                first_row,
                rows: blank,
                role: ColorRole::DiagonalFill,
            });
        }
        if let Some(fold) = pane.fold_before(line) {
            list.backgrounds.push(BackgroundCommand::FoldBand {
                before_line: line,
                row: first_row + blank,
                fold,
                role: ColorRole::FoldBand,
            });
        }
        if line < trailing {
            push_line(&mut list, pane, text, line, selections, options);
        }
    }
    list
}

/// 行の背景・文字範囲・空白の印を足す。
fn push_line(
    list: &mut DrawList,
    pane: &PaneModel,
    text: PaneText<'_>,
    line: u32,
    selections: &[Range<usize>],
    options: DrawOptions,
) {
    let Some(view_line) = pane.line(line) else {
        return;
    };
    let row = pane.row_of_line(line);
    if pane.compact() {
        push_compact_ranges(list, text, view_line, line, row);
        push_whitespace(list, text, line, row, selections, options);
        return;
    }
    let removed =
        ChangeSign::of(view_line.kind, view_line.source).map(|sign| sign == ChangeSign::Removed);
    if let Some(removed) = removed {
        let (line_role, text_role) = if removed {
            (
                ColorRole::RemovedLineBackground,
                ColorRole::RemovedTextBackground,
            )
        } else {
            (
                ColorRole::InsertedLineBackground,
                ColorRole::InsertedTextBackground,
            )
        };
        list.backgrounds.push(BackgroundCommand::LineBackground {
            line,
            row,
            role: line_role,
        });
        if matches!(view_line.kind, LineKind::Deleted | LineKind::Inserted) {
            // Monaco は純粋な追加・削除の行に、行全体の文字の色（isWholeLine の char-insert / char-delete）も重ねる。
            list.backgrounds.push(BackgroundCommand::LineBackground {
                line,
                row,
                role: text_role,
            });
        }
        let line_start = text.index.line_start(line);
        let line_len = text.index.line_len(line);
        for range in &view_line.char_ranges {
            let start = line_start + range.start.min(line_len) as usize;
            let end = line_start + range.end.clamp(range.start, line_len) as usize;
            list.backgrounds.push(match range.kind {
                CharRangeKind::EmptyMarker => BackgroundCommand::EmptyRangeMarker {
                    line,
                    row,
                    offset: start,
                    role: text_role,
                },
                kind => BackgroundCommand::TextBackground {
                    line,
                    row,
                    range: start..end,
                    to_line_end: kind == CharRangeKind::ToLineEnd,
                    role: text_role,
                },
            });
        }
    }
    push_whitespace(list, text, line, row, selections, options);
}

/// Compact のペインの行の文字範囲を足す。行の背景は描かない（現行の CSS が line-insert・line-delete を
/// 透明にしている）。追加か削除かは行の側で決まる（Compact の範囲は、その側のテキストの行に付く）。
fn push_compact_ranges(
    list: &mut DrawList,
    text: PaneText<'_>,
    view_line: &ViewLine,
    line: u32,
    row: u32,
) {
    let removed = view_line.source == Side::Original;
    let line_start = text.index.line_start(line);
    let line_len = text.index.line_len(line);
    for range in &view_line.char_ranges {
        let whole_line = range.kind == CharRangeKind::CompactEmptyLine;
        let role = match (whole_line, removed) {
            (false, false) => ColorRole::CompactInsertedText,
            (false, true) => ColorRole::CompactRemovedText,
            (true, false) => ColorRole::CompactInsertedEmptyLine,
            (true, true) => ColorRole::CompactRemovedEmptyLine,
        };
        let start = line_start + range.start.min(line_len) as usize;
        let end = line_start + range.end.clamp(range.start, line_len) as usize;
        // 空の範囲は塗るものがない（現行の装飾も幅 0 になる）。
        if start == end && !whole_line {
            continue;
        }
        list.backgrounds.push(BackgroundCommand::CompactBackground {
            line,
            row,
            range: start..end,
            whole_line,
            role,
        });
    }
}

fn push_whitespace(
    list: &mut DrawList,
    text: PaneText<'_>,
    line: u32,
    row: u32,
    selections: &[Range<usize>],
    options: DrawOptions,
) {
    if options.render_whitespace == RenderWhitespace::None {
        return;
    }
    let line_start = text.index.line_start(line);
    let line_selections = if options.render_whitespace == RenderWhitespace::Selection {
        selections_on_line(text.index, line, selections)
    } else {
        Vec::new()
    };
    for_each_whitespace(
        text.index.line_text(text.text, line),
        options.render_whitespace,
        &line_selections,
        options.tab_size,
        |mark| {
            list.whitespace.push(WhitespaceMark {
                line,
                row,
                offset: line_start + mark.column as usize,
                kind: mark.kind,
                visible_column: mark.visible_column,
                visible_width: mark.visible_width,
                role: ColorRole::Whitespace,
            });
        },
    );
}

/// 選択範囲のうち行 `line` にかかる部分を、行頭からの列の範囲にする（Monaco の `selectionsOnLine`）。
/// 行をまたぐ選択は、途中の行では行全体（LF を除く）になる。空の選択は含めない。
fn selections_on_line(
    index: &LineIndex,
    line: u32,
    selections: &[Range<usize>],
) -> Vec<Range<u32>> {
    selections
        .iter()
        .filter_map(|selection| {
            let start = index.position_of_offset(selection.start);
            let end = index.position_of_offset(selection.end);
            if end.line < line || start.line > line {
                return None;
            }
            let from = if start.line == line {
                start.column - 1
            } else {
                0
            };
            let to = if end.line == line {
                end.column - 1
            } else {
                index.line_len(line)
            };
            (from < to).then_some(from..to)
        })
        .collect()
}
