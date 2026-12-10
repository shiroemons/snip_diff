//! Compact モードの文字範囲（設計書 3 章・5 章）。
//!
//! 現行の Compact（useCompactMode.ts の `updateCompactDecorations`）と同じ手順で、左右のテキストに塗る範囲を求める。
//!
//! 1. 差分エディタが表示の前に結果を整える（diffEditorViewModel.ts の `normalizeDocumentDiff`）。行全体どうしの
//!    文字の変更は、次の行の 1 列目まで広げる。
//! 2. 差分エディタの `getLineChanges` の形にする（diffEditorWidget.ts の `toLineChanges`）。片側の行の範囲が空の
//!    変更は、文字の変更（charChanges）を持たない。
//! 3. 文字の変更ごとに、左右の文字列を jsdiff の `diffChars` で比べ直し、削除と追加の部品を、文字の変更の開始位置
//!    からのオフセットで範囲にして、行ごとに分ける（diffUtils.ts の `splitRangeToSingleLine`）。文字の変更がない
//!    変更は、行全体を塗る（空行は行全体を薄く塗る印にする）。
//!
//! Monaco のモデルの癖も同じにする。比べる文字列は、範囲の端がサロゲートペアの上位の後ろにあると 1 単位広げて
//! 取り出す（`TextModel.validateRange`）。一方で、塗る位置の起点は広げない位置から数える（`getOffsetAt`）。
//! そのため、絵文字の途中から始まる文字の変更では、塗る範囲が 1 単位後ろへずれる（現行の見た目のまま）。
//!
//! 現行の `diffChars` には上限がなく、全面置換の後では固まる。移植では上限（1 回の編集距離、再計算全体の
//! 作業量、保険の壁時計）を付け、超えた文字の変更は Monaco の文字範囲をそのまま塗る（設計書 3 章）。

use super::jsdiff::{self, Outcome, Part, PartKind};
use super::timeout::{Clock, Deadline, SystemClock};
use super::types::{
    DetailedLineRangeMapping, InfiniteTimeout, LineRange, LinesDiff, Position, Range, RangeMapping,
    Timeout,
};
use crate::text::LineIndex;

/// Compact で塗る範囲の種類。現行の装飾のクラス名に当たる。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompactRangeKind {
    /// 削除した文字（`compact-diff-delete`）。元の側にだけ出る。
    Delete,
    /// 追加した文字（`compact-diff-insert`）。変更後の側にだけ出る。
    Insert,
    /// 削除した空行（`compact-diff-empty-line-delete`）。元の側にだけ出る。文字がないので、行全体を薄く塗る
    /// （`start == end == 0`）。
    EmptyLineDelete,
    /// 追加した空行（`compact-diff-empty-line-insert`）。変更後の側にだけ出る。描き方は `EmptyLineDelete` と同じ。
    EmptyLineInsert,
}

/// Compact で塗る 1 行の中の範囲。
///
/// 位置は表示モデルの `CharRange`（`view::CharRange`）と同じく、行頭からの UTF-16 のオフセット（0 始まり、
/// `end` は含まない）で、行の長さ（LF を含まない）の内側にある。`Delete`・`Insert` は `start < end`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CompactRange {
    /// 行番号（1 始まり）。
    pub line: u32,
    /// 始まり（行頭からの UTF-16 のオフセット）。
    pub start: u32,
    /// 終わり（含まない）。
    pub end: u32,
    /// 種類。
    pub kind: CompactRangeKind,
}

/// Compact で塗る範囲の全体。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactRanges {
    /// 元の側（左）の範囲。現行が装飾を付ける順（変更の順）で、行番号は減らない。同じ行の範囲が重なることがある
    /// （サロゲートペアの扱いで塗る範囲がずれるとき）。
    pub original: Vec<CompactRange>,
    /// 変更後の側（右）の範囲。並びは `original` と同じ。
    pub modified: Vec<CompactRange>,
    /// 上限（編集距離・作業量・壁時計）に当たり、Monaco の文字範囲をそのまま塗った文字の変更の数。
    /// 0 なら、すべて現行と同じに計算できた。ベンチとステータスバーの表示に使う。
    pub coarse_char_changes: usize,
    /// 保険の壁時計の期限が効いたか（作業量の上限より先に時間が尽きた）。遅い機械か、ほかの重い処理と重なった印。
    pub hit_deadline: bool,
    /// 使った作業量（[`CompactLimits::max_work`] と同じ数え方）。ベンチで上限を決めるのに使う。
    pub work: u64,
}

