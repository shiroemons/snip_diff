//! 変更のない範囲の折りたたみ（Monaco 0.54 の差分エディタの hideUnchangedRegions。設計書 4 章）。
//!
//! 範囲の決め方は Monaco の `UnchangedRegion.fromDiffs` を、展開の操作は `UnchangedRegion` の
//! `showMoreAbove` などを移す。数は現行の設定（ComparisonPanel.tsx の `hideUnchangedRegions`）と同じく、
//! 前後に残す行・隠す最小の行数・帯を押して開く行数がどれも 3 行。
//!
//! 差分を計算し直したときの展開の状態の引き継ぎは、Monaco の `updateUnchangedRegions` と同じく
//! 「前に見えていた行は見えたままにする」。Monaco はエディタの装飾で前の範囲を編集に追従させるが、
//! ここでは前の世代と今の世代のテキストを行で比べた対応（`LineMap`）で前の範囲をずらす。

use std::ops::Range;
use std::sync::Arc;

use crate::diff::{DetailedLineRangeMapping, LineRange};

use super::projection::SideText;
use super::update::LineMap;

/// 変更の前後に残す行の数（Monaco の `hideUnchangedRegions.contextLineCount`）。
pub const CONTEXT_LINES: u32 = 3;
/// これより少ない行は隠さない（`hideUnchangedRegions.minimumLineCount`）。
pub const MIN_HIDDEN_LINES: u32 = 3;
/// 帯を押したときに、上と下からそれぞれ開く行の数（`hideUnchangedRegions.revealLineCount`）。
pub const REVEAL_LINES: u32 = 3;

/// 変更のない範囲 1 つと、その中で見せている行（Monaco の `UnchangedRegion`）。
///
/// 範囲は左右で同じ行数で、元の側の `original_start` 行目と変更後の側の `modified_start` 行目から
/// `line_count` 行ずつ並ぶ。上から `visible_top` 行と下から `visible_bottom` 行を見せ、間を隠す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnchangedRegion {
    original_start: u32,
    modified_start: u32,
    line_count: u32,
    visible_top: u32,
    visible_bottom: u32,
}

impl UnchangedRegion {
    /// 見せる行の数は範囲の内側に丸める（Monaco の `setState`）。
    #[must_use]
    pub const fn new(
        original_start: u32,
        modified_start: u32,
        line_count: u32,
        visible_top: u32,
        visible_bottom: u32,
    ) -> Self {
        let mut region = Self {
            original_start,
            modified_start,
            line_count,
            visible_top: 0,
            visible_bottom: 0,
        };
        region.set_state(visible_top, visible_bottom);
        region
    }

    #[must_use]
    pub const fn original_start(&self) -> u32 {
        self.original_start
    }

    #[must_use]
    pub const fn modified_start(&self) -> u32 {
        self.modified_start
    }

    #[must_use]
    pub const fn line_count(&self) -> u32 {
        self.line_count
    }

    #[must_use]
    pub const fn visible_top(&self) -> u32 {
        self.visible_top
    }

    #[must_use]
    pub const fn visible_bottom(&self) -> u32 {
        self.visible_bottom
    }

    /// 隠している行の数。
    #[must_use]
    pub const fn hidden_count(&self) -> u32 {
        self.line_count - self.visible_top - self.visible_bottom
    }

    /// 元の側で隠している行（1 始まり、終わりは含まない）。
    #[must_use]
    pub const fn hidden_original(&self) -> Range<u32> {
        let start = self.original_start + self.visible_top;
        start..start + self.hidden_count()
    }

    /// 変更後の側で隠している行。
    #[must_use]
    pub const fn hidden_modified(&self) -> Range<u32> {
        let start = self.modified_start + self.visible_top;
        start..start + self.hidden_count()
    }

    /// 上の隠した行を `count` 行見せる（Monaco の `showMoreAbove`）。
    pub const fn show_more_above(&mut self, count: u32) {
        let max = self.line_count - self.visible_bottom;
        self.visible_top = min(self.visible_top.saturating_add(count), max);
    }

    /// 下の隠した行を `count` 行見せる（Monaco の `showMoreBelow`）。
    pub const fn show_more_below(&mut self, count: u32) {
        let max = self.line_count - self.visible_top;
        self.visible_bottom = min(self.visible_bottom.saturating_add(count), max);
    }

