//! 入力ペインの字下げの編集（設計書 10 章）: Tab・⇧Tab・Backspace・Enter。
//!
//! Monaco 0.54 のエディタと同じ結果を、テキストと選択範囲から求める（`TabOperation`・`ShiftCommand`・
//! `DeleteOperations.getDeleteLeftRange`・`EnterOperation`・`TextModel` の trimAutoWhitespace）。
//! 言語ごとの字下げの規則（`{` の後で 1 段深くするなど）は移さない（設計書 10 章の「前の行の字下げを
//! 引き継ぐ」）。
//!
//! 位置は UTF-16 のオフセット、改行は LF だけ（入力は LF に正規化してある）。選択範囲は 1 つ
//! （複数カーソルは移さない）。

use std::ops::Range;

use crate::text::{LF, is_js_whitespace};

const TAB: u16 = 0x09;
const SPACE: u16 = 0x20;

/// 字下げの設定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndentOptions {
    /// タブ位置の間隔で、字下げ 1 段の桁数（Monaco の indentSize の既定は tabSize）。0 は 1 として扱う。
    pub tab_size: u8,
    /// 字下げに空白を使うか（偽ならタブ）。
    pub insert_spaces: bool,
}

impl IndentOptions {
    fn size(self) -> u32 {
        u32::from(self.tab_size.max(1))
    }
}

/// 置き換え 1 件。範囲は置き換える前のテキストの位置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    pub range: Range<usize>,
    pub text: Vec<u16>,
}

/// 編集の結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// 置き換え（前から順で重ならない）。空なら何も変えない。
    pub replacements: Vec<Replacement>,
    /// 置き換えた後の選択範囲。
    pub selection: Range<usize>,
    /// この編集で自動で入れた空白だけの行の先頭（置き換えた後の位置）。次の編集と一緒に空にする候補で、
    /// 次の編集に `trim_auto_whitespace` で渡す（Monaco の trimAutoWhitespace）。
    pub auto_whitespace: Option<usize>,
}

impl Edit {
    const fn unchanged(selection: Range<usize>) -> Self {
        Self {
            replacements: Vec::new(),
            selection,
            auto_whitespace: None,
        }
    }
}

/// Tab。空の選択なら次のタブ位置まで字下げを入れ、複数行（か 1 行の全体）の選択なら各行を 1 段深くする。
///
/// 空白だけの行では、上の空白でない行の字下げにそろえる。字下げの規則を持つ言語で Monaco が
/// `getInheritIndentForLine` で引き継ぐのと同じで、規則による増減は移さない。上の行に字下げがなければ
/// 1 段にする（Monaco の `goodIndent || '\t'`）。
#[must_use]
pub fn tab(text: &[u16], selection: Range<usize>, options: IndentOptions) -> Edit {
    let line = Line::at(text, selection.start);
    if selection.is_empty() {
        let content = line.content(text);
        if content.iter().all(|&unit| is_js_whitespace(unit)) {
            let good = good_indent(text, line).unwrap_or_else(|| vec![TAB]);
            let indent = normalize_indentation(&good, options);
            if !content.starts_with(&indent) {
                let caret = line.start + indent.len();
                return Edit {
                    replacements: vec![Replacement {
                        range: line.start..line.end,
                        text: indent,
                    }],
                    selection: caret..caret,
                    // Monaco が候補にするのは、範囲が空の置き換え（空の行への挿入）だけ。
                    auto_whitespace: content.is_empty().then_some(line.start),
                };
            }
        }
        let insert = jump_to_next_indent(text, line, selection.start, options);
        let caret = selection.start + insert.len();
        return Edit {
            replacements: vec![Replacement {
                range: selection,
                text: insert,
            }],
            selection: caret..caret,
            // 空白だけの行に字下げを足すと、その行は自動で入れた空白だけの行になる。
            auto_whitespace: first_non_whitespace(content)
                .is_none()
                .then_some(line.start),
        };
    }
    let last = Line::at(text, selection.end);
    if line.start == last.start && (selection.start != line.start || selection.end != line.end) {
        // 1 行の中の一部の選択は、選択を字下げ 1 つ分で置き換える。
        let insert = jump_to_next_indent(text, line, selection.start, options);
        let caret = selection.start + insert.len();
        return Edit {
            replacements: vec![Replacement {
                range: selection,
                text: insert,
            }],
            selection: caret..caret,
            auto_whitespace: None,
        };
    }
    shift(text, selection, options, false)
}