/// Compact の計算の上限（設計書 3 章）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactLimits {
    /// 1 回の `diffChars` の編集距離の上限（jsdiff の `maxEditLength`）。
    pub max_edit_length: usize,
    /// 再計算全体の作業量の上限。jsdiff の編集距離の探索で見た対角線の数と、一致を伸ばした文字の数の合計で数え、
    /// すべての文字の変更で共有する。実行時間に左右されないので、同じ入力なら機械によらず同じ範囲が粗くなる。
    pub max_work: u64,
    /// 保険の壁時計の期限（ミリ秒、再計算全体で 1 つ）。0 は期限なし。
    pub max_computation_time_ms: u64,
}

impl CompactLimits {
    /// 製品の上限。
    ///
    /// `max_work` は、2 万行の全面置換の後に Compact をオンにしたとき、arm64 の Mac で 50ms（16 章の 150ms の
    /// 3 分の 1）に余裕をもって収まる値を、`examples/diff_bench.rs` の計測で決めた。作業量 1 あたり約 13ns で、
    /// 実際の JS どうしの全面置換では、250 万で中央値 34ms（300 万で 41ms、400 万で 56ms）。2 万行の 1% の変更
    /// （200 個の文字の変更）は 1.2 万しか使わない。
    pub const DEFAULT: Self = Self {
        max_edit_length: 4096,
        max_work: 2_500_000,
        max_computation_time_ms: 500,
    };
}

impl Default for CompactLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Compact の計算に渡す片側のテキスト。
#[derive(Clone, Copy, Debug)]
pub struct CompactText<'a> {
    /// LF に正規化した全文（UTF-16）。差分を計算した行を LF でつないだもの。
    pub text: &'a [u16],
    /// `text` の行頭位置の索引。
    pub lines: &'a LineIndex,
}

/// 差分の結果から、Compact で塗る範囲を求める。上限は [`CompactLimits::DEFAULT`]。
///
/// `diff` は `original`・`modified` の行から計算した差分（`compute_lines_diff` の結果）。テキストと食い違う
/// 行番号・列は、Monaco のモデルと同じくテキストの中に丸め、範囲の外の行は塗らない（panic しない）。
///
/// `cancel.is_valid()` が `false` になったら（新しい世代が来たら）計算を止め、結果を捨てる前提で `None` を返す。
#[must_use]
pub fn compute_compact_ranges(
    diff: &LinesDiff,
    original: CompactText<'_>,
    modified: CompactText<'_>,
    cancel: &dyn Timeout,
) -> Option<CompactRanges> {
    compute_compact_ranges_with(
        diff,
        original,
        modified,
        &CompactLimits::DEFAULT,
        cancel,
        &SystemClock::new(),
    )
}

/// [`compute_compact_ranges`] の上限と時計を差し替えられる版。ベンチと、上限の経路のテストに使う。
#[must_use]
pub fn compute_compact_ranges_with(
    diff: &LinesDiff,
    original: CompactText<'_>,
    modified: CompactText<'_>,
    limits: &CompactLimits,
    cancel: &dyn Timeout,
    clock: &dyn Clock,
) -> Option<CompactRanges> {
    debug_assert_eq!(
        original.text.len(),
        original.lines.text_len(),
        "元の側の索引とテキストの長さが違う"
    );
    debug_assert_eq!(
        modified.text.len(),
        modified.lines.text_len(),
        "変更後の側の索引とテキストの長さが違う"
    );
    let mut painter = Painter {
        original: Side(original),
        modified: Side(modified),
        max_edit_length: limits.max_edit_length,
        budget: Budget::new(
            limits.max_work,
            limits.max_computation_time_ms,
            cancel,
            clock,
        ),
        ranges: CompactRanges::default(),
    };
    for change in &diff.changes {
        painter.paint_change(change)?;
    }
    painter.ranges.hit_deadline = painter.budget.hit_deadline();
    painter.ranges.work = painter.budget.work();
    Some(painter.ranges)
}

/// 再計算全体で共有する打ち切りの判定。
///
/// 見る順は、取り消し → 作業量 → 壁時計。取り消しは、作業量や時間が尽きた後も見る（残りの文字の変更を粗く
/// 塗る間にも、新しい世代が来たら早く止めるため）。作業量と壁時計は、一度尽きたら戻らない（Monaco の
/// `DateTimeout` と同じ）。作業量が先に尽きたときは時計を見ないので、`hit_deadline` は時計が計算を止めたときだけ
/// 立つ。
pub(super) struct Budget<'a> {
    cancel: &'a dyn Timeout,
    /// 壁時計だけを見る期限。取り消しは `cancel` で別に見る（どちらで止まったかを分けるため）。
    deadline: Deadline<'a>,
    max_work: u64,
    work: u64,
    stop: Option<Stop>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Cancelled,
    WorkExhausted,
    Deadline,
}

