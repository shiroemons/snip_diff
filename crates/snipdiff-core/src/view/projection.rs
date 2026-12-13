//! 差分を、表示の形（Side by Side / Unified）と折りたたみに合わせて差分ペインに写す（設計書 4 章）。
//!
//! 差分（入力の版）と射影（表示の版）を分ける。表示の形の切り替えと折りたたみの展開では、差分は
//! 計算し直さず、ここで射影だけをやり直す。
//!
//! どの射影も、まず `project_side_by_side` で左右の全行の表示モデル（行の種類・文字範囲・すき間）を作り、
//! そこから行を選んで並べ直す。行の種類と文字範囲の決め方を 1 か所にまとめ、表示の形で食い違わないようにする。
//! - Side by Side: 左右の全行。折りたたむと、隠した行を抜き、そこに帯を置く。
//! - Unified: Monaco の Inline 表示と同じく、変更ごとに削除側の全行、追加側の全行の順に並べる。
//!   変更のない行は変更後の側から取る。すき間は作らない（左右の行をそろえる相手がない）。
//!
//! 行を抜いたり両側の行を混ぜたりした差分ペインのテキストは、表示行を LF でつないで新しく作る。
//! その場合は、表示行がどちらの側の何行目か（`LineSources`）も返す。ハイライトの色と変更箇所への移動に使う。

use std::ops::Range;
use std::sync::Arc;

use crate::diff::{
    CompactRange, CompactRangeKind, CompactRanges, DetailedLineRangeMapping, LineRange, LinesDiff,
};
use crate::text::{LF, LineIndex, saturating_u32};

use super::fold::UnchangedRegion;
use super::model::{CharRange, CharRangeKind, Fold, LineKind, PaneModel, Side, ViewLine};
use super::navigation::Hunk;
use super::side_by_side::{project_side_by_side, validated_changes};
use super::update::PaneText;

/// 差分ペインの形（設定の `viewMode`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Layout {
    /// 左右に並べる。
    #[default]
    SideBySide,
    /// 1 枚にまとめる（Monaco の Inline 表示）。
    Unified,
}

/// 片側のテキストと、その行頭位置の索引。世代の間と差分ペインの間で共有する。
#[derive(Clone, Debug)]
pub struct SideText {
    /// テキスト（改行は LF）。
    pub text: Arc<[u16]>,
    /// `text` の行頭位置の索引。
    pub index: Arc<LineIndex>,
}

impl SideText {
    /// `text` の索引を作って組にする。
    #[must_use]
    pub fn new(text: Arc<[u16]>) -> Self {
        let index = Arc::new(LineIndex::new(&text));
        Self { text, index }
    }

    /// 行数。
    #[must_use]
    pub fn line_count(&self) -> u32 {
        self.index.line_count()
    }

    /// テキストと索引の組（借用）。
    #[must_use]
    pub fn pane_text(&self) -> PaneText<'_> {
        PaneText::new(&self.text, &self.index)
    }
}

/// 表示行のまとまりが、どちらの側の何行目からか。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceRun {
    /// まとまりの最初の表示行（1 始まり）。
    pub display: u32,
    /// 元にした側。
    pub side: Side,
    /// 元にした側での最初の行（1 始まり）。
    pub line: u32,
    /// 行の数。表示行と元の行は、まとまりの中で 1 行ずつ対応する。
    pub len: u32,
}

/// 差分ペインの表示行と、元にした側のテキストの行の対応（表示行の順）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct LineSources {
    runs: Vec<SourceRun>,
}

impl LineSources {
    /// 次の表示行が `side` の行 `line` から来る。前のまとまりに続くならまとめる。
    pub(crate) fn push(&mut self, side: Side, line: u32) {
        let display = self.runs.last().map_or(1, |run| run.display + run.len);
        if let Some(run) = self.runs.last_mut()
            && run.side == side
            && run.line + run.len == line
        {
            run.len += 1;
            return;
        }
        self.runs.push(SourceRun {
            display,
            side,
            line,
            len: 1,
        });
    }

    /// まとまりの並び（表示行の順）。
    #[must_use]
    pub fn runs(&self) -> &[SourceRun] {
        &self.runs
    }

    /// 表示行 `display` が元にした側と行。範囲外なら `None`。
    #[must_use]
    pub fn source_of(&self, display: u32) -> Option<(Side, u32)> {
        let index = self
            .runs
            .partition_point(|run| run.display + run.len <= display);
        let run = self.runs.get(index)?;
        (run.display <= display).then(|| (run.side, run.line + (display - run.display)))
    }

