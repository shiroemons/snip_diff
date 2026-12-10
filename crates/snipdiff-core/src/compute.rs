//! 差分の計算の 3 段: 行の索引・差分・Side by Side の射影（設計書 6 章の 3）。
//!
//! アプリのワーカーと core のベンチ（`examples/diff_bench.rs`）の両方から呼ぶ。ベンチが測る範囲を
//! アプリの core の部分とそろえるためで、段を足すときはここに足す（ベンチに写すと、写した側だけが
//! 取り残される）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::diff::{DetailedLineRangeMapping, DiffOptions, Timeout, compute_lines_diff};
use crate::engine::Cancelled;
use crate::text::LineIndex;
use crate::view::{Hunk, SideBySideModel, hunks, project_side_by_side};

/// 片側のテキストと、その行頭位置の索引。
#[derive(Debug)]
pub struct SideText {
    /// LF に正規化した UTF-16。計算に渡した `Arc` をそのまま持つ（写さない）。
    pub text: Arc<[u16]>,
    pub index: LineIndex,
}

/// 段ごとの時間。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StageTimings {
    /// 行の索引と、差分に渡す行の切り出し。
    pub index: Duration,
    pub diff: Duration,
    pub project: Duration,
}

impl StageTimings {
    /// 3 段の和。アプリの計測では、これを core の部分の時間とする。
    #[must_use]
    pub fn total(&self) -> Duration {
        self.index + self.diff + self.project
    }
}

/// 3 段の結果。
#[derive(Debug)]
pub struct SideBySideDiff {
    pub original: SideText,
    pub modified: SideText,
    pub model: SideBySideModel,
    pub stats: DiffStats,
    /// 変更のまとまりの並び（変更箇所の移動に使う）。
    pub hunks: Vec<Hunk>,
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

/// 左右のテキスト（LF に正規化した UTF-16）から、行の索引・差分・Side by Side の射影を作る。
///
/// # Errors
///
/// `cancel` が無効になったら（新しい世代が来たら）、差分の途中で止めて `Cancelled` を返す。
/// 取り消しを見るのは差分の段だけで、索引と射影は小さいので止めない。
pub fn compute_side_by_side(
    original: Arc<[u16]>,
    modified: Arc<[u16]>,
    options: &DiffOptions,
    cancel: &dyn Timeout,
) -> Result<SideBySideDiff, Cancelled> {
    let started = Instant::now();
    let original_index = LineIndex::new(&original);
    let modified_index = LineIndex::new(&modified);
    let original_lines: Vec<&[u16]> = original_index.lines(&original).collect();
    let modified_lines: Vec<&[u16]> = modified_index.lines(&modified).collect();
    let indexed = Instant::now();

    let diff =
        compute_lines_diff(&original_lines, &modified_lines, options, cancel).ok_or(Cancelled)?;
    let diffed = Instant::now();

    let model = project_side_by_side(&diff, &original_index, &modified_index);
    let hunks = hunks(&diff.changes, &model);
    let projected = Instant::now();

    // 行の切り出しはテキストを借りているので、テキストを結果に移す前に手放す。
    drop((original_lines, modified_lines));
    Ok(SideBySideDiff {
        original: SideText {
            text: original,
            index: original_index,
        },
        modified: SideText {
            text: modified,
            index: modified_index,
        },
        model,
        stats: DiffStats::new(&diff.changes),
        hunks,
        hit_timeout: diff.hit_timeout,
        timings: StageTimings {
            index: indexed - started,
            diff: diffed - indexed,
            project: projected - diffed,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::InfiniteTimeout;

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

    #[test]
    fn the_result_matches_running_the_three_stages_one_by_one() {
        let original = utf16("a\nb\nc\nd\n");
        let modified = utf16("a\nB\nc\nd\ne\n");

        let result = compute_side_by_side(
            Arc::clone(&original),
            Arc::clone(&modified),
            &OPTIONS,
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない");

        let original_index = LineIndex::new(&original);
        let modified_index = LineIndex::new(&modified);
        let original_lines: Vec<&[u16]> = original_index.lines(&original).collect();
        let modified_lines: Vec<&[u16]> = modified_index.lines(&modified).collect();
        let diff = compute_lines_diff(&original_lines, &modified_lines, &OPTIONS, &InfiniteTimeout)
            .expect("取り消していないのに結果がない");
        assert_eq!(
            result.model,
            project_side_by_side(&diff, &original_index, &modified_index)
        );
        assert_eq!(result.hit_timeout, diff.hit_timeout);
        assert_eq!(result.hunks, hunks(&diff.changes, &result.model));
        assert_eq!(result.original.index, original_index);
        assert_eq!(result.modified.index, modified_index);
    }

    #[test]
    fn the_texts_are_handed_back_without_copying() {
        let original = utf16("left\n");
        let modified = utf16("right\n");

        let result = compute_side_by_side(
            Arc::clone(&original),
            Arc::clone(&modified),
            &OPTIONS,
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない");

        assert!(Arc::ptr_eq(&result.original.text, &original));
        assert!(Arc::ptr_eq(&result.modified.text, &modified));
    }

    fn stats_of(original: &str, modified: &str) -> DiffStats {
        compute_side_by_side(utf16(original), utf16(modified), &OPTIONS, &InfiniteTimeout)
            .expect("取り消していないのに結果がない")
            .stats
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
        let hunks = compute_side_by_side(
            utf16("a\nb\nc\nd\n"),
            utf16("a\nB\nc\nd\ne\n"),
            &OPTIONS,
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない")
        .hunks;

        let ranges: Vec<_> = hunks
            .iter()
            .map(|hunk| (hunk.original.clone(), hunk.modified.clone(), hunk.top_row))
            .collect();
        assert_eq!(ranges, [(2..3, 2..3, 1), (5..5, 5..6, 4)]);
    }

    #[test]
    fn a_cancelled_computation_returns_cancelled() {
        let result = compute_side_by_side(
            utf16("a\nb\n"),
            utf16("a\nc\n"),
            &OPTIONS,
            &AlreadyCancelled,
        );

        assert_eq!(result.err(), Some(Cancelled));
    }
}