impl<'a> Budget<'a> {
    pub(super) fn new(
        max_work: u64,
        max_computation_time_ms: u64,
        cancel: &'a dyn Timeout,
        clock: &'a dyn Clock,
    ) -> Self {
        Self {
            cancel,
            deadline: Deadline::new(max_computation_time_ms, &InfiniteTimeout, clock),
            max_work,
            work: 0,
            stop: None,
        }
    }

    /// 作業量を足す。
    pub(super) const fn spend(&mut self, steps: u64) {
        self.work = self.work.saturating_add(steps);
    }

    /// これまでに使った作業量。
    pub(super) const fn work(&self) -> u64 {
        self.work
    }

    /// 計算を続けてよいか。
    pub(super) fn is_valid(&mut self) -> bool {
        if self.stop == Some(Stop::Cancelled) {
            return false;
        }
        if !self.cancel.is_valid() {
            self.stop = Some(Stop::Cancelled);
            return false;
        }
        if self.stop.is_some() {
            return false;
        }
        if self.work >= self.max_work {
            self.stop = Some(Stop::WorkExhausted);
            return false;
        }
        if !self.deadline.is_valid() {
            self.stop = Some(Stop::Deadline);
            return false;
        }
        true
    }

    fn was_cancelled(&self) -> bool {
        self.stop == Some(Stop::Cancelled)
    }

    fn hit_deadline(&self) -> bool {
        self.stop == Some(Stop::Deadline)
    }
}

/// 片側のテキストに、Monaco のモデル（`TextModel`）の位置の扱いを足したもの。
#[derive(Clone, Copy)]
struct Side<'a>(CompactText<'a>);

impl<'a> Side<'a> {
    fn line_count(self) -> u32 {
        self.0.lines.line_count()
    }

    /// `getLineMaxColumn`。範囲の外の行は `None`（Monaco は例外を投げる）。
    fn max_column(self, line: u32) -> Option<u32> {
        (1..=self.line_count())
            .contains(&line)
            .then(|| self.0.lines.line_len(line) + 1)
    }

    /// `getOffsetAt`。位置はテキストの中に丸める（`_validatePosition` の Relaxed）。
    fn offset_at(self, position: Position) -> usize {
        self.0.lines.offset_of_position(position)
    }

    /// `getPositionAt`。オフセットはテキストの長さに丸める。
    fn position_at(self, offset: usize) -> Position {
        self.0.lines.position_of_offset(offset)
    }

    /// `_validatePosition` の Relaxed。行と列をテキストの中に丸めるだけで、サロゲートペアは見ない。
    fn validate_position(self, position: Position) -> Position {
        self.position_at(self.offset_at(position))
    }

    /// 範囲をテキストの中に丸める（装飾を付けるときの `_validateRangeRelaxedNoAllocations`）。
    fn validate_range(self, range: Range) -> Range {
        let (start, end) = (
            self.validate_position(range.start),
            self.validate_position(range.end),
        );
        if start <= end {
            Range { start, end }
        } else {
            Range {
                start: end,
                end: start,
            }
        }
    }

    /// 位置の直前の単位がサロゲートペアの上位か（`getLineCharCode(line, column - 2)` を
    /// `strings.isHighSurrogate` で見る）。下位が続くかは見ない（孤立した上位の後ろも「ペアの間」とみなす）。
    fn after_high_surrogate(self, position: Position) -> bool {
        self.offset_at(position)
            .checked_sub(1)
            .and_then(|i| self.0.text.get(i))
            .is_some_and(|&unit| (0xD800..=0xDBFF).contains(&unit))
    }

