//! 空白の表示（Monaco の `renderWhitespace`）。設計書 5 章の表の定義を、Monaco 0.54 の
//! `viewLineRenderer.js` の `_applyRenderWhitespace` と同じ判定で実装する。
//!
//! 対象は半角スペース（U+0020）とタブ（U+0009）だけ。全角スペースなどは Unicode の枠で扱う（設計書 8 章）。
//! Monaco と違う点: 折り返しの続き（`continuesWithWrappedLine`）と、右から左の文字を含むトークンの例外は
//! 扱わない（差分ビューは折り返さず、トークンも持たないため）。

use std::ops::Range;

const TAB: u16 = 0x0009;
const SPACE: u16 = 0x0020;

/// 空白の表示のモード（設定の `renderWhitespace`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderWhitespace {
    /// 表示しない。
    None,
    /// 単語の間の 1 個だけのスペース以外（連続するスペース、タブ、行頭・行末の空白）。
    Boundary,
    /// 選択範囲の中だけ。選択が変わるたびに、該当する行を再描画する。
    Selection,
    /// 行末の空白だけ（空白だけの行は全部）。
    Trailing,
    /// すべて。
    All,
}

/// 空白の種類。描く印が違う（スペースは「·」、タブは「→」を次のタブ位置まで伸ばす）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WhitespaceKind {
    /// 半角スペース。
    Space,
    /// タブ。
    Tab,
}

/// 1 行の中の空白の印。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineWhitespace {
    /// 行頭からの UTF-16 のオフセット（0 始まり）。
    pub column: u32,
    /// 空白の種類。
    pub kind: WhitespaceKind,
    /// 行頭からの見た目の桁（0 始まり）。Monaco と同じく、タブは次のタブ位置まで、全角の文字
    /// （Monaco の `isFullWidthCharacter`）は 2 桁、ほかは UTF-16 の 1 単位で 1 桁と数える。
    pub visible_column: u32,
    /// 見た目の幅（桁）。スペースは 1、タブは次のタブ位置までの桁数。
    ///
    /// 印の x 座標と幅は、mac 側がレイアウトの結果（グリフの位置）から求める。桁はその目安で、
    /// ヒラギノなどのグリフの幅が等幅フォントの 2 倍ちょうどでないと、レイアウトとはずれる。
    pub visible_width: u32,
}

/// 1 行の空白の印を返す。
///
/// - `line` は LF を含まない 1 行の中身。
/// - `selections` は `RenderWhitespace::Selection` のときだけ使う、その行の中の選択範囲
///   （行頭からの UTF-16 のオフセット、`end` は含まない）。
/// - `tab_size` はタブ位置の間隔（桁）。0 は 1 として扱う。
#[must_use]
pub fn line_whitespace(
    line: &[u16],
    mode: RenderWhitespace,
    selections: &[Range<u32>],
    tab_size: u32,
) -> Vec<LineWhitespace> {
    let mut marks = Vec::new();
    for_each_whitespace(line, mode, selections, tab_size, |mark| marks.push(mark));
    marks
}

/// `line_whitespace` と同じ判定で、印を 1 つずつ `emit` に渡す（描画命令で行ごとに `Vec` を作らないため）。
pub(super) fn for_each_whitespace(
    line: &[u16],
    mode: RenderWhitespace,
    selections: &[Range<u32>],
    tab_size: u32,
    mut emit: impl FnMut(LineWhitespace),
) {
    if mode == RenderWhitespace::None
        || (mode == RenderWhitespace::Selection && selections.is_empty())
    {
        return;
    }
    let tab_size = tab_size.max(1);
    let is_blank = |unit: u16| unit == SPACE || unit == TAB;
    // 空白だけの行は、全体を行頭の空白とみなす（Monaco の lineIsEmptyOrWhitespace）。
    let (first_non_blank, last_non_blank, blank_line) = line
        .iter()
        .position(|&unit| !is_blank(unit))
        .map_or((line.len(), line.len(), true), |first| {
            let last = line
                .iter()
                .rposition(|&unit| !is_blank(unit))
                .unwrap_or(first);
            (first, last, false)
        });
    let mut was_in_whitespace = false;
    let mut visible_column: u32 = 0;
    for (index, &unit) in line.iter().enumerate() {
        let in_whitespace = is_rendered(
            line,
            index,
            unit,
            mode,
            selections,
            (first_non_blank, last_non_blank, blank_line),
            was_in_whitespace,
        );
        let width = match unit {
            TAB => tab_size - visible_column % tab_size,
            _ if is_full_width(unit) => 2,
            _ => 1,
        };
        if in_whitespace {
            emit(LineWhitespace {
                column: crate::text::saturating_u32(index),
                kind: if unit == TAB {
                    WhitespaceKind::Tab
                } else {
                    WhitespaceKind::Space
                },
                visible_column,
                visible_width: width,
            });
        }
        visible_column = visible_column.saturating_add(width);
        was_in_whitespace = in_whitespace;
    }
}

