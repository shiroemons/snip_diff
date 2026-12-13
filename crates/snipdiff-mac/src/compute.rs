//! ワーカーで動かす差分の計算（設計書 6 章の 2・3）。
//!
//! 3 段（行の索引・差分・射影）は core の `compute_diff` が行い、core のベンチと同じ関数を使う。
//! ワーカーのスレッドで動くので、Objective-C のオブジェクトには一切触らない。

use std::sync::Arc;

use snipdiff_core::compute::{ComputedDiff, DiffResult, ViewSpec, compute_diff, recompute_view};
use snipdiff_core::diff::DiffOptions;
use snipdiff_core::engine::{CancelToken, Cancelled};

/// ワーカーに渡す入力。`options` は session の `diff_options` から作る。左右の写しは `Arc` で共有し、変わっていない側は写し直さない。
#[derive(Debug)]
pub(crate) struct DiffInput {
    pub(crate) original: Arc<[u16]>,
    pub(crate) modified: Arc<[u16]>,
    pub(crate) options: DiffOptions,
    /// 表示の形と折りたたみと Compact（表示の版）。
    pub(crate) view: ViewSpec,
    /// 使い回す差分。Compact の切り替えで、表示中の差分が今の入力と設定のものなら入れる。
    /// あれば行の差分は計算せず、Compact の文字範囲と射影だけを作り直す。
    pub(crate) reuse: Option<ComputedDiff>,
}

/// 差分を計算して射影する。新しい世代が来たら、計算の途中で `Cancelled` を返して止める。
pub(crate) fn compute(input: DiffInput, token: &CancelToken<'_>) -> Result<DiffResult, Cancelled> {
    match input.reuse {
        Some(reuse) => recompute_view(reuse, &input.view, token),
        None => compute_diff(
            input.original,
            input.modified,
            &input.options,
            &input.view,
            token,
        ),
    }
}