    /// 範囲の文字列。現行の `getTextFromModel` から呼ぶ `getValueInRange` で、範囲は `validateRange` で直す:
    /// 行と列をテキストの中に丸め、端がサロゲートペアの間にあれば外側へ 1 単位広げる。
    fn value_in_range(self, range: Range) -> &'a [u16] {
        let Range { start, end } = range;
        // getTextFromModel は 0 以下の行・列を空の文字列にする。
        if [start.line, start.column, end.line, end.column].contains(&0) {
            return &[];
        }
        // Range のコンストラクタは始まりと終わりを並べ替える。
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let start = self.validate_position(start);
        let end = self.validate_position(end);
        let start_inside = start.column > 1 && self.after_high_surrogate(start);
        // 終わりは行末（最後の単位の後ろ）なら見ない。
        let end_inside = end.column > 1
            && end.column <= self.0.lines.line_len(end.line)
            && self.after_high_surrogate(end);
        let shift = |position: Position, delta: i8| Position {
            line: position.line,
            column: position.column.saturating_add_signed(delta.into()),
        };
        let (start, end) = match (start_inside, end_inside) {
            (false, false) => (start, end),
            // 空の範囲は広げず、前へ動かす。
            _ if start == end => (shift(start, -1), shift(end, -1)),
            (true, true) => (shift(start, -1), shift(end, 1)),
            (true, false) => (shift(start, -1), end),
            (false, true) => (start, shift(end, 1)),
        };
        let (start, end) = (self.offset_at(start), self.offset_at(end));
        self.0.text.get(start..end).unwrap_or_default()
    }

    /// 範囲を行ごとに分けて `out` に足す。
    fn push_range(self, range: Range, kind: CompactRangeKind, out: &mut Vec<CompactRange>) {
        out.extend(
            split_range_to_single_line(self.0.lines, range).map(|(line, start, end)| {
                CompactRange {
                    line,
                    start: start - 1,
                    end: end - 1,
                    kind,
                }
            }),
        );
    }

    /// オフセットの範囲 `start..end` を、位置にして行ごとに分けて `out` に足す。
    fn push_offsets(
        self,
        start: usize,
        end: usize,
        kind: CompactRangeKind,
        out: &mut Vec<CompactRange>,
    ) {
        let range = Range {
            start: self.position_at(start),
            end: self.position_at(end),
        };
        self.push_range(range, kind, out);
    }

    /// 行の範囲の行全体を塗る。文字のない行は、行全体を薄く塗る印にする。
    fn push_whole_lines(
        self,
        lines: LineRange,
        kind: CompactRangeKind,
        empty_kind: CompactRangeKind,
        out: &mut Vec<CompactRange>,
    ) {
        for line in lines.start..lines.end_exclusive {
            // 現行は 0 以下の行を飛ばす。テキストより後ろの行も、Monaco なら例外になるので塗らない。
            let Some(max_column) = self.max_column(line) else {
                continue;
            };
            out.push(if max_column > 1 {
                CompactRange {
                    line,
                    start: 0,
                    end: max_column - 1,
                    kind,
                }
            } else {
                CompactRange {
                    line,
                    start: 0,
                    end: 0,
                    kind: empty_kind,
                }
            });
        }
    }
}

/// 複数行の範囲を、行ごとの範囲 `(行, 開始列, 終了列)` に分ける。現行の `splitRangeToSingleLine`（diffUtils.ts）。
/// 列は Monaco の 1 始まりの列。最後の行より前の行は行末（`getLineMaxColumn`）までにし、2 行目からは行頭から
/// にする。空になった範囲は捨てる。
///
/// 前提: `range` の位置はテキストの中にある。
pub(super) fn split_range_to_single_line(
    lines: &LineIndex,
    range: Range,
) -> impl Iterator<Item = (u32, u32, u32)> + '_ {
    let Range { start, end } = range;
    (start.line..=end.line).filter_map(move |line| {
        let start_column = if line == start.line { start.column } else { 1 };
        let end_column = if line == end.line {
            end.column
        } else {
            lines.line_len(line) + 1
        };
        (start_column != end_column).then_some((line, start_column, end_column))
    })
}

struct Painter<'a, 'b> {
    original: Side<'a>,
    modified: Side<'a>,
    max_edit_length: usize,
    budget: Budget<'b>,
    ranges: CompactRanges,
}

impl Painter<'_, '_> {
    /// 1 つの変更を塗る。取り消されたら `None`。
    fn paint_change(&mut self, change: &DetailedLineRangeMapping) -> Option<()> {
        // toLineChanges は、片側の行の範囲が空の変更に charChanges を付けない。
        let char_changes = if change.original.is_empty() || change.modified.is_empty() {
            None
        } else {
            change.inner_changes.as_deref()
        };
        match char_changes {
            Some(char_changes) if !char_changes.is_empty() => {
                for &mapping in char_changes {
                    let mapping = self.normalize_range_mapping(mapping);
                    self.paint_char_change(mapping)?;
                }
            }
            _ => {
                self.original.push_whole_lines(
                    change.original,
                    CompactRangeKind::Delete,
                    CompactRangeKind::EmptyLineDelete,
                    &mut self.ranges.original,
                );
                self.modified.push_whole_lines(
                    change.modified,
                    CompactRangeKind::Insert,
                    CompactRangeKind::EmptyLineInsert,
                    &mut self.ranges.modified,
                );
            }
        }
        Some(())
    }

