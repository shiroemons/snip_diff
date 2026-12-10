//! 行と文字の差分。Monaco 0.54 の `DefaultLinesDiffComputer` を移植する（設計書 3 章）。
//! Compact モードの文字範囲（jsdiff の `diffChars` で比べ直す）もここで求める（compact.rs）。
//!
//! 移動の検出（`computeMoves`）は現行の差分エディタが使っていないので移植しない。
//! 差分エディタが結果を表示の前に整える処理（`diffEditorViewModel` の `normalizeDocumentDiff`）も、
//! 表示の側の処理なので差分の結果には含めない（Compact は現行と同じく、整えた後の範囲を使う）。

mod compact;
mod computer;
mod dynamic_programming;
mod fdlibm;
mod heuristics;
mod js;
mod jsdiff;
mod line_sequence;
mod myers;
mod path_pool;
mod sequence;
mod slice_sequence;
#[cfg(test)]
mod tests;
mod timeout;
mod types;

pub use compact::{
    CompactLimits, CompactRange, CompactRangeKind, CompactRanges, CompactText,
    compute_compact_ranges, compute_compact_ranges_with,
};
pub use timeout::{Clock, SystemClock};
pub use types::{
    DetailedLineRangeMapping, DiffOptions, InfiniteTimeout, LineRange, LinesDiff, Position, Range,
    RangeMapping, Timeout,
};

/// 2 つの文書の行の差分と、変更された行の中の文字の差分を求める。
///
/// `original`・`modified` の各要素は改行を含まない 1 行で、UTF-16 のコードユニット列。
/// 空の配列は、空の行が 1 つの文書（Monaco の `[""]`）として扱う。
///
/// 時間の上限は `options.max_computation_time_ms`（0 は上限なし）で、達したときは Monaco と同じ
/// 粗い結果を `hit_timeout = true` で返す。`cancel.is_valid()` が `false` になって止まったときは
/// 結果を捨てる前提なので `None` を返す。
#[must_use]
pub fn compute_lines_diff(
    original: &[&[u16]],
    modified: &[&[u16]],
    options: &DiffOptions,
    cancel: &dyn Timeout,
) -> Option<LinesDiff> {
    compute_lines_diff_with_clock(original, modified, options, cancel, &SystemClock::new())
}

/// [`compute_lines_diff`] の時計を差し替えられる版。テストで時間切れを決定的に起こすために使う。
#[must_use]
pub fn compute_lines_diff_with_clock(
    original: &[&[u16]],
    modified: &[&[u16]],
    options: &DiffOptions,
    cancel: &dyn Timeout,
    clock: &dyn Clock,
) -> Option<LinesDiff> {
    const EMPTY_DOCUMENT: &[&[u16]] = &[&[]];
    let original = if original.is_empty() {
        EMPTY_DOCUMENT
    } else {
        original
    };
    let modified = if modified.is_empty() {
        EMPTY_DOCUMENT
    } else {
        modified
    };
    let deadline = timeout::Deadline::new(options.max_computation_time_ms, cancel, clock);
    let result = computer::compute_diff(original, modified, options, &deadline);
    (!deadline.was_cancelled()).then_some(result)
}