    /// `side` の行 `line` を表示している表示行。隠れていれば、その後ろで最初に見える `side` の行の
    /// 表示行。後ろに見える行がなければ `None`。
    fn display_at_or_after(&self, side: Side, line: u32) -> Option<u32> {
        // 同じ側のまとまりは、表示行の順でも行の順に並ぶ（Side by Side も Unified も、各側の行を
        // 上から順に並べるため）。
        self.runs
            .iter()
            .filter(|run| run.side == side)
            .find(|run| line < run.line + run.len)
            .map(|run| run.display + line.saturating_sub(run.line))
    }
}

/// 射影した差分ペイン 1 枚。
#[derive(Clone, Debug)]
pub struct ProjectedPane {
    /// 表示モデル。
    pub model: PaneModel,
    /// ペインのテキスト（表示行を LF でつないだもの）。
    pub text: SideText,
    /// 表示行と元の行の対応。`None` なら、表示行はそのペインの側の全行で、テキストはその側の全文と同じ。
    pub sources: Option<Arc<LineSources>>,
}

/// 差分ペインに写した結果。
#[derive(Clone, Debug)]
pub struct Projection {
    /// 表示の形。
    pub layout: Layout,
    /// 左の差分ペイン。Unified では使わないので `None`。
    pub original: Option<ProjectedPane>,
    /// 右の差分ペイン。Unified では、このペイン 1 枚に両側の行を並べる。
    pub modified: ProjectedPane,
    /// 変更箇所の移動に使う、変更のまとまりの並び。
    pub hunks: Vec<Hunk>,
}

impl Projection {
    /// `side` の差分ペイン。Unified の左は `None`。
    #[must_use]
    pub const fn pane(&self, side: Side) -> Option<&ProjectedPane> {
        match side {
            Side::Original => self.original.as_ref(),
            Side::Modified => Some(&self.modified),
        }
    }
}

/// 差分 `diff` を、表示の形 `layout` で差分ペインに写す。`regions` は折りたたむ範囲（空なら折りたたまない）。
/// `compact` があれば、Compact のペインにする（文字範囲を Compact の範囲に差し替える）。
///
/// 前提: `original`・`modified` は差分を計算した左右のテキスト。`compact` はこの差分から求めたもの。
#[must_use]
pub fn project(
    diff: &LinesDiff,
    original: &SideText,
    modified: &SideText,
    layout: Layout,
    regions: &[UnchangedRegion],
    compact: Option<&CompactRanges>,
) -> Projection {
    let full = project_side_by_side(diff, &original.index, &modified.index);
    let (mut left, mut right) = full.into_panes();
    if let Some(compact) = compact {
        left = with_compact_ranges(left, &compact.original);
        right = with_compact_ranges(right, &compact.modified);
    }
    let texts = [original, modified];
    let changes = validated_changes(&diff.changes, original.line_count(), modified.line_count());
    let mut projection = match layout {
        Layout::SideBySide => {
            let left = fold_pane(left, original, &hidden(regions, Side::Original));
            let right = fold_pane(right, modified, &hidden(regions, Side::Modified));
            let hunks = side_by_side_hunks(&diff.changes, &left, &right);
            Projection {
                layout,
                original: Some(left),
                modified: right,
                hunks,
            }
        }
        Layout::Unified => {
            let (pane, starts) = unified(&changes, left, right, texts, regions);
            let hunks = unified_hunks(&changes, &pane, &starts);
            Projection {
                layout,
                original: None,
                modified: pane,
                hunks,
            }
        }
    };
    // 折りたたみと Unified の組み立ては表示モデルを作り直すので、Compact の印は最後に付ける。
    if compact.is_some() {
        for pane in [projection.original.as_mut(), Some(&mut projection.modified)]
            .into_iter()
            .flatten()
        {
            pane.model.set_compact(true);
        }
    }
    projection
}

