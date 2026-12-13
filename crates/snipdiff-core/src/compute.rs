//! 差分の計算の 3 段: 行の索引・差分・射影（設計書 6 章の 3）。
//!
//! アプリのワーカーと core のベンチ（`examples/diff_bench.rs`）の両方から呼ぶ。ベンチが測る範囲を
//! アプリの core の部分とそろえるためで、段を足すときはここに足す（ベンチに写すと、写した側だけが
//! 取り残される）。
//!
//! 射影は、表示の版（`ViewSpec`）に合わせる。結果には差分そのものも入れ、表示の形の切り替えや
//! 折りたたみの展開のときは、差分を計算し直さずに射影だけをやり直せるようにする（設計書 4 章）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::diff::{
    CompactRanges, CompactText, DetailedLineRangeMapping, DiffOptions, LinesDiff, Timeout,
    compute_compact_ranges, compute_lines_diff,
};
use crate::engine::Cancelled;
use crate::text::LineIndex;
use crate::view::{FoldState, Layout, Projection, UnchangedRegion, fold_regions, project};

pub use crate::view::SideText;

/// 段ごとの時間。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageTimings {
    /// 行の索引と、差分に渡す行の切り出し。
    pub index: Duration,
    pub diff: Duration,
    /// Compact の文字範囲（Compact でなければ 0）。
    pub compact: Duration,
    /// 折りたたむ範囲の決定と射影。
    pub project: Duration,
}

impl StageTimings {
    /// 3 段の和。アプリの計測では、これを core の部分の時間とする。
    #[must_use]
    pub fn total(&self) -> Duration {
        self.index + self.diff + self.compact + self.project
    }
}

/// 射影の指定（表示の版）。計算を頼むときに渡し、結果と一緒に返る。
#[derive(Clone, Debug, Default)]
pub struct ViewSpec {
    /// 表示の形。
    pub layout: Layout,
    /// 変更のない範囲を折りたたむか（Compact か、設定の hideUnchangedRegions）。
    pub folding: bool,
    /// Compact の文字範囲を求めるか。範囲を求めた結果は Compact で射影し、射影し直すときも使い回す
    /// （Compact の切り替えは、表示の版ではなく計算し直しで反映する）。
    pub compact: bool,
    /// 前の世代の折りたたみの状態。見えていた行を見えたままにするのに使う。
    pub previous: Option<FoldState>,
    /// 表示の版。利用者が表示の形や折りたたみの展開を変えるたびに増やす。届いた結果の版が今の版と
    /// 違えば、届いた差分から射影し直す（計算中の操作が、届いた結果で元に戻らないように）。
    pub version: u64,
}

/// 3 段の結果。
#[derive(Debug)]
pub struct DiffResult {
    pub original: SideText,
    pub modified: SideText,
    /// 差分。射影し直すときに使う。
    pub diff: Arc<LinesDiff>,
    /// 差分を計算した設定。Compact の切り替えで差分を使い回せるかの判定に使う。
    pub options: DiffOptions,
    /// Compact の文字範囲（Compact でなければ `None`）。射影し直すときに使う。
    pub compact: Option<Arc<CompactRanges>>,
    /// 折りたたむ範囲（折りたたまないなら空）。
    pub regions: Arc<[UnchangedRegion]>,
    /// 差分ペインに写した結果。
    pub projection: Projection,
    /// 射影に使った表示の版（`ViewSpec::version`）。
    pub spec_version: u64,
    pub stats: DiffStats,
    /// 時間の上限に当たって、範囲をまとめた粗い結果か（「簡易表示」）。
    pub hit_timeout: bool,
    pub timings: StageTimings,
}

/// ステータスバーの統計（+N / -N / N hunks）。差分の結果から数え、保存しない（設計書 2.1 節）。
///
/// 行を書き換えた変更は、削除と追加の両方に数える（git の --stat と同じ）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiffStats {
    /// 右にだけある行の数。
    pub added: u32,
    /// 左にだけある行の数。
    pub removed: u32,
    /// 変更のまとまりの数。
    pub hunks: u32,
}