/// ⇧Tab。選択範囲の各行（空の選択ならカーソルの行）を 1 段浅くする。
#[must_use]
pub fn outdent(text: &[u16], selection: Range<usize>, options: IndentOptions) -> Edit {
    shift(text, selection, options, true)
}

/// Backspace。カーソルが行頭の字下げの中にあれば、前のタブ位置までを消す。そうでなければ `None`
/// （ふつうの 1 文字の削除に任せる）。Monaco と同じく、字下げが空白でもタブでも効く。
#[must_use]
pub fn delete_backward(text: &[u16], caret: usize, options: IndentOptions) -> Option<Edit> {
    let line = Line::at(text, caret);
    let column = caret - line.start;
    let content = line.content(text);
    let indentation_end = first_non_whitespace(content).unwrap_or(content.len());
    if column == 0 || column > indentation_end {
        return None;
    }
    let from = visible_column(content, column, options);
    let to = prev_tab_stop(from, options.size());
    let start = line.start + column_from_visible(content, to, options);
    Some(Edit {
        replacements: vec![Replacement {
            range: start..caret,
            text: Vec::new(),
        }],
        selection: start..start,
        auto_whitespace: None,
    })
}

/// Enter。選択を改行と、カーソルより前の行頭の字下げで置き換える（Monaco の autoIndent が Keep の
/// ときの `EnterOperation._enter`）。
#[must_use]
pub fn newline(text: &[u16], selection: Range<usize>, options: IndentOptions) -> Edit {
    let line = Line::at(text, selection.start);
    let content = line.content(text);
    let before = &content[..selection.start - line.start];
    let leading = &before[..first_non_whitespace(before).unwrap_or(before.len())];
    let mut insert = vec![LF];
    insert.extend(normalize_indentation(leading, options));
    let caret = selection.start + insert.len();
    // 新しい行は、入れた字下げとカーソルより後ろの部分。Monaco が候補にするのは、範囲が空の置き換え
    // （選択のない Enter）だけ。
    let auto_whitespace = if selection.is_empty() {
        let rest = &content[selection.start - line.start..];
        let blank = first_non_whitespace(rest).is_none() && insert.len() + rest.len() > 1;
        blank.then_some(selection.start + 1)
    } else {
        None
    };
    Edit {
        replacements: vec![Replacement {
            range: selection,
            text: insert,
        }],
        selection: caret..caret,
        auto_whitespace,
    }
}

/// 前の編集で自動で入れた空白だけの行（`Edit::auto_whitespace` の位置）を、`edit` と一緒に空にする
/// （Monaco の trimAutoWhitespace）。
///
/// 行がもう空白だけでないとき、`edit` がその行に掛かるとき、`edit` が何も変えないときは、`edit` を
/// そのまま返す。行の末尾か行頭に改行を入れる置き換えは、掛からないとみなす。
#[must_use]
pub fn trim_auto_whitespace(text: &[u16], edit: Edit, line_start: usize) -> Edit {
    let Some(trim) = blank_line(text, line_start) else {
        return edit;
    };
    if edit.replacements.is_empty()
        || edit
            .replacements
            .iter()
            .any(|replacement| overlaps_line(text, replacement, &trim))
    {
        return edit;
    }
    // 置き換えた後のテキストでの、消す範囲の終わり。それより後ろの位置は、消した長さだけ前に寄る。
    let before: isize = edit
        .replacements
        .iter()
        .filter(|replacement| replacement.range.end <= trim.start)
        .map(length_delta)
        .sum();
    let trimmed_end = trim.end.saturating_add_signed(before);
    let removed = trim.len();
    let adjust = |offset: usize| {
        if offset >= trimmed_end {
            offset - removed
        } else {
            offset
        }
    };
    let mut replacements = edit.replacements;
    // 行頭に改行を入れる置き換え（範囲が空で、始まりが行頭と同じ）は、消す範囲より前に置く。
    let at = replacements.partition_point(|replacement| replacement.range.start <= trim.start);
    replacements.insert(
        at,
        Replacement {
            range: trim,
            text: Vec::new(),
        },
    );
    Edit {
        replacements: merge_touching(replacements),
        selection: adjust(edit.selection.start)..adjust(edit.selection.end),
        auto_whitespace: edit.auto_whitespace.map(adjust),
    }
}