    /// すべて見せる（Monaco の `showAll`）。
    pub const fn show_all(&mut self) {
        self.visible_bottom = self.line_count - self.visible_top;
    }

    const fn set_state(&mut self, visible_top: u32, visible_bottom: u32) {
        self.visible_top = min(visible_top, self.line_count);
        self.visible_bottom = min(visible_bottom, self.line_count - self.visible_top);
    }

    /// 変更後の側の `hidden` だけを隠す（Monaco の `setHiddenModifiedRange`）。
    const fn set_hidden_modified(&mut self, hidden: Range<u32>) {
        let top = hidden.start.saturating_sub(self.modified_start);
        let bottom = (self.modified_start + self.line_count).saturating_sub(hidden.end);
        self.set_state(top, bottom);
    }
}

const fn min(a: u32, b: u32) -> u32 {
    if a < b { a } else { b }
}

/// 差分の変更の間の、変更のない範囲（Monaco の `LineRangeMapping.inverse`）。左右の長さは同じ。
fn unchanged_spans(
    changes: &[DetailedLineRangeMapping],
    original_count: u32,
    modified_count: u32,
) -> Vec<(LineRange, LineRange)> {
    let mut spans = Vec::with_capacity(changes.len() + 1);
    let mut original_end = 1;
    let mut modified_end = 1;
    let ends = changes
        .iter()
        .map(|change| (change.original, change.modified))
        .chain([(
            LineRange::new(original_count + 1, original_count + 1),
            LineRange::new(modified_count + 1, modified_count + 1),
        )]);
    for (original, modified) in ends {
        // 壊れた差分（前の変更と重なるもの）でも範囲が逆向きにならないように丸める。
        let original_span = LineRange::new(original_end, original.start.max(original_end));
        let modified_span = LineRange::new(modified_end, modified.start.max(modified_end));
        if !modified_span.is_empty() {
            spans.push((original_span, modified_span));
        }
        original_end = original.end_exclusive.max(original_end);
        modified_end = modified.end_exclusive.max(modified_end);
    }
    spans
}

/// 差分から、折りたためる範囲を決める（Monaco の `UnchangedRegion.fromDiffs`）。どの範囲もすべて隠す。
///
/// 変更が 1 つもないとき、Monaco は文書の全体を 1 つの帯にするが、ここでは折りたたまない。
/// 見せる行が 1 行もない表示は作れず、比べる相手のない全文を帯の向こうに隠しても役に立たないため。
#[must_use]
pub fn unchanged_regions(
    changes: &[DetailedLineRangeMapping],
    original_count: u32,
    modified_count: u32,
) -> Vec<UnchangedRegion> {
    let mut regions = Vec::new();
    for (original, modified) in unchanged_spans(changes, original_count, modified_count) {
        let mut original_start = original.start;
        let mut modified_start = modified.start;
        let mut length = original.len().min(modified.len());
        let at_start = original_start == 1 && modified_start == 1;
        let at_end = original_start + length == original_count + 1
            && modified_start + length == modified_count + 1;
        if at_start && at_end {
            continue;
        }
        if (at_start || at_end) && length >= CONTEXT_LINES + MIN_HIDDEN_LINES {
            // 文書の端の側には変更がないので、変更のある側にだけ行を残す。
            if !at_start {
                original_start += CONTEXT_LINES;
                modified_start += CONTEXT_LINES;
            }
            length -= CONTEXT_LINES;
        } else if length >= CONTEXT_LINES * 2 + MIN_HIDDEN_LINES {
            original_start += CONTEXT_LINES;
            modified_start += CONTEXT_LINES;
            length -= CONTEXT_LINES * 2;
        } else {
            continue;
        }
        regions.push(UnchangedRegion::new(
            original_start,
            modified_start,
            length,
            0,
            0,
        ));
    }
    regions
}

/// 前の世代の折りたたみの状態と、前の世代から今の世代への行の対応。
#[derive(Clone, Copy, Debug)]
pub struct FoldHistory<'a> {
    /// 前の世代の範囲。
    pub regions: &'a [UnchangedRegion],
    /// 元の側の行の対応。
    pub original: &'a LineMap,
    /// 変更後の側の行の対応。
    pub modified: &'a LineMap,
}