/// Side by Side の折りたたむ前のペイン（表示行 n がその側の行 n）の文字範囲を、Compact の範囲に差し替える。
///
/// 現行は Compact で Monaco の文字の装飾を透明にし、jsdiff の範囲だけを塗る（DiffEditor.css）。Unified の
/// 削除行は Monaco の文字範囲を Compact の色で塗っていた（view zone の装飾が透明化の対象外だったため）が、
/// 同じ削除を Side by Side と Unified で違う範囲で塗ることになるので、どちらも jsdiff の範囲で塗る。
fn with_compact_ranges(pane: PaneModel, ranges: &[CompactRange]) -> PaneModel {
    let side = pane.side();
    let (mut lines, trailing_gap) = pane.into_lines();
    for line in &mut lines {
        line.char_ranges.clear();
    }
    for range in ranges {
        let Some(line) = (range.line as usize)
            .checked_sub(1)
            .and_then(|index| lines.get_mut(index))
        else {
            continue;
        };
        let kind = match range.kind {
            CompactRangeKind::Delete | CompactRangeKind::Insert => CharRangeKind::Compact,
            CompactRangeKind::EmptyLineDelete | CompactRangeKind::EmptyLineInsert => {
                CharRangeKind::CompactEmptyLine
            }
        };
        line.char_ranges.push(CharRange {
            start: range.start,
            end: range.end,
            kind,
        });
    }
    PaneModel::new(side, lines, trailing_gap)
}

/// `side` の側で隠す行の範囲と、その範囲の添字（隠す行のある範囲だけ、上から順）。
fn hidden(regions: &[UnchangedRegion], side: Side) -> Vec<(u32, Range<u32>)> {
    regions
        .iter()
        .zip(0..)
        .filter(|(region, _)| region.hidden_count() > 0)
        .map(|(region, index)| {
            let lines = match side {
                Side::Original => region.hidden_original(),
                Side::Modified => region.hidden_modified(),
            };
            (index, lines)
        })
        .collect()
}

/// 表示行を並べながら、ペインのテキストと表示モデルを組み立てる。
struct PaneBuilder<'a> {
    side: Side,
    texts: [&'a SideText; 2],
    lines: Vec<ViewLine>,
    text: Vec<u16>,
    sources: LineSources,
    /// 隠した行の分の、まだ置いていない帯と、その位置のすき間の段数（帯の段を除く）。
    pending: Option<(Fold, u32)>,
}

