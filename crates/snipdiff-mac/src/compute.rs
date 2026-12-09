//! ワーカーで動かす差分の計算（設計書 6 章の 2・3）。
//!
//! 左右の入力の写し（UTF-16）から、行の索引・差分・Side by Side の射影を作る。
//! ワーカーのスレッドで動くので、Objective-C のオブジェクトには一切触らない。

use std::sync::Arc;
use std::time::{Duration, Instant};

use snipdiff_core::diff::DiffOptions;
use snipdiff_core::engine::{CancelToken, Cancelled};
use snipdiff_core::text::LineIndex;
use snipdiff_core::view::{SideBySideModel, project_side_by_side};

// Monaco の移植が揃うまでは、段階 1 の GUI の判定だけに仮の差分を使える（設計書 17 章）。
cfg_select! {
    feature = "provisional-similar" => {
        use snipdiff_core::provisional_diff::compute_lines_diff;
    }
    _ => {
        use snipdiff_core::diff::compute_lines_diff;
    }
}

/// 現行の既定（前後の空白を無視しない）と、Monaco の差分エディタの既定の時間の上限（5 秒）。
pub(crate) const DEFAULT_DIFF_OPTIONS: DiffOptions = DiffOptions {
    ignore_trim_whitespace: false,
    max_computation_time_ms: 5_000,
    extend_to_subwords: false,
};

/// ワーカーに渡す入力。左右の写しは `Arc` で共有し、変わっていない側は写し直さない。
#[derive(Debug)]
pub(crate) struct DiffInput {
    pub(crate) original: Arc<[u16]>,
    pub(crate) modified: Arc<[u16]>,
    pub(crate) options: DiffOptions,
}

/// 片側のテキストと、その行頭位置の索引。
#[derive(Debug)]
pub(crate) struct SideText {
    pub(crate) text: Arc<[u16]>,
    pub(crate) index: LineIndex,
}

/// core の部分の内訳（設計書 6 章の 3。段階 1 の撤退の判断は GUI の部分で行うので、分けて出す）。
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(feature = "e2e-driver"),
    expect(dead_code, reason = "内訳は e2e-driver の計測でだけ読む")
)]
pub(crate) struct CoreTimings {
    /// 行の索引と行の切り出し。
    pub(crate) index: Duration,
    pub(crate) diff: Duration,
    pub(crate) project: Duration,
}

impl CoreTimings {
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn total(&self) -> Duration {
        self.index + self.diff + self.project
    }
}

/// ワーカーが返す結果。
#[derive(Debug)]
pub(crate) struct DiffOutput {
    pub(crate) original: SideText,
    pub(crate) modified: SideText,
    pub(crate) model: SideBySideModel,
    /// 時間の上限に当たって、範囲をまとめた粗い結果か（「簡易表示」）。
    pub(crate) hit_timeout: bool,
    pub(crate) timings: CoreTimings,
}

/// 差分を計算して射影する。新しい世代が来たら、差分の途中で `Cancelled` を返して止める。
pub(crate) fn compute(input: DiffInput, token: &CancelToken<'_>) -> Result<DiffOutput, Cancelled> {
    let started = Instant::now();
    let original_index = LineIndex::new(&input.original);
    let modified_index = LineIndex::new(&input.modified);
    let original_lines: Vec<&[u16]> = original_index.lines(&input.original).collect();
    let modified_lines: Vec<&[u16]> = modified_index.lines(&input.modified).collect();
    let indexed = Instant::now();

    let diff = compute_lines_diff(&original_lines, &modified_lines, &input.options, token)
        .ok_or(Cancelled)?;
    let diffed = Instant::now();

    let model = project_side_by_side(&diff, &original_index, &modified_index);
    let projected = Instant::now();

    Ok(DiffOutput {
        original: SideText {
            text: input.original,
            index: original_index,
        },
        modified: SideText {
            text: input.modified,
            index: modified_index,
        },
        model,
        hit_timeout: diff.hit_timeout,
        timings: CoreTimings {
            index: indexed - started,
            diff: diffed - indexed,
            project: projected - diffed,
        },
    })
}