/// 差分から折りたためる範囲を決め、前の世代で見えていた行は見えたままにする
/// （Monaco の `updateUnchangedRegions` と `UnchangedRegion.setVisibleRanges`）。
///
/// - `history` がなければ（折りたたみを始めたばかり）、どの範囲もすべて隠す。
/// - どちらかの側のテキストが全部置き換わった（前の世代と同じ行が 1 行もない）ときも、すべて隠す。
///   貼り付けで中身を差し替えたときに、前の表示の見え方を引き継がないようにするため。
/// - それ以外は、前の世代で隠していた変更後の側の行を今の世代の行に写し、写した行だけを隠す。
///   置き換わった行（利用者が今編集している行）は隠さない。範囲の中で隠す行が飛び飛びになったら、
///   範囲を隠す行のまとまりごとに分ける。
#[must_use]
pub fn carry_over(
    changes: &[DetailedLineRangeMapping],
    original_count: u32,
    modified_count: u32,
    history: Option<FoldHistory<'_>>,
) -> Vec<UnchangedRegion> {
    let regions = unchanged_regions(changes, original_count, modified_count);
    let Some(history) = history
        .filter(|history| has_kept_lines(history.original) && has_kept_lines(history.modified))
    else {
        return regions;
    };
    let mut hidden = vec![false; modified_count as usize + 1];
    for region in history.regions {
        for old_line in region.hidden_modified() {
            if let Some(line) = history.modified.kept_line(old_line)
                && let Some(slot) = hidden.get_mut(line as usize)
            {
                *slot = true;
            }
        }
    }
    let mut result = Vec::with_capacity(regions.len());
    for region in regions {
        split_by_hidden(region, &hidden, &mut result);
    }
    result
}

/// ある世代の折りたたみの状態: 範囲と、範囲を決めたときの左右のテキスト。次の世代に引き継ぐのに使う。
#[derive(Clone, Debug)]
pub struct FoldState {
    /// 範囲（上から順）。
    pub regions: Arc<[UnchangedRegion]>,
    /// 範囲を決めた左のテキスト。
    pub original: SideText,
    /// 範囲を決めた右のテキスト。
    pub modified: SideText,
}

/// 差分 `changes`（左右のテキスト `original`・`modified` の差分）の折りたたむ範囲。前の世代の状態
/// `previous` があれば、そこで見えていた行は見えたままにする（`carry_over`）。
#[must_use]
pub fn fold_regions(
    changes: &[DetailedLineRangeMapping],
    original: &SideText,
    modified: &SideText,
    previous: Option<&FoldState>,
) -> Vec<UnchangedRegion> {
    let maps = previous.map(|previous| {
        (
            LineMap::between(previous.original.pane_text(), original.pane_text()),
            LineMap::between(previous.modified.pane_text(), modified.pane_text()),
        )
    });
    let history = previous
        .zip(maps.as_ref())
        .map(|(previous, (original, modified))| FoldHistory {
            regions: &previous.regions,
            original,
            modified,
        });
    carry_over(
        changes,
        original.line_count(),
        modified.line_count(),
        history,
    )
}

/// 前の世代と同じ行が残っているか。
const fn has_kept_lines(map: &LineMap) -> bool {
    map.prefix() > 0 || map.suffix() > 0
}

/// `region` の中で `hidden` の行だけを隠すように、範囲を分けて `out` に足す
/// （Monaco の `setVisibleRanges`）。
fn split_by_hidden(region: UnchangedRegion, hidden: &[bool], out: &mut Vec<UnchangedRegion>) {
    let start = region.modified_start;
    let end = start + region.line_count;
    let runs = hidden_runs(hidden, start..end);
    if runs.is_empty() {
        let mut shown = region;
        shown.show_all();
        out.push(shown);
        return;
    }
    let mut original_start = region.original_start;
    let mut modified_start = start;
    let last = runs.len() - 1;
    for (index, run) in runs.into_iter().enumerate() {
        let length = if index == last { end } else { run.end } - modified_start;
        let mut piece = UnchangedRegion::new(original_start, modified_start, length, 0, 0);
        piece.set_hidden_modified(run);
        original_start += length;
        modified_start += length;
        out.push(piece);
    }
}