/// `start` から始まる、空でない空白だけの行の範囲。
fn blank_line(text: &[u16], start: usize) -> Option<Range<usize>> {
    if start > text.len() || (start > 0 && text[start - 1] != LF) {
        return None;
    }
    let line = Line::at(text, start);
    let content = line.content(text);
    (!content.is_empty() && first_non_whitespace(content).is_none()).then_some(line.start..line.end)
}

/// 置き換えが行に掛かるか（Monaco の `TextModel._pushEditOperations` の判定）。
fn overlaps_line(text: &[u16], replacement: &Replacement, line: &Range<usize>) -> bool {
    let range = &replacement.range;
    let first = Line::at(text, range.start).start;
    let last = Line::at(text, range.end).start;
    if line.start < first || line.start > last {
        return false;
    }
    let inserts_after =
        range.is_empty() && range.start == line.end && replacement.text.first() == Some(&LF);
    let inserts_before =
        range.is_empty() && range.start == line.start && replacement.text.last() == Some(&LF);
    !(inserts_after || inserts_before)
}

/// 境目の接する置き換えを 1 つにまとめる（`NSTextView` に渡す範囲を重ならないようにするため）。
fn merge_touching(replacements: Vec<Replacement>) -> Vec<Replacement> {
    let mut merged: Vec<Replacement> = Vec::with_capacity(replacements.len());
    for replacement in replacements {
        match merged.last_mut() {
            Some(last) if last.range.end == replacement.range.start => {
                last.range.end = replacement.range.end;
                last.text.extend(replacement.text);
            }
            _ => merged.push(replacement),
        }
    }
    merged
}

/// 選択範囲の各行の字下げを 1 段深く（`unshift` なら浅く）する（Monaco の `ShiftCommand`、useTabStops）。
fn shift(text: &[u16], selection: Range<usize>, options: IndentOptions, unshift: bool) -> Edit {
    let first = Line::at(text, selection.start);
    let mut last = Line::at(text, selection.end);
    // 次の行の先頭で終わる選択は、その行を含めない。
    let ends_at_line_start = selection.end == last.start;
    if ends_at_line_start && last.start != first.start {
        last = Line::at(text, last.start - 1);
    }
    let single = first.start == last.start;
    let whitespace_line = selection.is_empty()
        && first
            .content(text)
            .iter()
            .all(|&unit| is_js_whitespace(unit));
    let mut replacements = Vec::new();
    let mut start_stays = false;
    let mut line = first;
    loop {
        let content = line.content(text);
        let indentation_end = first_non_whitespace(content).unwrap_or(content.len());
        let skip = if unshift {
            content.is_empty() || indentation_end == 0
        } else {
            !single && content.is_empty()
        };
        if !skip {
            let column = visible_column(content, indentation_end, options);
            let indent = indentation_to(
                if unshift {
                    prev_tab_stop(column, options.size())
                } else {
                    next_tab_stop(column, options.size())
                },
                options,
            );
            if line.start == first.start && !selection.is_empty() {
                start_stays = selection.start - line.start <= indentation_end;
            }
            if content[..indentation_end] != indent[..] {
                replacements.push(Replacement {
                    range: line.start..line.start + indentation_end,
                    text: indent,
                });
            }
        }
        if line.start == last.start {
            break;
        }
        line = Line::at(text, line.end + 1);
    }
    let Some(last_replacement) = replacements.last() else {
        return Edit::unchanged(selection);
    };
    let selection = if whitespace_line {
        // 空白だけの行では、カーソルを入れた字下げの末尾に置く。
        let delta: isize = replacements[..replacements.len() - 1]
            .iter()
            .map(length_delta)
            .sum();
        let end =
            last_replacement.range.start.saturating_add_signed(delta) + last_replacement.text.len();
        end..end
    } else {
        let stickiness = if selection.is_empty() {
            // 行の末尾のカーソルは前の文字に付き、それ以外は後ろの文字に付く。
            let at_end = selection.start == first.end;
            (at_end, at_end)
        } else {
            (false, true)
        };
        let mut start = track(selection.start, stickiness.0, &replacements);
        let end = track(selection.end, stickiness.1, &replacements);
        if start_stays && start > selection.start {
            start = selection.start;
        }
        start..end.max(start)
    };
    Edit {
        replacements,
        selection,
        auto_whitespace: None,
    }
}