impl<'a> PaneBuilder<'a> {
    fn new(side: Side, texts: [&'a SideText; 2], capacity: usize) -> Self {
        Self {
            side,
            texts,
            lines: Vec::with_capacity(capacity),
            text: Vec::new(),
            sources: LineSources::default(),
            pending: None,
        }
    }

    /// 表示行を 1 行足す。隠した行の後なら、その直前のすき間に帯を置く。
    fn push(&mut self, mut view_line: ViewLine) {
        if let Some((fold, gap)) = self.pending.take() {
            view_line.gap_before = view_line.gap_before.saturating_add(gap).saturating_add(1);
            view_line.fold_before = Some(fold);
        }
        let source = self.texts[slot(view_line.source)];
        if !self.lines.is_empty() {
            self.text.push(LF);
        }
        self.text
            .extend_from_slice(source.index.line_text(&source.text, view_line.line));
        self.sources.push(view_line.source, view_line.line);
        self.lines.push(view_line);
    }

    /// 表示行を隠す。行の直前のすき間は、帯の位置のすき間に足す。
    fn hide(&mut self, view_line: &ViewLine, region: u32, hidden: u32) {
        let gap = self.pending.map_or(0, |(_, gap)| gap);
        self.pending = Some((
            Fold { region, hidden },
            gap.saturating_add(view_line.gap_before),
        ));
    }

    fn build(self, trailing_gap: u32) -> ProjectedPane {
        let (trailing_gap, trailing_fold) = match self.pending {
            Some((fold, gap)) => (
                trailing_gap.saturating_add(gap).saturating_add(1),
                Some(fold),
            ),
            None => (trailing_gap, None),
        };
        let text: Arc<[u16]> = self.text.into();
        ProjectedPane {
            model: PaneModel::new(self.side, self.lines, trailing_gap)
                .with_trailing_fold(trailing_fold),
            text: SideText::new(text),
            sources: Some(Arc::new(self.sources)),
        }
    }
}

const fn slot(side: Side) -> usize {
    match side {
        Side::Original => 0,
        Side::Modified => 1,
    }
}

/// Side by Side の片側のペインから、`hidden` の行を抜いて帯を置く。抜く行がなければ全行のまま。
fn fold_pane(pane: PaneModel, text: &SideText, hidden: &[(u32, Range<u32>)]) -> ProjectedPane {
    let hidden_lines = hidden.iter().fold(0_u32, |sum, (_, lines)| {
        sum.saturating_add(lines.end - lines.start)
    });
    // 全行を隠す範囲は作らない（`unchanged_regions` は前後に行を残す）が、壊れた範囲でも表示行が
    // なくならないように、そのときは折りたたまない。
    if hidden.is_empty() || hidden_lines >= pane.line_count() {
        return ProjectedPane {
            model: pane,
            text: text.clone(),
            sources: None,
        };
    }
    let side = pane.side();
    let (lines, trailing_gap) = pane.into_lines();
    let mut builder = PaneBuilder::new(side, [text, text], lines.len());
    let mut ranges = hidden.iter().peekable();
    for view_line in lines {
        while ranges
            .next_if(|(_, range)| range.end <= view_line.line)
            .is_some()
        {}
        match ranges.peek() {
            Some((region, range)) if range.contains(&view_line.line) => {
                builder.hide(&view_line, *region, range.end - range.start);
            }
            _ => builder.push(view_line),
        }
    }
    builder.build(trailing_gap)
}

/// Unified の 1 枚のペインと、各変更の最初の表示行（`changes` と同じ並び）。
fn unified(
    changes: &[(&DetailedLineRangeMapping, (LineRange, LineRange))],
    left: PaneModel,
    right: PaneModel,
    texts: [&SideText; 2],
    regions: &[UnchangedRegion],
) -> (ProjectedPane, Vec<u32>) {
    let (left, _) = left.into_lines();
    let (right, _) = right.into_lines();
    let hidden = hidden(regions, Side::Modified);
    let mut builder = PaneBuilder::new(Side::Modified, texts, left.len().max(right.len()));
    let mut unchanged = Unchanged {
        left: &left,
        right: &right,
        hidden: &hidden,
        next_hidden: 0,
    };
    let mut starts = Vec::with_capacity(changes.len());
    let (mut original_line, mut modified_line) = (1, 1);
    for &(_, (original, modified)) in changes {
        unchanged.emit(
            original_line..original.start,
            modified_line..modified.start,
            &mut builder,
        );
        starts.push(saturating_u32(builder.lines.len()) + 1);
        for line in original.start..original.end_exclusive {
            builder.push(as_unified(&left, line));
        }
        for line in modified.start..modified.end_exclusive {
            builder.push(as_unified(&right, line));
        }
        (original_line, modified_line) = (original.end_exclusive, modified.end_exclusive);
    }
    unchanged.emit(
        original_line..texts[0].line_count() + 1,
        modified_line..texts[1].line_count() + 1,
        &mut builder,
    );
    // 両側とも空のテキストでも、空の行を 1 行置く（テキストは少なくとも 1 行ある）。
    if builder.lines.is_empty() {
        builder.push(ViewLine::unchanged(Side::Modified, 1));
    }
    (builder.build(0), starts)
}

/// Side by Side の表示行を、Unified の行にする（すき間は持たない）。
fn as_unified(lines: &[ViewLine], line: u32) -> ViewLine {
    let mut view_line = lines
        .get(line as usize - 1)
        .cloned()
        .unwrap_or_else(|| ViewLine::unchanged(Side::Modified, line));
    view_line.gap_before = 0;
    view_line
}

/// Unified の変更のない行を並べる。
struct Unchanged<'a> {
    left: &'a [ViewLine],
    right: &'a [ViewLine],
    hidden: &'a [(u32, Range<u32>)],
    next_hidden: usize,
}

impl Unchanged<'_> {
    /// 左の `original` と右の `modified` の変更のない行を、右の行として並べる（左の行番号も持たせる）。
    /// 正しい差分なら 2 つの範囲の長さは同じ。壊れた差分で左が長ければ、余った左の行も並べる。
    fn emit(&mut self, original: Range<u32>, modified: Range<u32>, builder: &mut PaneBuilder<'_>) {
        let original_len = original.end - original.start;
        let modified_len = modified.end - modified.start;
        for offset in 0..modified_len {
            let line = modified.start + offset;
            let mut view_line = as_unified(self.right, line);
            view_line.counterpart = (offset < original_len).then_some(original.start + offset);
            while self
                .hidden
                .get(self.next_hidden)
                .is_some_and(|(_, range)| range.end <= line)
            {
                self.next_hidden += 1;
            }
            match self.hidden.get(self.next_hidden) {
                Some((region, range)) if range.contains(&line) => {
                    builder.hide(&view_line, *region, range.end - range.start);
                }
                _ => builder.push(view_line),
            }
        }
        for offset in modified_len..original_len {
            builder.push(as_unified(self.left, original.start + offset));
        }
    }
}