impl DiffStats {
    #[must_use]
    pub fn new(changes: &[DetailedLineRangeMapping]) -> Self {
        changes.iter().fold(Self::default(), |stats, change| Self {
            added: stats.added + change.modified.len(),
            removed: stats.removed + change.original.len(),
            hunks: stats.hunks + 1,
        })
    }
}

/// 差分 `diff` の折りたたむ範囲を決め、`spec` の表示の形で射影する。`compact` があれば Compact で射影する。
/// 射影し直すときにも使う。
#[must_use]
pub fn reproject(
    diff: &LinesDiff,
    original: &SideText,
    modified: &SideText,
    spec: &ViewSpec,
    compact: Option<&CompactRanges>,
) -> (Arc<[UnchangedRegion]>, Projection) {
    let regions: Arc<[UnchangedRegion]> = if spec.folding {
        fold_regions(&diff.changes, original, modified, spec.previous.as_ref()).into()
    } else {
        Arc::from([])
    };
    let projection = project(diff, original, modified, spec.layout, &regions, compact);
    (regions, projection)
}

/// 左右のテキスト（LF に正規化した UTF-16）から、行の索引・差分・射影を作る。Compact なら
/// （`spec.compact`）、差分と射影の間で Compact の文字範囲も求める。
///
/// # Errors
///
/// `cancel` が無効になったら（新しい世代が来たら）、差分か Compact の文字範囲の途中で止めて
/// `Cancelled` を返す。索引と射影は小さいので止めない。
pub fn compute_diff(
    original: Arc<[u16]>,
    modified: Arc<[u16]>,
    options: &DiffOptions,
    spec: &ViewSpec,
    cancel: &dyn Timeout,
) -> Result<DiffResult, Cancelled> {
    let started = Instant::now();
    let original = SideText {
        index: Arc::new(LineIndex::new(&original)),
        text: original,
    };
    let modified = SideText {
        index: Arc::new(LineIndex::new(&modified)),
        text: modified,
    };
    let original_lines: Vec<&[u16]> = original.index.lines(&original.text).collect();
    let modified_lines: Vec<&[u16]> = modified.index.lines(&modified.text).collect();
    let indexed = Instant::now();

    let diff =
        compute_lines_diff(&original_lines, &modified_lines, options, cancel).ok_or(Cancelled)?;
    let diffed = Instant::now();
    // 行の切り出しはテキストを借りているので、テキストを結果に移す前に手放す。
    drop((original_lines, modified_lines));

    let computed = ComputedDiff {
        original,
        modified,
        diff: Arc::new(diff),
        options: *options,
    };
    let timings = StageTimings {
        index: indexed - started,
        diff: diffed - indexed,
        ..StageTimings::default()
    };
    finish(computed, spec, timings, cancel)
}

/// 計算済みの差分（`DiffResult` から取り出す）。
#[derive(Clone, Debug)]
pub struct ComputedDiff {
    pub original: SideText,
    pub modified: SideText,
    pub diff: Arc<LinesDiff>,
    /// 差分を計算した設定。
    pub options: DiffOptions,
}

impl From<&DiffResult> for ComputedDiff {
    fn from(result: &DiffResult) -> Self {
        Self {
            original: result.original.clone(),
            modified: result.modified.clone(),
            diff: Arc::clone(&result.diff),
            options: result.options,
        }
    }
}

