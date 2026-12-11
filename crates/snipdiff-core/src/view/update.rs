//! 表示モデルどうしの差分: 古い世代から新しい世代へ差し替えるときに、ペインごとに何を変えるか（設計書 4 章）。
//!
//! mac 側は結果を次のように写すだけにする。
//! 1. 新しい世代の表示モデル（`Rc`）に差し替えてから、`text_edit` を `replaceCharactersInRange` に写す
//!    （置き換えた行のレイアウトと再描画は `TextKit` が行い、余白のデリゲートは新しい世代を読む）。
//! 2. `gap_changed` の行を `invalidateLayoutForCharacterRange` に写す（余白を取り直させる）。
//! 3. `decoration_changed` の行のうち表示範囲と重なるものを `setNeedsDisplayInRect` に写す。

use std::ops::Range;

use crate::text::LineIndex;

use super::model::{PaneModel, SideBySideModel, ViewLine};

/// ペインのテキストと、その行頭位置の索引。表示行 n はテキストの行 n に対応する。
///
/// Side by Side では、ペインのテキストはその側の全文で、索引もその側のもの。
#[derive(Clone, Copy, Debug)]
pub struct PaneText<'a> {
    /// ペインのテキスト（表示行を LF でつないだもの）。
    pub text: &'a [u16],
    /// `text` の行頭位置の索引。
    pub index: &'a LineIndex,
}

impl<'a> PaneText<'a> {
    /// `text` とその索引の組。
    ///
    /// 前提: `index` は `text` から作ったもの。
    #[must_use]
    pub fn new(text: &'a [u16], index: &'a LineIndex) -> Self {
        debug_assert_eq!(
            text.len(),
            index.text_len(),
            "索引を作ったテキストと長さが違う"
        );
        Self { text, index }
    }

    fn line(&self, line: u32) -> &'a [u16] {
        self.index.line_text(self.text, line)
    }

    /// 行 `line`（1 始まり、行数 + 1 まで）の先頭のオフセット。行数 + 1 は、最後の行の後ろに
    /// LF があるとみなした位置（テキストの長さ + 1）。
    fn virtual_line_start(&self, line: u32) -> usize {
        if line > self.index.line_count() {
            self.index.text_len() + 1
        } else {
            self.index.line_start(line)
        }
    }
}

/// 古い世代と新しい世代の表示行の対応。前後で一致する行（`prefix` と `suffix`）は中身が同じで、
/// 間の行は置き換わった。表示行の番号は 1 始まり。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineMap {
    prefix: u32,
    suffix: u32,
    old_count: u32,
    new_count: u32,
}

impl LineMap {
    /// 何も変わらない対応（行数 `line_count`）。
    #[must_use]
    pub const fn identity(line_count: u32) -> Self {
        Self {
            prefix: line_count,
            suffix: 0,
            old_count: line_count,
            new_count: line_count,
        }
    }

    /// 先頭から一致する行の数。
    #[must_use]
    pub const fn prefix(&self) -> u32 {
        self.prefix
    }

    /// 末尾から一致する行の数。
    #[must_use]
    pub const fn suffix(&self) -> u32 {
        self.suffix
    }

    /// 古い世代の行数。
    #[must_use]
    pub const fn old_count(&self) -> u32 {
        self.old_count
    }

    /// 新しい世代の行数。
    #[must_use]
    pub const fn new_count(&self) -> u32 {
        self.new_count
    }

    /// 置き換わった古い行の範囲（1 始まり、`end` は含まない）。
    #[must_use]
    pub const fn replaced_old(&self) -> Range<u32> {
        self.prefix + 1..self.old_count - self.suffix + 1
    }

    /// 置き換わった新しい行の範囲（1 始まり、`end` は含まない）。
    #[must_use]
    pub const fn replaced_new(&self) -> Range<u32> {
        self.prefix + 1..self.new_count - self.suffix + 1
    }

    /// 古い行 `old_line` が中身を変えずに残ったなら、新しい世代での番号。置き換わったなら `None`。
    #[must_use]
    pub fn kept_line(&self, old_line: u32) -> Option<u32> {
        if old_line == 0 || old_line > self.old_count {
            return None;
        }
        if old_line <= self.prefix {
            return Some(old_line);
        }
        let suffix_start = self.old_count - self.suffix + 1;
        (old_line >= suffix_start).then(|| old_line - suffix_start + self.replaced_new().end)
    }