fn length_delta(replacement: &Replacement) -> isize {
    // 置き換えの長さはテキストの長さを超えないので、isize に収まる。
    replacement.text.len().cast_signed() - replacement.range.len().cast_signed()
}

/// 置き換えの後の位置（Monaco の `nodeAcceptEdit` の印 1 つ分）。置き換えは後ろから当てる。
/// `stick_previous` は、置き換えの境目にある印を前の文字に付けるか。
fn track(offset: usize, stick_previous: bool, replacements: &[Replacement]) -> usize {
    replacements
        .iter()
        .rev()
        .fold(offset, |offset, replacement| {
            let Range { start, end } = replacement.range;
            let deleting = end - start;
            let inserting = replacement.text.len();
            let common = deleting.min(inserting);
            let stays = |check: usize, force_stay: bool| {
                offset < check || (offset == check && (force_stay || stick_previous))
            };
            if stays(start, deleting > 0)
                || (common > 0 && stays(start + common, deleting > inserting))
            {
                offset
            } else if stays(end, false) {
                start + inserting
            } else {
                offset + inserting - deleting
            }
        })
}

/// 上の空白でない行の字下げ。字下げがないか、上に空白でない行がなければ `None`。
fn good_indent(text: &[u16], line: Line) -> Option<Vec<u16>> {
    let mut current = line;
    while current.start > 0 {
        current = Line::at(text, current.start - 1);
        let content = current.content(text);
        if let Some(end) = first_non_whitespace(content) {
            return (end > 0).then(|| content[..end].to_vec());
        }
    }
    None
}

/// `offset` から次の字下げの位置までを埋める文字列（Monaco の `_replaceJumpToNextIndent`）。
fn jump_to_next_indent(
    text: &[u16],
    line: Line,
    offset: usize,
    options: IndentOptions,
) -> Vec<u16> {
    if !options.insert_spaces {
        return vec![TAB];
    }
    let column = visible_column(line.content(text), offset - line.start, options);
    let size = options.size();
    vec![SPACE; (size - column % size) as usize]
}

/// 字下げを、空白（`insert_spaces`）かタブと空白の組み合わせに直す（Monaco の `normalizeIndentation`）。
fn normalize_indentation(indentation: &[u16], options: IndentOptions) -> Vec<u16> {
    let size = options.size();
    let end = first_non_whitespace(indentation).unwrap_or(indentation.len());
    let columns = indentation[..end].iter().fold(0, |column, &unit| {
        if unit == TAB {
            next_tab_stop(column, size)
        } else {
            column + 1
        }
    });
    let mut normalized = indentation_to(columns, options);
    normalized.extend_from_slice(&indentation[end..]);
    normalized
}

/// 桁 `columns` までの字下げ。タブなら端数を空白で埋める。
fn indentation_to(columns: u32, options: IndentOptions) -> Vec<u16> {
    if options.insert_spaces {
        return vec![SPACE; columns as usize];
    }
    let size = options.size();
    let mut indentation = vec![TAB; (columns / size) as usize];
    indentation.extend(std::iter::repeat_n(SPACE, (columns % size) as usize));
    indentation
}

const fn next_tab_stop(column: u32, size: u32) -> u32 {
    column + size - column % size
}

const fn prev_tab_stop(column: u32, size: u32) -> u32 {
    if column == 0 {
        0
    } else {
        column - 1 - (column - 1) % size
    }
}