/// 計算済みの差分を使い回し、Compact の文字範囲と射影だけを作り直す（Compact の切り替え）。
///
/// 全面置換の差分は時間の上限（5 秒）まで計算するので、Compact の切り替えのたびに計算し直すと
/// 予算（設計書 16 章の 150ms）に収まらない。左右のテキストと差分の設定が同じときだけ使う。
///
/// # Errors
///
/// `cancel` が無効になったら、Compact の文字範囲の途中で止めて `Cancelled` を返す。
pub fn recompute_view(
    computed: ComputedDiff,
    spec: &ViewSpec,
    cancel: &dyn Timeout,
) -> Result<DiffResult, Cancelled> {
    finish(computed, spec, StageTimings::default(), cancel)
}

/// 差分の後の段（Compact の文字範囲と射影）。
fn finish(
    computed: ComputedDiff,
    spec: &ViewSpec,
    mut timings: StageTimings,
    cancel: &dyn Timeout,
) -> Result<DiffResult, Cancelled> {
    let ComputedDiff {
        original,
        modified,
        diff,
        options,
    } = computed;
    let started = Instant::now();
    let compact = if spec.compact {
        let ranges = compute_compact_ranges(
            &diff,
            CompactText {
                text: &original.text,
                lines: &original.index,
            },
            CompactText {
                text: &modified.text,
                lines: &modified.index,
            },
            cancel,
        )
        .ok_or(Cancelled)?;
        Some(Arc::new(ranges))
    } else {
        None
    };
    let compacted = Instant::now();
    let (regions, projection) = reproject(&diff, &original, &modified, spec, compact.as_deref());
    timings.compact = compacted - started;
    timings.project = compacted.elapsed();

    Ok(DiffResult {
        stats: DiffStats::new(&diff.changes),
        hit_timeout: diff.hit_timeout,
        original,
        modified,
        diff,
        options,
        compact,
        regions,
        projection,
        spec_version: spec.version,
        timings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::InfiniteTimeout;
    use crate::view::{Side, project_side_by_side};

    fn utf16(text: &str) -> Arc<[u16]> {
        text.encode_utf16().collect()
    }

    const OPTIONS: DiffOptions = DiffOptions {
        ignore_trim_whitespace: false,
        max_computation_time_ms: 5_000,
        extend_to_subwords: false,
    };

    /// どの時点でも無効な判定（計算を始める前に新しい世代が来た状態）。
    struct AlreadyCancelled;

    impl Timeout for AlreadyCancelled {
        fn is_valid(&self) -> bool {
            false
        }
    }

    fn compute(original: &str, modified: &str, spec: &ViewSpec) -> DiffResult {
        compute_diff(
            utf16(original),
            utf16(modified),
            &OPTIONS,
            spec,
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない")
    }

    #[test]
    fn the_result_matches_running_the_three_stages_one_by_one() {
        let original = utf16("a\nb\nc\nd\n");
        let modified = utf16("a\nB\nc\nd\ne\n");

        let result = compute_diff(
            Arc::clone(&original),
            Arc::clone(&modified),
            &OPTIONS,
            &ViewSpec::default(),
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない");

        let original_index = LineIndex::new(&original);
        let modified_index = LineIndex::new(&modified);
        let original_lines: Vec<&[u16]> = original_index.lines(&original).collect();
        let modified_lines: Vec<&[u16]> = modified_index.lines(&modified).collect();
        let diff = compute_lines_diff(&original_lines, &modified_lines, &OPTIONS, &InfiniteTimeout)
            .expect("取り消していないのに結果がない");
        let (left, right) =
            project_side_by_side(&diff, &original_index, &modified_index).into_panes();
        let projection = &result.projection;
        assert_eq!(
            projection.pane(Side::Original).map(|pane| &pane.model),
            Some(&left)
        );
        assert_eq!(projection.modified.model, right);
        assert_eq!(*result.diff, diff);
        assert_eq!(result.hit_timeout, diff.hit_timeout);
        assert_eq!(*result.original.index, original_index);
        assert_eq!(*result.modified.index, modified_index);
    }

    #[test]
    fn the_texts_are_handed_back_without_copying() {
        let original = utf16("left\n");
        let modified = utf16("right\n");

        let result = compute_diff(
            Arc::clone(&original),
            Arc::clone(&modified),
            &OPTIONS,
            &ViewSpec::default(),
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない");

        assert!(Arc::ptr_eq(&result.original.text, &original));
        assert!(Arc::ptr_eq(&result.modified.text, &modified));
        // 折りたたまない Side by Side の差分ペインは、左右のテキストをそのまま使う。
        let projection = &result.projection;
        let left = projection
            .pane(Side::Original)
            .expect("Side by Side の左がない");
        assert!(Arc::ptr_eq(&left.text.text, &original));
        assert!(Arc::ptr_eq(&projection.modified.text.text, &modified));
    }

    fn stats_of(original: &str, modified: &str) -> DiffStats {
        compute(original, modified, &ViewSpec::default()).stats
    }

    #[test]
    fn stats_count_a_rewritten_line_as_both_added_and_removed() {
        // 2 行目の書き換えと、末尾の 1 行の追加の 2 か所。
        let stats = stats_of("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n");

        assert_eq!(
            stats,
            DiffStats {
                added: 2,
                removed: 1,
                hunks: 2,
            }
        );
    }

    #[test]
    fn stats_count_lines_of_a_multi_line_hunk() {
        let stats = stats_of("a\nb\nc\nd\ne\n", "a\ne\n");

        assert_eq!(
            stats,
            DiffStats {
                added: 0,
                removed: 3,
                hunks: 1,
            }
        );
    }

    #[test]
    fn identical_texts_have_no_stats() {
        assert_eq!(stats_of("a\nb\n", "a\nb\n"), DiffStats::default());
    }

    #[test]
    fn hunks_follow_the_changes_with_their_top_rows() {
        // 2 行目の書き換えと、末尾の 1 行の追加の 2 か所。追加は左のすき間（段 4）に並ぶ。
        let result = compute("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n", &ViewSpec::default());

        let ranges: Vec<_> = result
            .projection
            .hunks
            .iter()
            .map(|hunk| (hunk.original.clone(), hunk.modified.clone(), hunk.top_row))
            .collect();
        assert_eq!(ranges, [(2..3, 2..3, 1), (5..5, 5..6, 4)]);
    }

    #[test]
    fn the_spec_version_comes_back_with_the_projection() {
        let spec = ViewSpec {
            layout: Layout::Unified,
            version: 7,
            ..ViewSpec::default()
        };
        let result = compute("a\nb\n", "a\nc\n", &spec);

        assert_eq!(result.spec_version, 7);
        assert_eq!(result.projection.layout, Layout::Unified);
        assert!(result.projection.pane(Side::Original).is_none());
    }

    #[test]
    fn folding_hides_unchanged_lines_far_from_the_changes() {
        let lines: Vec<String> = (1..=20).map(|line| format!("line {line}")).collect();
        let original = lines.join("\n");
        let modified = original.replace("line 10", "LINE 10");
        let spec = ViewSpec {
            folding: true,
            ..ViewSpec::default()
        };
        let result = compute(&original, &modified, &spec);

        // 10 行目の前後 3 行（7〜13 行目）を残し、1〜6 行目と 14〜20 行目を隠す。
        assert_eq!(result.regions.len(), 2);
        let right = &result.projection.modified.model;
        assert_eq!(right.line_count(), 7);
        assert_eq!(right.line(1).map(|line| line.line), Some(7));
        assert_eq!(
            right
                .folds()
                .map(|(_, fold)| fold.hidden)
                .collect::<Vec<_>>(),
            [6, 7]
        );
    }

    #[test]
    fn a_cancelled_computation_returns_cancelled() {
        let result = compute_diff(
            utf16("a\nb\n"),
            utf16("a\nc\n"),
            &OPTIONS,
            &ViewSpec::default(),
            &AlreadyCancelled,
        );

        assert_eq!(result.err(), Some(Cancelled));
    }
}