    /// 古い行 `old_line` に最も近い新しい行。残った行はその行、置き換わった行は置き換わった範囲の中の
    /// 同じ順番の行（範囲より後ろなら範囲の最後の行）、置き換わった範囲が空なら直後の行（なければ最後の行）。
    /// スクロール位置を保つのに使う。
    #[must_use]
    pub fn nearest_new_line(&self, old_line: u32) -> u32 {
        let old_line = old_line.clamp(1, self.old_count.max(1));
        if let Some(line) = self.kept_line(old_line) {
            return line;
        }
        let replaced = self.replaced_new();
        let line = if replaced.is_empty() {
            replaced.start
        } else {
            (replaced.start + (old_line - self.prefix - 1)).min(replaced.end - 1)
        };
        line.clamp(1, self.new_count.max(1))
    }
}

/// ペインのテキストの置換。前後で一致する行を除いた、行の境目にそろった範囲。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextEdit {
    /// 置き換える範囲（古いテキストの UTF-16 のオフセット）。
    pub old_range: Range<usize>,
    /// 置き換えた後の範囲（新しいテキストの UTF-16 のオフセット）。入れる文字列は新しいテキストの
    /// この範囲を切り出したもの。
    pub new_range: Range<usize>,
    /// 置き換わった古い表示行（1 始まり、`end` は含まない）。
    pub old_lines: Range<u32>,
    /// 置き換えた後の新しい表示行（1 始まり、`end` は含まない）。
    pub new_lines: Range<u32>,
}

/// 1 つのペインの差し替えの内容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneUpdate {
    /// テキストの置換。テキストが変わらないなら `None`。
    pub text_edit: Option<TextEdit>,
    /// 古い世代と新しい世代の表示行の対応。スクロール位置と選択を写すのに使う。
    pub line_map: LineMap,
    /// すき間の段数が変わった表示行（新しい世代の番号、1 始まり、`end` は含まない、昇順）。
    /// `line_count() + 1` は末尾のすき間。`text_edit` で置き換えた行は含めない。
    pub gap_changed: Vec<Range<u32>>,
    /// 装飾（行の種類か文字範囲）が変わった表示行（新しい世代の番号、昇順）。
    /// `text_edit` で置き換えた行は含めない。
    pub decoration_changed: Vec<Range<u32>>,
}

impl PaneUpdate {
    /// 何も変える必要がないか。
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.text_edit.is_none()
            && self.gap_changed.is_empty()
            && self.decoration_changed.is_empty()
    }
}

/// Side by Side の差し替えの内容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideBySideUpdate {
    /// 元の側（左）。
    pub original: PaneUpdate,
    /// 変更後の側（右）。
    pub modified: PaneUpdate,
}

/// Side by Side の左右のテキスト。
#[derive(Clone, Copy, Debug)]
pub struct SideBySideText<'a> {
    /// 元の側（左）。
    pub original: PaneText<'a>,
    /// 変更後の側（右）。
    pub modified: PaneText<'a>,
}

/// 古い世代の表示モデル（とテキスト）から新しい世代へ差し替えるときの、左右それぞれの内容。
#[must_use]
pub fn diff_side_by_side(
    old: &SideBySideModel,
    old_text: SideBySideText<'_>,
    new: &SideBySideModel,
    new_text: SideBySideText<'_>,
) -> SideBySideUpdate {
    SideBySideUpdate {
        original: diff_pane(
            old.original(),
            old_text.original,
            new.original(),
            new_text.original,
        ),
        modified: diff_pane(
            old.modified(),
            old_text.modified,
            new.modified(),
            new_text.modified,
        ),
    }
}

/// 古い世代のペインから新しい世代のペインへ差し替えるときの内容。
///
/// 前提: `old_text`・`new_text` の行数は、それぞれ `old`・`new` の表示行の数と同じ。
#[must_use]
pub fn diff_pane(
    old: &PaneModel,
    old_text: PaneText<'_>,
    new: &PaneModel,
    new_text: PaneText<'_>,
) -> PaneUpdate {
    debug_assert_eq!(
        old.line_count(),
        old_text.index.line_count(),
        "古いペインのテキストと表示行の数が違う"
    );
    debug_assert_eq!(
        new.line_count(),
        new_text.index.line_count(),
        "新しいペインのテキストと表示行の数が違う"
    );
    let line_map = LineMap::between(old_text, new_text);
    let text_edit = text_edit(&line_map, old_text, new_text);

    let mut gap_changed = RangeCollector::default();
    let mut decoration_changed = RangeCollector::default();
    let kept = (1..=line_map.prefix).chain(line_map.replaced_old().end..=line_map.old_count);
    for old_line in kept {
        let Some(new_line) = line_map.kept_line(old_line) else {
            continue;
        };
        let (Some(before), Some(after)) = (old.line(old_line), new.line(new_line)) else {
            continue;
        };
        if before.gap_before != after.gap_before || before.fold_before != after.fold_before {
            gap_changed.push(new_line);
        }
        if !same_decoration(before, after) {
            decoration_changed.push(new_line);
        }
    }
    let last = new.line_count() + 1;
    if old.trailing_gap() != new.trailing_gap()
        || old.fold_before(old.line_count() + 1) != new.fold_before(last)
    {
        gap_changed.push(last);
    }
    PaneUpdate {
        text_edit,
        line_map,
        gap_changed: gap_changed.finish(),
        decoration_changed: decoration_changed.finish(),
    }
}