/// 行頭から `column` 単位目までの見た目の桁（Monaco の `CursorColumns.visibleColumnFromColumn`）。
fn visible_column(line: &[u16], column: usize, options: IndentOptions) -> u32 {
    let mut visible = 0;
    for width in widths(&line[..column.min(line.len())]) {
        visible = advance(visible, width, options.size());
    }
    visible
}

/// 見た目の桁 `visible` に最も近い位置（Monaco の `CursorColumns.columnFromVisibleColumn`）。
fn column_from_visible(line: &[u16], visible: u32, options: IndentOptions) -> usize {
    if visible == 0 {
        return 0;
    }
    let mut before_visible = 0;
    let mut before_column = 0;
    for (end, width) in widths_with_ends(line) {
        let after_visible = advance(before_visible, width, options.size());
        if after_visible >= visible {
            return if after_visible - visible < visible - before_visible {
                end
            } else {
                before_column
            };
        }
        before_visible = after_visible;
        before_column = end;
    }
    line.len()
}

/// 1 文字の幅。タブは次のタブ位置まで。
#[derive(Clone, Copy)]
enum Width {
    Tab,
    Columns(u32),
}

const fn advance(visible: u32, width: Width, size: u32) -> u32 {
    match width {
        Width::Tab => next_tab_stop(visible, size),
        Width::Columns(columns) => visible + columns,
    }
}

fn widths(line: &[u16]) -> impl Iterator<Item = Width> + '_ {
    widths_with_ends(line).map(|(_, width)| width)
}

/// 文字（Monaco の書記素の代わりに、結合文字と異体字セレクタと ZWJ でつないだ文字を 1 つと数える）
/// ごとの、終わりの位置と幅。全角（Monaco の `isFullWidthCharacter`）と絵文字（`isEmojiImprecise`）は 2 桁。
fn widths_with_ends(line: &[u16]) -> impl Iterator<Item = (usize, Width)> + '_ {
    let mut index = 0;
    std::iter::from_fn(move || {
        let first = code_point(line, &mut index)?;
        let mut joined = false;
        while let Some(next) = peek_code_point(line, index) {
            if joined || is_joining(next) {
                joined = next == ZWJ;
                code_point(line, &mut index);
            } else {
                break;
            }
        }
        let width = match first {
            0x09 => Width::Tab,
            _ if is_full_width(first) || is_emoji(first) => Width::Columns(2),
            _ => Width::Columns(1),
        };
        Some((index, width))
    })
}

const ZWJ: u32 = 0x200D;

/// 前の文字につなげる文字（結合文字・異体字セレクタ・ZWJ）。
const fn is_joining(code_point: u32) -> bool {
    matches!(
        code_point,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xE0100..=0xE01EF
            | ZWJ
    )
}

fn code_point(line: &[u16], index: &mut usize) -> Option<u32> {
    let point = peek_code_point(line, *index)?;
    *index += if point > 0xFFFF { 2 } else { 1 };
    Some(point)
}

fn peek_code_point(line: &[u16], index: usize) -> Option<u32> {
    let unit = *line.get(index)?;
    match (unit, line.get(index + 1)) {
        (0xD800..=0xDBFF, Some(&low @ 0xDC00..=0xDFFF)) => {
            Some(0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(low) - 0xDC00))
        }
        _ => Some(u32::from(unit)),
    }
}

/// Monaco の `isFullWidthCharacter`（CJK などを 2 桁と数える簡易な判定）。
const fn is_full_width(code_point: u32) -> bool {
    matches!(code_point, 0x2E80..=0xD7AF | 0xF900..=0xFAFF | 0xFF01..=0xFF5E)
}

/// Monaco の `isEmojiImprecise`。
const fn is_emoji(x: u32) -> bool {
    matches!(
        x,
        0x1F1E6..=0x1F1FF
            | 8986
            | 8987
            | 9200
            | 9203
            | 9728..=10175
            | 11088
            | 11093
            | 127_744..=128_591
            | 128_640..=128_764
            | 128_992..=129_008
            | 129_280..=129_535
            | 129_648..=129_782
    )
}