/// Side by Side の変更のまとまり。行のある側の先頭の段で並べる。
fn side_by_side_hunks(
    changes: &[DetailedLineRangeMapping],
    left: &ProjectedPane,
    right: &ProjectedPane,
) -> Vec<Hunk> {
    changes
        .iter()
        .map(|change| {
            let original = change.original.start..change.original.end_exclusive;
            let modified = change.modified.start..change.modified.end_exclusive;
            let starts = [
                display_line(left, Side::Original, original.start),
                display_line(right, Side::Modified, modified.start),
            ];
            // 行のない側のすき間は、前の変更のすき間と続いていることがあり、その先頭はこのまとまりの
            // 先頭とは限らないので、行のある側で決める。
            let top_row = [(left, &original, starts[0]), (right, &modified, starts[1])]
                .into_iter()
                .filter(|(_, lines, _)| !lines.is_empty())
                .map(|(pane, _, start)| pane.model.row_of_line(start))
                .min()
                .unwrap_or_else(|| left.model.gap_start_row(starts[0]));
            Hunk {
                original,
                modified,
                starts,
                top_row,
            }
        })
        .collect()
}

/// `side` の行 `line` を表示している表示行（隠れていれば後ろの最初の見える行、末尾の後ろは
/// `line_count() + 1`）。
fn display_line(pane: &ProjectedPane, side: Side, line: u32) -> u32 {
    let after_last = pane.model.line_count() + 1;
    match &pane.sources {
        None => line.min(after_last),
        Some(sources) => sources
            .display_at_or_after(side, line)
            .unwrap_or(after_last),
    }
}

/// Unified の変更のまとまり。`starts` は `unified` が返した各変更の最初の表示行。
fn unified_hunks(
    changes: &[(&DetailedLineRangeMapping, (LineRange, LineRange))],
    pane: &ProjectedPane,
    starts: &[u32],
) -> Vec<Hunk> {
    changes
        .iter()
        .zip(starts)
        .map(|(&(change, _), &start)| {
            let start = start.min(pane.model.line_count());
            Hunk {
                original: change.original.start..change.original.end_exclusive,
                modified: change.modified.start..change.modified.end_exclusive,
                starts: [start, start],
                top_row: pane.model.row_of_line(start),
            }
        })
        .collect()
}