/// 差し替え `update` で、行の位置がずれるか。行数かすき間が変わると、その下の行がずれる。
///
/// 前提: `update` は `diff_pane(old, …, new, …)` の結果。
pub(super) fn rows_shift(old: &PaneModel, new: &PaneModel, update: &PaneUpdate) -> bool {
    let map = &update.line_map;
    if map.old_count() != map.new_count() || !update.gap_changed.is_empty() {
        return true;
    }
    // 置き換えた行のすき間は `gap_changed` に入らない（一致した行だけを比べる）ので、ここで比べる。
    // 行数が同じなら、置き換えた行は前後の世代で同じ番号に並ぶ。
    map.replaced_new().any(|line| {
        let gaps = |model: &PaneModel| {
            model
                .line(line)
                .map(|view_line| (view_line.gap_before, view_line.fold_before))
        };
        gaps(old) != gaps(new)
    })
}

/// 表示行の番号を、昇順につないだ範囲にする。
pub(super) fn collect_lines(lines: impl IntoIterator<Item = u32>) -> Vec<Range<u32>> {
    let mut lines: Vec<u32> = lines.into_iter().collect();
    lines.sort_unstable();
    lines.dedup();
    let mut ranges = RangeCollector::default();
    for line in lines {
        ranges.push(line);
    }
    ranges.finish()
}

fn same_decoration(before: &ViewLine, after: &ViewLine) -> bool {
    before.kind == after.kind
        && before.source == after.source
        && before.counterpart == after.counterpart
        && before.char_ranges == after.char_ranges
}

impl LineMap {
    /// 古い世代と新しい世代のテキストを行で比べ、前後で中身が一致する行の数を数える。
    #[must_use]
    pub fn between(old: PaneText<'_>, new: PaneText<'_>) -> Self {
        line_map(old, new)
    }
}

fn line_map(old: PaneText<'_>, new: PaneText<'_>) -> LineMap {
    let old_count = old.index.line_count();
    let new_count = new.index.line_count();
    if old.text == new.text {
        return LineMap::identity(old_count);
    }
    let common = old_count.min(new_count);
    let prefix = (1..=common)
        .find(|&line| old.line(line) != new.line(line))
        .map_or(common, |line| line - 1);
    let suffix = (0..common - prefix)
        .find(|&k| old.line(old_count - k) != new.line(new_count - k))
        .unwrap_or(common - prefix);
    LineMap {
        prefix,
        suffix,
        old_count,
        new_count,
    }
}

/// 置き換わった行の範囲を、UTF-16 のオフセットの置換にする。
///
/// 置き換わった行のそれぞれの後ろの LF を一緒に置き換える。ただし後ろに一致する行がない（`suffix` が 0）
/// ときは最後の行に LF がないので、代わりに直前の LF から置き換える。
fn text_edit(map: &LineMap, old: PaneText<'_>, new: PaneText<'_>) -> Option<TextEdit> {
    let old_lines = map.replaced_old();
    let new_lines = map.replaced_new();
    if old_lines.is_empty() && new_lines.is_empty() {
        return None;
    }
    let span = |text: PaneText<'_>, lines: &Range<u32>| {
        let start = text.virtual_line_start(lines.start);
        let end = text.virtual_line_start(lines.end);
        if map.suffix > 0 {
            start..end
        } else if map.prefix > 0 {
            start - 1..end - 1
        } else {
            0..text.index.text_len()
        }
    };
    Some(TextEdit {
        old_range: span(old, &old_lines),
        new_range: span(new, &new_lines),
        old_lines,
        new_lines,
    })
}

/// 昇順に届く行番号を、連続する範囲にまとめる。
#[derive(Default)]
struct RangeCollector {
    ranges: Vec<Range<u32>>,
}

impl RangeCollector {
    fn push(&mut self, line: u32) {
        match self.ranges.last_mut() {
            Some(last) if last.end == line => last.end = line + 1,
            _ => self.ranges.push(line..line + 1),
        }
    }

    fn finish(self) -> Vec<Range<u32>> {
        self.ranges
    }
}