/// 位置 `index` の文字に印を描くか（Monaco の `isInWhitespace`）。
fn is_rendered(
    line: &[u16],
    index: usize,
    unit: u16,
    mode: RenderWhitespace,
    selections: &[Range<u32>],
    (first_non_blank, last_non_blank, blank_line): (usize, usize, bool),
    was_in_whitespace: bool,
) -> bool {
    let leading_or_trailing = index < first_non_blank || index > last_non_blank;
    let candidate = match unit {
        _ if leading_or_trailing => true,
        // 単語の間のスペースは、前の文字が印の対象か、次の文字が空白のときだけ（連続する空白の一部）。
        SPACE if mode == RenderWhitespace::Boundary => {
            was_in_whitespace || matches!(line.get(index + 1), Some(&(SPACE | TAB)))
        }
        TAB | SPACE => true,
        _ => false,
    };
    match mode {
        _ if !candidate => false,
        RenderWhitespace::Selection => {
            let column = crate::text::saturating_u32(index);
            selections
                .iter()
                .any(|selection| selection.contains(&column))
        }
        RenderWhitespace::Trailing => blank_line || index > last_non_blank,
        _ => true,
    }
}

/// Monaco の `isFullWidthCharacter`（CJK などを 2 桁と数える簡易な判定）。
const fn is_full_width(unit: u16) -> bool {
    matches!(unit, 0x2E80..=0xD7AF | 0xF900..=0xFAFF | 0xFF01..=0xFF5E)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// 印を付けた位置を「·」（スペース）と「→」（タブ）で、ほかを「_」で表す。
    fn render(line: &str, mode: RenderWhitespace, selections: &[Range<u32>]) -> String {
        let units = utf16(line);
        let marks = line_whitespace(&units, mode, selections, 4);
        (0..units.len())
            .map(|index| {
                match marks
                    .iter()
                    .find(|mark| mark.column as usize == index)
                    .map(|mark| mark.kind)
                {
                    Some(WhitespaceKind::Space) => '·',
                    Some(WhitespaceKind::Tab) => '→',
                    None => '_',
                }
            })
            .collect()
    }

    const SAMPLE: &str = "  a b  c\td \t";

    #[test]
    fn none_renders_nothing() {
        assert_eq!(render(SAMPLE, RenderWhitespace::None, &[]), "____________");
    }

    /// 設定の 5 つの値は、どれも別の表示になる（どの値を選んでも意味がある）。
    #[test]
    fn every_mode_renders_differently() {
        let modes = [
            RenderWhitespace::None,
            RenderWhitespace::Boundary,
            RenderWhitespace::Selection,
            RenderWhitespace::Trailing,
            RenderWhitespace::All,
        ];
        let rendered: std::collections::HashSet<String> = modes
            .iter()
            .map(|&mode| render(SAMPLE, mode, &[1..4, 9..12]))
            .collect();
        assert_eq!(rendered.len(), modes.len(), "{rendered:?}");
    }

    #[test]
    fn all_renders_every_space_and_tab() {
        assert_eq!(render(SAMPLE, RenderWhitespace::All, &[]), "··_·_··_→_·→");
    }

    #[test]
    fn boundary_skips_single_spaces_between_words() {
        assert_eq!(
            render(SAMPLE, RenderWhitespace::Boundary, &[]),
            "··___··_→_·→"
        );
        // スペースの後ろにタブが続くなら、単独のスペースでも印を付ける。
        assert_eq!(render("a \tb", RenderWhitespace::Boundary, &[]), "_·→_");
        // タブの後ろのスペースは、前が印の対象なので付ける。
        assert_eq!(render("a\t b", RenderWhitespace::Boundary, &[]), "_→·_");
    }

    #[test]
    fn trailing_renders_only_whitespace_after_the_last_word() {
        assert_eq!(
            render(SAMPLE, RenderWhitespace::Trailing, &[]),
            "__________·→"
        );
        // 空白だけの行は全部。
        assert_eq!(render(" \t ", RenderWhitespace::Trailing, &[]), "·→·");
    }

    #[test]
    fn selection_renders_whitespace_inside_selections() {
        assert_eq!(
            render(SAMPLE, RenderWhitespace::Selection, &[1..4, 9..12]),
            "_·_·______·→"
        );
        assert_eq!(
            render(SAMPLE, RenderWhitespace::Selection, &[]),
            "____________"
        );
    }

    #[test]
    fn tabs_extend_to_the_next_tab_stop() {
        let units = utf16("a\tbc\t\t");
        let marks = line_whitespace(&units, RenderWhitespace::All, &[], 4);
        let widths: Vec<(u32, u32, u32)> = marks
            .iter()
            .map(|mark| (mark.column, mark.visible_column, mark.visible_width))
            .collect();
        assert_eq!(widths, vec![(1, 1, 3), (4, 6, 2), (5, 8, 4)]);
    }

    #[test]
    fn full_width_characters_and_surrogates_count_like_monaco() {
        // 全角の「あ」は 2 桁、絵文字は UTF-16 の 2 単位なので 2 桁。
        let units = utf16("あ\t😀\t");
        let marks = line_whitespace(&units, RenderWhitespace::All, &[], 4);
        let widths: Vec<(u32, u32, u32)> = marks
            .iter()
            .map(|mark| (mark.column, mark.visible_column, mark.visible_width))
            .collect();
        assert_eq!(widths, vec![(1, 2, 2), (4, 6, 2)]);
    }

    #[test]
    fn zero_tab_size_is_treated_as_one() {
        let marks = line_whitespace(&utf16("\t\t"), RenderWhitespace::All, &[], 0);
        assert!(marks.iter().all(|mark| mark.visible_width == 1));
    }

    #[test]
    fn full_width_space_is_not_a_target() {
        assert_eq!(render("a\u{3000}b", RenderWhitespace::All, &[]), "___");
    }
}