/// 表示行 `line` の行番号の組（元の側, 変更後の側）。Unified のガターの 2 列に出す。
#[must_use]
pub const fn line_numbers(view_line: &ViewLine) -> (Option<u32>, Option<u32>) {
    match view_line.source {
        Side::Original => (Some(view_line.line), None),
        Side::Modified => match view_line.kind {
            LineKind::Unchanged => (view_line.counterpart, Some(view_line.line)),
            LineKind::Deleted | LineKind::Inserted | LineKind::Modified => {
                (None, Some(view_line.line))
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{Position, Range as TextRange, RangeMapping};
    use crate::view::{
        BackgroundCommand, ColorRole, DrawOptions, RenderWhitespace, diff_gutter, draw_pane,
    };

    fn text(text: &str) -> SideText {
        SideText::new(text.encode_utf16().collect())
    }

    fn change(original: Range<u32>, modified: Range<u32>) -> DetailedLineRangeMapping {
        DetailedLineRangeMapping {
            original: LineRange::new(original.start, original.end),
            modified: LineRange::new(modified.start, modified.end),
            inner_changes: None,
        }
    }

    fn diff(changes: Vec<DetailedLineRangeMapping>) -> LinesDiff {
        LinesDiff {
            changes,
            hit_timeout: false,
        }
    }

    /// 表示行ごとに「種類 元の側の番号 変更後の側の番号 中身」。帯は「⋯ N」。
    fn rows(pane: &ProjectedPane) -> Vec<String> {
        let model = &pane.model;
        let mut rows = Vec::new();
        for line in 1..=model.line_count() + 1 {
            if let Some(fold) = model.fold_before(line) {
                rows.push(format!("⋯ {}", fold.hidden));
            }
            let Some(view_line) = model.line(line) else {
                continue;
            };
            let content =
                String::from_utf16_lossy(pane.text.index.line_text(&pane.text.text, line));
            let (original, modified) = line_numbers(view_line);
            let number = |n: Option<u32>| n.map_or_else(|| "-".to_owned(), |n| n.to_string());
            rows.push(format!(
                "{:?} {} {} {content}",
                view_line.kind,
                number(original),
                number(modified)
            ));
        }
        rows
    }

    #[test]
    fn unifiedは変更ごとに削除側_追加側の順に並べる() {
        // 左 a b c d e / 右 a B c e x: 2 行目の書き換え、4 行目の削除、末尾の追加。
        let projection = project(
            &diff(vec![
                change(2..3, 2..3),
                change(4..5, 4..4),
                change(6..6, 5..6),
            ]),
            &text("a\nb\nc\nd\ne"),
            &text("a\nB\nc\ne\nx"),
            Layout::Unified,
            &[],
            None,
        );
        assert!(projection.original.is_none());
        assert_eq!(
            rows(&projection.modified),
            [
                "Unchanged 1 1 a",
                "Modified 2 - b",
                "Modified - 2 B",
                "Unchanged 3 3 c",
                "Deleted 4 - d",
                "Unchanged 5 4 e",
                "Inserted - 5 x",
            ]
        );
        // すき間は作らない。
        assert_eq!(projection.modified.model.total_rows(), 7);
        // 表示行の元: 2 行目は左の 2 行目、3 行目は右の 2 行目。
        let sources = projection
            .modified
            .sources
            .as_ref()
            .expect("Unified は元の行の対応を持つ");
        assert_eq!(sources.source_of(2), Some((Side::Original, 2)));
        assert_eq!(sources.source_of(3), Some((Side::Modified, 2)));
        assert_eq!(sources.source_of(8), None);
    }

    #[test]
    fn unifiedの文字範囲は元の側の行から取る() {
        // 2 行目の "b" → "B"（1 文字目の書き換え）。
        let mut rewrite = change(2..3, 2..3);
        rewrite.inner_changes = Some(vec![RangeMapping {
            original: TextRange {
                start: Position { line: 2, column: 1 },
                end: Position { line: 2, column: 2 },
            },
            modified: TextRange {
                start: Position { line: 2, column: 1 },
                end: Position { line: 2, column: 2 },
            },
        }]);
        let projection = project(
            &diff(vec![rewrite]),
            &text("a\nb\nc"),
            &text("a\nB\nc"),
            Layout::Unified,
            &[],
            None,
        );
        let model = &projection.modified.model;
        let removed = model.line(2).expect("削除側の行がない");
        let inserted = model.line(3).expect("追加側の行がない");
        assert_eq!(
            (removed.source, removed.char_ranges.len()),
            (Side::Original, 1)
        );
        assert_eq!(
            (inserted.source, inserted.char_ranges.len()),
            (Side::Modified, 1)
        );
        // 色の役割も行の元の側で決める（削除側は削除の色）。
        let list = draw_pane(
            model,
            projection.modified.text.pane_text(),
            1..4,
            &[],
            DrawOptions {
                render_whitespace: RenderWhitespace::None,
                tab_size: 4,
            },
        );
        let roles: Vec<_> = list
            .backgrounds
            .iter()
            .filter_map(|command| match command {
                BackgroundCommand::LineBackground { line, role, .. } => Some((*line, *role)),
                _ => None,
            })
            .collect();
        assert_eq!(
            roles,
            [
                (2, ColorRole::RemovedLineBackground),
                (3, ColorRole::InsertedLineBackground),
            ]
        );
    }

    fn numbered(count: u32, changed: &[u32]) -> String {
        (1..=count)
            .map(|line| {
                if changed.contains(&line) {
                    format!("L{line}!")
                } else {
                    format!("L{line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn side_by_sideの折りたたみは左右で同じ段に帯を置く() {
        // 20 行の 10 行目を書き換え、11 行目の後ろに右だけ 1 行足した。
        let original = text(&numbered(20, &[10]));
        let modified_lines: Vec<String> = (1..=20)
            .flat_map(|line| match line {
                10 => vec!["L10?".to_owned()],
                11 => vec!["L11".to_owned(), "new".to_owned()],
                _ => vec![format!("L{line}")],
            })
            .collect();
        let modified = text(&modified_lines.join("\n"));
        let changes = vec![change(10..11, 10..11), change(12..12, 12..13)];
        let regions = crate::view::unchanged_regions(&changes, 20, 21);
        let projection = project(
            &diff(changes),
            &original,
            &modified,
            Layout::SideBySide,
            &regions,
            None,
        );
        let left = projection
            .original
            .as_ref()
            .expect("Side by Side の左がない");
        let right = &projection.modified;
        assert_eq!(
            rows(left),
            [
                "⋯ 6",
                "Unchanged 7 - L7",
                "Unchanged 8 - L8",
                "Unchanged 9 - L9",
                "Modified 10 - L10!",
                "Unchanged 11 - L11",
                "Unchanged 12 - L12",
                "Unchanged 13 - L13",
                "Unchanged 14 - L14",
                "⋯ 6",
            ]
        );
        assert_eq!(rows(right)[0], "⋯ 6");
        assert_eq!(rows(right).len(), 11);
        // 左は右の追加の分のすき間（1 段）があり、左右の段数はそろう。
        assert_eq!(left.model.total_rows(), right.model.total_rows());
        assert_eq!(left.model.gap_before(6), 1);
        // 帯は段の最後の 1 段にあり、帯の段から表示行と隠した範囲が引ける。
        assert_eq!(
            left.model.fold_at_row(0),
            Some((
                1,
                Fold {
                    region: 0,
                    hidden: 6
                }
            ))
        );
        let last = left.model.total_rows() - 1;
        assert_eq!(
            left.model.fold_at_row(last),
            Some((
                left.model.line_count() + 1,
                Fold {
                    region: 1,
                    hidden: 6
                }
            ))
        );
        // 移動の先は、隠していない表示行で数える。
        assert_eq!(projection.hunks[0].starts, [4, 4]);
        assert_eq!(projection.hunks[1].start(Side::Modified), 6);
        // ガターには元の行番号を出す。
        let gutter = diff_gutter(&left.model, 1..3);
        assert_eq!(gutter[0].number, 7);
    }

    #[test]
    fn 帯は斜線と別の命令にする() {
        let original = text(&numbered(20, &[10]));
        let modified = text(&numbered(20, &[10]).replace("L10!", "L10?"));
        let changes = vec![change(10..11, 10..11)];
        let regions = crate::view::unchanged_regions(&changes, 20, 20);
        let projection = project(
            &diff(changes),
            &original,
            &modified,
            Layout::SideBySide,
            &regions,
            None,
        );
        let pane = &projection.modified;
        let list = draw_pane(
            &pane.model,
            pane.text.pane_text(),
            1..pane.model.line_count() + 2,
            &[],
            DrawOptions {
                render_whitespace: RenderWhitespace::None,
                tab_size: 4,
            },
        );
        let bands: Vec<_> = list
            .backgrounds
            .iter()
            .filter_map(|command| match command {
                BackgroundCommand::FoldBand { row, fold, .. } => Some((*row, fold.hidden)),
                BackgroundCommand::GapFill { .. } => panic!("帯だけのすき間を斜線で塗った"),
                _ => None,
            })
            .collect();
        assert_eq!(bands, [(0, 6), (8, 7)]);
    }

    #[test]
    fn unifiedの折りたたみは変更後の側の行で隠す() {
        let original = text(&numbered(20, &[10]));
        let modified = text(&numbered(20, &[10]).replace("L10!", "L10?"));
        let changes = vec![change(10..11, 10..11)];
        let regions = crate::view::unchanged_regions(&changes, 20, 20);
        let projection = project(
            &diff(changes),
            &original,
            &modified,
            Layout::Unified,
            &regions,
            None,
        );
        let rows = rows(&projection.modified);
        assert_eq!(rows.first().map(String::as_str), Some("⋯ 6"));
        assert_eq!(rows.last().map(String::as_str), Some("⋯ 7"));
        assert!(rows.contains(&"Modified 10 - L10!".to_owned()));
        assert!(rows.contains(&"Modified - 10 L10?".to_owned()));
        assert_eq!(projection.hunks[0].starts, [4, 4]);
    }

    #[test]
    fn 両側とも空でも1行置く() {
        let projection = project(
            &diff(Vec::new()),
            &text(""),
            &text(""),
            Layout::Unified,
            &[],
            None,
        );
        assert_eq!(projection.modified.model.line_count(), 1);
        assert_eq!(projection.modified.text.line_count(), 1);
    }

    fn compact_range(line: u32, start: u32, end: u32, kind: CompactRangeKind) -> CompactRange {
        CompactRange {
            line,
            start,
            end,
            kind,
        }
    }

    /// 左 a b c / 右 a bX (空行) c: 2 行目に X を足し、2 行目の後に空行を足した。Compact の範囲は
    /// 2 行目の X と、右の 3 行目の空行。
    fn compact_sample() -> (SideText, SideText, LinesDiff, CompactRanges) {
        let original = text("a\nb\nc");
        let modified = text("a\nbX\n\nc");
        let diff = diff(vec![change(2..3, 2..4)]);
        let compact = CompactRanges {
            original: vec![],
            modified: vec![
                compact_range(2, 1, 2, CompactRangeKind::Insert),
                compact_range(3, 0, 0, CompactRangeKind::EmptyLineInsert),
            ],
            ..CompactRanges::default()
        };
        (original, modified, diff, compact)
    }

    #[test]
    fn compactは文字範囲を差し替え_行の背景とすき間と印を描かない() {
        let (original, modified, diff, compact) = compact_sample();
        let projection = project(
            &diff,
            &original,
            &modified,
            Layout::SideBySide,
            &[],
            Some(&compact),
        );
        let left = projection
            .original
            .as_ref()
            .expect("Side by Side の左がない");
        let right = &projection.modified;
        assert!(left.model.compact() && right.model.compact());
        // Monaco の文字範囲は捨て、Compact の範囲だけを持つ。左には範囲がない。
        let ranges = |pane: &ProjectedPane| -> Vec<(u32, Vec<CharRange>)> {
            pane.model
                .lines()
                .iter()
                .filter(|line| !line.char_ranges.is_empty())
                .map(|line| (line.line, line.char_ranges.clone()))
                .collect()
        };
        assert_eq!(ranges(left), []);
        assert_eq!(
            ranges(right),
            [
                (
                    2,
                    vec![CharRange {
                        start: 1,
                        end: 2,
                        kind: CharRangeKind::Compact
                    }]
                ),
                (
                    3,
                    vec![CharRange {
                        start: 0,
                        end: 0,
                        kind: CharRangeKind::CompactEmptyLine
                    }]
                ),
            ]
        );
        let options = DrawOptions {
            render_whitespace: RenderWhitespace::None,
            tab_size: 4,
        };
        let left_draw = draw_pane(&left.model, left.text.pane_text(), 1..5, &[], options);
        let right_draw = draw_pane(&right.model, right.text.pane_text(), 1..5, &[], options);
        // 左の 2 行目の下のすき間（右の空行の段）も、斜線で埋めない。範囲は文書の先頭からのオフセット。
        assert_eq!(left_draw.backgrounds, []);
        assert_eq!(
            right_draw.backgrounds,
            [
                BackgroundCommand::CompactBackground {
                    line: 2,
                    row: 1,
                    range: 3..4,
                    whole_line: false,
                    role: ColorRole::CompactInsertedText,
                },
                BackgroundCommand::CompactBackground {
                    line: 3,
                    row: 2,
                    range: 5..5,
                    whole_line: true,
                    role: ColorRole::CompactInsertedEmptyLine,
                },
            ]
        );
        // Compact のガターは +/- の印を出さない（現行の renderIndicators: !compactMode）。
        assert!(
            diff_gutter(&right.model, 1..5)
                .iter()
                .all(|line| line.sign.is_none())
        );
    }

    #[test]
    fn compactでないペインは今までどおり行の背景と印を描く() {
        let (original, modified, diff, _) = compact_sample();
        let projection = project(&diff, &original, &modified, Layout::SideBySide, &[], None);
        let right = &projection.modified;
        assert!(!right.model.compact());
        assert!(
            diff_gutter(&right.model, 1..5)
                .iter()
                .any(|line| line.sign.is_some())
        );
    }

    #[test]
    fn unifiedのcompactは削除の行に元の側の範囲を_追加の行に変更後の側の範囲を付ける() {
        let original = text("a\nbY\nc");
        let modified = text("a\nbX\nc");
        let compact = CompactRanges {
            original: vec![compact_range(2, 1, 2, CompactRangeKind::Delete)],
            modified: vec![compact_range(2, 1, 2, CompactRangeKind::Insert)],
            ..CompactRanges::default()
        };
        let projection = project(
            &diff(vec![change(2..3, 2..3)]),
            &original,
            &modified,
            Layout::Unified,
            &[],
            Some(&compact),
        );
        let pane = &projection.modified;
        assert!(pane.model.compact());
        let removed = pane.model.line(2).expect("削除の行がない");
        let inserted = pane.model.line(3).expect("追加の行がない");
        assert_eq!(removed.source, Side::Original);
        assert_eq!(inserted.source, Side::Modified);
        let draw = draw_pane(
            &pane.model,
            pane.text.pane_text(),
            1..5,
            &[],
            DrawOptions {
                render_whitespace: RenderWhitespace::None,
                tab_size: 4,
            },
        );
        let roles: Vec<_> = draw
            .backgrounds
            .iter()
            .map(|command| match command {
                BackgroundCommand::CompactBackground { line, role, .. } => Some((*line, *role)),
                _ => None,
            })
            .collect();
        assert_eq!(
            roles,
            [
                Some((2, ColorRole::CompactRemovedText)),
                Some((3, ColorRole::CompactInsertedText)),
            ]
        );
    }
}