/// `lines` のうち `hidden` が真の行のまとまり（上から順）。
fn hidden_runs(hidden: &[bool], lines: Range<u32>) -> Vec<Range<u32>> {
    let mut runs: Vec<Range<u32>> = Vec::new();
    for line in lines {
        if !hidden.get(line as usize).copied().unwrap_or(false) {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.end == line => run.end = line + 1,
            _ => runs.push(line..line + 1),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::LineIndex;
    use crate::view::update::{LineMap, PaneText};

    fn change(original: Range<u32>, modified: Range<u32>) -> DetailedLineRangeMapping {
        DetailedLineRangeMapping {
            original: LineRange::new(original.start, original.end),
            modified: LineRange::new(modified.start, modified.end),
            inner_changes: None,
        }
    }

    /// (元の側の始まり, 変更後の側の始まり, 行数, 上に見せる行, 下に見せる行)
    fn shape(regions: &[UnchangedRegion]) -> Vec<(u32, u32, u32, u32, u32)> {
        regions
            .iter()
            .map(|region| {
                (
                    region.original_start(),
                    region.modified_start(),
                    region.line_count(),
                    region.visible_top(),
                    region.visible_bottom(),
                )
            })
            .collect()
    }

    #[test]
    fn 変更の前後3行を残して間を隠す() {
        // 30 行の 15 行目だけを書き換えた。
        let regions = unchanged_regions(&[change(15..16, 15..16)], 30, 30);
        // 先頭は 1〜11 行目のうち上の 1〜11 を、末尾の 3 行を残して隠す。
        // 文書の先頭の範囲は下に 3 行、末尾の範囲は上に 3 行だけ残す。
        assert_eq!(shape(&regions), [(1, 1, 11, 0, 0), (19, 19, 12, 0, 0)]);
        assert_eq!(regions[0].hidden_modified(), 1..12);
        assert_eq!(regions[1].hidden_modified(), 19..31);
    }

    #[test]
    fn 変更の間が短ければ隠さない() {
        // 変更の間の 8 行は、前後の 3 行ずつを残すと 2 行しか隠せず、最小の 3 行に届かない。
        let regions = unchanged_regions(&[change(2..3, 2..3), change(11..12, 11..12)], 12, 12);
        assert_eq!(shape(&regions), []);
        // 9 行なら 3 行を隠す。
        let regions = unchanged_regions(&[change(2..3, 2..3), change(12..13, 12..13)], 13, 13);
        assert_eq!(shape(&regions), [(6, 6, 3, 0, 0)]);
    }

    #[test]
    fn 左右で行の位置がずれても同じ行数を隠す() {
        // 右の 2 行目に 2 行を足した。後ろの変更のない範囲は右で 2 行下にある。
        let regions = unchanged_regions(&[change(2..2, 2..4)], 20, 22);
        assert_eq!(shape(&regions), [(5, 7, 16, 0, 0)]);
    }

    #[test]
    fn 変更がなければ折りたたまない() {
        assert_eq!(unchanged_regions(&[], 100, 100), []);
    }

    #[test]
    fn 帯を押すと上下から開き_開ききると隠す行がなくなる() {
        let mut region = UnchangedRegion::new(1, 1, 8, 0, 0);
        region.show_more_above(REVEAL_LINES);
        region.show_more_below(REVEAL_LINES);
        assert_eq!((region.visible_top(), region.visible_bottom()), (3, 3));
        assert_eq!(region.hidden_modified(), 4..6);
        region.show_more_above(REVEAL_LINES);
        assert_eq!(region.hidden_count(), 0);
        region.show_more_below(REVEAL_LINES);
        assert_eq!((region.visible_top(), region.visible_bottom()), (5, 3));
    }

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn lines(count: u32, changed: &[u32]) -> String {
        (1..=count)
            .map(|line| {
                if changed.contains(&line) {
                    format!("changed {line}")
                } else {
                    format!("line {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn line_map(old: &str, new: &str) -> LineMap {
        let (old, new) = (utf16(old), utf16(new));
        let (old_index, new_index) = (LineIndex::new(&old), LineIndex::new(&new));
        LineMap::between(
            PaneText::new(&old, &old_index),
            PaneText::new(&new, &new_index),
        )
    }

    /// 前の世代の範囲 `previous` を、左は変えずに右を `before` から `after` に変えた世代へ引き継ぐ。
    fn carried(
        previous: &[UnchangedRegion],
        changes: &[DetailedLineRangeMapping],
        count: u32,
        (before, after): (&str, &str),
    ) -> Vec<UnchangedRegion> {
        let original = lines(count, &[]);
        let identity = line_map(&original, &original);
        let modified = line_map(before, after);
        carry_over(
            changes,
            count,
            count,
            Some(FoldHistory {
                regions: previous,
                original: &identity,
                modified: &modified,
            }),
        )
    }

    #[test]
    fn 開いた行は編集の後も開いたまま() {
        // 前の世代: 30 行の 2 行目を変えた。後ろの範囲（6〜30 行目）を上下から 3 行ずつ開いた。
        let mut previous = unchanged_regions(&[change(2..3, 2..3)], 30, 30);
        previous[0].show_more_above(REVEAL_LINES);
        previous[0].show_more_below(REVEAL_LINES);
        assert_eq!(previous[0].hidden_modified(), 9..28);
        // 今の世代: 右の 18 行目も書き換えた。
        let regions = carried(
            &previous,
            &[change(2..3, 2..3), change(18..19, 18..19)],
            30,
            (&lines(30, &[2]), &lines(30, &[2, 18])),
        );
        // 新しい範囲は 6〜14 行目と 22〜30 行目。開いていた 6〜8 行目と 28〜30 行目は見えたまま。
        assert_eq!(shape(&regions), [(6, 6, 9, 3, 0), (22, 22, 9, 0, 3)]);
    }

    #[test]
    fn 開いた範囲は編集の後も開いたまま() {
        // 前の世代: 30 行の 15 行目を変えた。先頭の範囲をすべて開いた。
        let mut previous = unchanged_regions(&[change(15..16, 15..16)], 30, 30);
        previous[0].show_all();
        // 今の世代: 右の 28 行目も書き換えた。
        let regions = carried(
            &previous,
            &[change(15..16, 15..16), change(28..29, 28..29)],
            30,
            (&lines(30, &[15]), &lines(30, &[15, 28])),
        );
        // 先頭の範囲は開いたまま。15 行目と 28 行目の間の 19〜24 行目は前も隠していたので隠す。
        assert_eq!(shape(&regions), [(1, 1, 11, 0, 11), (19, 19, 6, 0, 0)]);
    }

    #[test]
    fn 前に見えていた行を挟むと範囲が分かれる() {
        // 前の世代: 40 行の 10 行目と 20 行目を変えた。隠していたのは 1〜6・14〜16・24〜40 行目。
        let previous = unchanged_regions(&[change(10..11, 10..11), change(20..21, 20..21)], 40, 40);
        assert_eq!(
            shape(&previous),
            [(1, 1, 6, 0, 0), (14, 14, 3, 0, 0), (24, 24, 17, 0, 0)]
        );
        // 今の世代: 右の 20 行目を元に戻した。変更は 10 行目だけになり、範囲は 14〜40 行目の 1 つ。
        let regions = carried(
            &previous,
            &[change(10..11, 10..11)],
            40,
            (&lines(40, &[10, 20]), &lines(40, &[10])),
        );
        // 前に見えていた 17〜23 行目は見えたままにするので、範囲は 14〜16 行目と 17〜40 行目に分かれる。
        assert_eq!(
            shape(&regions),
            [(1, 1, 6, 0, 0), (14, 14, 3, 0, 0), (17, 17, 24, 7, 0)]
        );
    }

    #[test]
    fn 全部を貼り替えたら前の見え方を引き継がない() {
        let mut previous = unchanged_regions(&[change(15..16, 15..16)], 30, 30);
        previous[0].show_all();
        let original = lines(30, &[]);
        let replaced: String = (1..=30)
            .map(|line| format!("other {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let identity = line_map(&original, &original);
        let modified = line_map(&lines(30, &[15]), &replaced);
        let regions = carry_over(
            &[change(15..16, 15..16)],
            30,
            30,
            Some(FoldHistory {
                regions: &previous,
                original: &identity,
                modified: &modified,
            }),
        );
        assert_eq!(shape(&regions), [(1, 1, 11, 0, 0), (19, 19, 12, 0, 0)]);
    }
}