    /// 行全体どうしの文字の変更を、次の行の 1 列目まで広げる。差分エディタの `normalizeRangeMapping`
    /// （diffEditorViewModel.ts）。両側とも最後の行でないときだけ広げる。
    fn normalize_range_mapping(&self, mapping: RangeMapping) -> RangeMapping {
        let (original, modified) = (mapping.original, mapping.modified);
        let ends_at_line_end = |side: Side<'_>, range: Range| {
            side.max_column(range.end.line) == Some(range.end.column)
                && range.end.line < side.line_count()
        };
        if original.start.column == 1
            && modified.start.column == 1
            && (original.end.column != 1 || modified.end.column != 1)
            && ends_at_line_end(self.original, original)
            && ends_at_line_end(self.modified, modified)
        {
            let next_line = |range: Range| Range {
                start: range.start,
                end: Position {
                    line: range.end.line + 1,
                    column: 1,
                },
            };
            return RangeMapping {
                original: next_line(original),
                modified: next_line(modified),
            };
        }
        mapping
    }

    /// 1 つの文字の変更を、`diffChars` の部品か、上限に当たったら Monaco の文字範囲で塗る。取り消されたら `None`。
    fn paint_char_change(&mut self, mapping: RangeMapping) -> Option<()> {
        let original_text = self.original.value_in_range(mapping.original);
        let modified_text = self.modified.value_in_range(mapping.modified);
        let runnable = self.budget.is_valid();
        if self.budget.was_cancelled() {
            return None;
        }
        let parts = if original_text.is_empty() || modified_text.is_empty() {
            // 片側が空なら、jsdiff の結果は上限がなければ部品 1 つ（両側が空なら 0）になる。探索せずに作る。
            // 上限を当てると、4,097 文字以上の追加だけの変更が粗くなるが、塗る範囲は上限のない結果（現行）と同じ
            // なので、作業量を使わず、粗く塗った数にも入れない。
            Some(one_sided_parts(original_text.len(), modified_text.len()))
        } else if runnable {
            match jsdiff::diff_chars(
                original_text,
                modified_text,
                self.max_edit_length,
                &mut self.budget,
            ) {
                Outcome::Parts(parts) => Some(parts),
                Outcome::Stopped if self.budget.was_cancelled() => return None,
                Outcome::TooLong | Outcome::Stopped => None,
            }
        } else {
            None
        };
        if let Some(parts) = parts {
            self.paint_parts(mapping, &parts);
        } else {
            self.ranges.coarse_char_changes += 1;
            self.original.push_range(
                self.original.validate_range(mapping.original),
                CompactRangeKind::Delete,
                &mut self.ranges.original,
            );
            self.modified.push_range(
                self.modified.validate_range(mapping.modified),
                CompactRangeKind::Insert,
                &mut self.ranges.modified,
            );
        }
        Some(())
    }

    /// `diffChars` の部品を、文字の変更の開始位置からのオフセットで塗る。起点はサロゲートペアで広げる前の位置。
    fn paint_parts(&mut self, mapping: RangeMapping, parts: &[Part]) {
        let original_base = self.original.offset_at(mapping.original.start);
        let modified_base = self.modified.offset_at(mapping.modified.start);
        let (mut original_offset, mut modified_offset) = (0, 0);
        for part in parts {
            match part.kind {
                PartKind::Removed => {
                    let start = original_base + original_offset;
                    self.original.push_offsets(
                        start,
                        start + part.units,
                        CompactRangeKind::Delete,
                        &mut self.ranges.original,
                    );
                }
                PartKind::Added => {
                    let start = modified_base + modified_offset;
                    self.modified.push_offsets(
                        start,
                        start + part.units,
                        CompactRangeKind::Insert,
                        &mut self.ranges.modified,
                    );
                }
                PartKind::Common => {}
            }
            if part.kind != PartKind::Added {
                original_offset += part.units;
            }
            if part.kind != PartKind::Removed {
                modified_offset += part.units;
            }
        }
    }
}

/// 片側が空のときの `diffChars` の結果。
fn one_sided_parts(original_units: usize, modified_units: usize) -> Vec<Part> {
    let removed = (original_units > 0).then_some(Part {
        kind: PartKind::Removed,
        units: original_units,
    });
    let added = (modified_units > 0).then_some(Part {
        kind: PartKind::Added,
        units: modified_units,
    });
    removed.into_iter().chain(added).collect()
}