/// 行頭の空白とタブの後の、最初の文字の位置。空白とタブだけの行なら `None`（Monaco の
/// `firstNonWhitespaceIndex`）。
fn first_non_whitespace(line: &[u16]) -> Option<usize> {
    line.iter().position(|&unit| unit != SPACE && unit != TAB)
}

/// 1 行の範囲（`end` は LF の手前）。
#[derive(Clone, Copy, Debug)]
struct Line {
    start: usize,
    end: usize,
}

impl Line {
    fn at(text: &[u16], offset: usize) -> Self {
        let offset = offset.min(text.len());
        let start = text[..offset]
            .iter()
            .rposition(|&unit| unit == LF)
            .map_or(0, |index| index + 1);
        let end = text[offset..]
            .iter()
            .position(|&unit| unit == LF)
            .map_or(text.len(), |index| offset + index);
        Self { start, end }
    }

    fn content(self, text: &[u16]) -> &[u16] {
        &text[self.start..self.end]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACES4: IndentOptions = IndentOptions {
        tab_size: 4,
        insert_spaces: true,
    };
    const TABS4: IndentOptions = IndentOptions {
        tab_size: 4,
        insert_spaces: false,
    };

    /// `|` をカーソル、`[` と `]` を選択の始めと終わりとして読む。
    fn parse(marked: &str) -> (Vec<u16>, Range<usize>) {
        let mut text = Vec::new();
        let (mut start, mut end) = (None, None);
        for unit in marked.encode_utf16() {
            match unit {
                0x7C => {
                    start = Some(text.len());
                    end = Some(text.len());
                }
                0x5B => start = Some(text.len()),
                0x5D => end = Some(text.len()),
                _ => text.push(unit),
            }
        }
        let start = start.expect("カーソルか選択の印がない");
        (text, start..end.unwrap_or(start))
    }

    /// 置き換えを当てたテキストに、選択の印を付けて返す。
    fn apply(text: &[u16], edit: &Edit) -> String {
        let mut result = text.to_vec();
        for replacement in edit.replacements.iter().rev() {
            result.splice(replacement.range.clone(), replacement.text.iter().copied());
        }
        let Range { start, end } = edit.selection;
        let mut marked = String::from_utf16_lossy(&result[..start]);
        if start == end {
            marked.push('|');
        } else {
            marked.push('[');
            marked.push_str(&String::from_utf16_lossy(&result[start..end]));
            marked.push(']');
        }
        marked.push_str(&String::from_utf16_lossy(&result[end..]));
        marked
    }

    fn run(
        op: fn(&[u16], Range<usize>, IndentOptions) -> Edit,
        marked: &str,
        options: IndentOptions,
    ) -> String {
        let (text, selection) = parse(marked);
        apply(&text, &op(&text, selection, options))
    }

    #[test]
    fn tabは次のタブ位置まで空白を入れる() {
        assert_eq!(run(tab, "ab|c", SPACES4), "ab  |c");
        assert_eq!(run(tab, "abcd|", SPACES4), "abcd    |");
        assert_eq!(run(tab, "ab|c", TABS4), "ab\t|c");
    }

    #[test]
    fn tabの桁は全角と絵文字を2桁_タブを次のタブ位置までと数える() {
        assert_eq!(run(tab, "あ|", SPACES4), "あ  |");
        assert_eq!(run(tab, "\ta|", SPACES4), "\ta   |");
        assert_eq!(run(tab, "😀a|", SPACES4), "😀a |");
        assert_eq!(run(tab, "e\u{301}|", SPACES4), "e\u{301}   |");
    }

    #[test]
    fn 空白だけの行のtabは上の行の字下げにそろえ_そろっていれば次のタブ位置へ進む() {
        assert_eq!(run(tab, "    a\n\n|", SPACES4), "    a\n\n    |");
        assert_eq!(run(tab, "      a\n  |", SPACES4), "      a\n      |");
        assert_eq!(run(tab, "    a\n    |", SPACES4), "    a\n        |");
        // 上に字下げのある行がなければ 1 段。
        assert_eq!(run(tab, "a\n|", SPACES4), "a\n    |");
        assert_eq!(run(tab, "|", TABS4), "\t|");
        // 上の行の字下げのタブは設定に合わせて直す。
        assert_eq!(run(tab, "\ta\n|", SPACES4), "\ta\n    |");
    }

    #[test]
    fn 一行の一部の選択のtabは選択を字下げ1つ分で置き換える() {
        assert_eq!(run(tab, "a[bc]d", SPACES4), "a   |d");
    }

    #[test]
    fn 複数行の選択のtabは各行を1段深くし_空の行は飛ばす() {
        assert_eq!(
            run(tab, "[a\n\n  b\n\tc]", SPACES4),
            "[    a\n\n    b\n        c]"
        );
        assert_eq!(run(tab, "[a\n b]", TABS4), "[\ta\n\tb]");
    }

    #[test]
    fn 次の行の先頭で終わる選択はその行を含めない() {
        assert_eq!(run(tab, "[a\nb\n]c", SPACES4), "[    a\n    b\n]c");
    }

    #[test]
    fn 一行の全体の選択のtabはその行を字下げする() {
        assert_eq!(run(tab, "x\n[ab]\ny", SPACES4), "x\n[    ab]\ny");
    }

    #[test]
    fn 字下げの中から始まる選択は始まりの位置を動かさない() {
        assert_eq!(run(tab, "  [ab\ncd]", SPACES4), "  [  ab\n    cd]");
        assert_eq!(run(tab, "ab[c\nd]", SPACES4), "    ab[c\n    d]");
    }

    #[test]
    fn shift_tabは各行を前のタブ位置まで浅くする() {
        assert_eq!(run(outdent, "      a|b", SPACES4), "    a|b");
        assert_eq!(run(outdent, "[  a\n\tb\nc]", SPACES4), "[a\nb\nc]");
        assert_eq!(run(outdent, "\t\ta|", TABS4), "\ta|");
    }

    #[test]
    fn 字下げのない行のshift_tabは何も変えない() {
        let (text, selection) = parse("a|b");
        let edit = outdent(&text, selection.clone(), SPACES4);
        assert_eq!(edit, Edit::unchanged(selection));
    }

    #[test]
    fn 空白だけの行のshift_tabはカーソルを字下げの末尾に置く() {
        assert_eq!(run(outdent, "  |      ", SPACES4), "    |");
    }

    fn backspace(marked: &str) -> Option<String> {
        let (text, selection) = parse(marked);
        delete_backward(&text, selection.start, SPACES4).map(|edit| apply(&text, &edit))
    }

    #[test]
    fn 字下げの中のbackspaceは前のタブ位置まで消す() {
        assert_eq!(backspace("        |a").as_deref(), Some("    |a"));
        assert_eq!(backspace("      |a").as_deref(), Some("    |a"));
        assert_eq!(backspace("    |    ").as_deref(), Some("|    "));
        assert_eq!(backspace("\t\t|a").as_deref(), Some("\t|a"));
        assert_eq!(backspace("  \t|a").as_deref(), Some("|a"));
    }

    #[test]
    fn 字下げの外と行頭のbackspaceはふつうの削除に任せる() {
        for marked in ["    a|", "|    a", "a\n|b", "    a |"] {
            assert_eq!(backspace(marked), None, "{marked}");
        }
    }

    fn enter(marked: &str, options: IndentOptions) -> Edit {
        let (text, selection) = parse(marked);
        newline(&text, selection, options)
    }

    #[test]
    fn enterはカーソルより前の字下げを引き継ぐ() {
        let check = |marked: &str, options: IndentOptions, expected: &str| {
            let (text, _) = parse(marked);
            assert_eq!(apply(&text, &enter(marked, options)), expected, "{marked}");
        };
        check("    ab|c", SPACES4, "    ab\n    |c");
        check("  |  ab", SPACES4, "  \n  |  ab");
        check("\tab|", SPACES4, "\tab\n    |");
        check("    a[b]c", TABS4, "    a\n\t|c");
        check("ab|", SPACES4, "ab\n|");
    }

    #[test]
    fn enterで入れた空白だけの行を自動の空白として覚える() {
        assert_eq!(enter("    a|", SPACES4).auto_whitespace, Some(6));
        // カーソルの後ろが空白だけでも、新しい行は空白だけになる。
        assert_eq!(enter("    a|  ", SPACES4).auto_whitespace, Some(6));
        // 字下げのない行、文字の残る行、空の新しい行、選択のある Enter は覚えない。
        for marked in ["a|", "    a|b", "|", "    [a]"] {
            assert_eq!(enter(marked, SPACES4).auto_whitespace, None, "{marked}");
        }
    }

    #[test]
    fn tabで空白だけの行に入れた字下げを自動の空白として覚える() {
        let auto = |marked: &str| {
            let (text, selection) = parse(marked);
            tab(&text, selection, SPACES4).auto_whitespace
        };
        assert_eq!(auto("a\n|"), Some(2));
        assert_eq!(auto("    a\n    |"), Some(6));
        // 空でない行を字下げで置き換えたときと、文字のある行に入れたときは覚えない。
        assert_eq!(auto("    a\n  |"), None);
        assert_eq!(auto("a|"), None);
    }

    /// 前の編集の自動の空白の行 `trim` を、Enter と一緒に空にした結果。
    fn enter_trimming(marked: &str, trim: usize) -> String {
        let (text, selection) = parse(marked);
        let edit = trim_auto_whitespace(&text, newline(&text, selection, SPACES4), trim);
        apply(&text, &edit)
    }

    #[test]
    fn 続けてenterを押すと自動の空白の行を空にする() {
        let (text, selection) = parse("    a\n    |");
        let edit = trim_auto_whitespace(&text, newline(&text, selection, SPACES4), 6);
        assert_eq!(apply(&text, &edit), "    a\n\n    |");
        // 空にした分だけ前に寄った、新しい行の先頭を覚える。
        assert_eq!(edit.auto_whitespace, Some(7));
        // 置き換えは 1 つにまとめる（NSTextView に重ならない範囲を渡すため）。
        assert_eq!(edit.replacements.len(), 1);
    }

    #[test]
    fn 自動の空白の行の行頭で押したenterはその行を空にする() {
        assert_eq!(enter_trimming("a\n|    ", 2), "a\n\n|");
    }

    #[test]
    fn 離れた行の自動の空白はその行を空にし_後ろの位置を前に寄せる() {
        assert_eq!(enter_trimming("    \nab|", 0), "\nab\n|");
        assert_eq!(enter_trimming("a|\n    ", 2), "a\n|\n");
    }

    #[test]
    fn 自動の空白の行に文字が入ったり行の途中に改行が入ったりすれば空にしない() {
        assert_eq!(enter_trimming("    a\n    b|", 6), "    a\n    b\n    |");
        assert_eq!(enter_trimming("    a\n  |  ", 6), "    a\n  \n  |  ");
        // 位置が行頭でない・範囲の外。
        assert_eq!(enter_trimming("ab|", 1), "ab\n|");
        assert_eq!(enter_trimming("ab|", 9), "ab\n|");
    }

    #[test]
    fn 何も変えない編集では自動の空白の行を空にしない() {
        let (text, selection) = parse("    \na|b");
        let unchanged = outdent(&text, selection, SPACES4);
        assert_eq!(trim_auto_whitespace(&text, unchanged.clone(), 0), unchanged);
    }

    #[test]
    fn 置き換えの後の位置はmonacoの印と同じく境目で粘る() {
        let insert_at_zero = [Replacement {
            range: 0..0,
            text: vec![SPACE; 4],
        }];
        assert_eq!(track(0, true, &insert_at_zero), 0);
        assert_eq!(track(0, false, &insert_at_zero), 4);
        let replace = [Replacement {
            range: 2..6,
            text: vec![SPACE; 2],
        }];
        assert_eq!(track(1, false, &replace), 1);
        assert_eq!(track(4, false, &replace), 4);
        assert_eq!(track(6, false, &replace), 4);
        assert_eq!(track(8, false, &replace), 6);
    }
}
