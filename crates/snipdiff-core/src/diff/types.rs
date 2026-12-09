//! 差分の結果の型。Monaco の linesDiffComputer.ts・rangeMapping.ts と同じ形にする。
//!
//! 行番号と列は Monaco と同じく 1 始まりで、列は UTF-16 のコードユニットで数える。
//! フィクスチャ（Monaco の出力）とそのまま突き合わせられるようにするため。

/// 行の範囲 `[start, end_exclusive)`。Monaco の `LineRange`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineRange {
    pub start: u32,
    pub end_exclusive: u32,
}

impl LineRange {
    #[must_use]
    pub const fn new(start: u32, end_exclusive: u32) -> Self {
        debug_assert!(start <= end_exclusive, "LineRange の始まりが終わりより後ろ");
        Self {
            start,
            end_exclusive,
        }
    }

    #[must_use]
    pub const fn len(&self) -> u32 {
        self.end_exclusive - self.start
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.start == self.end_exclusive
    }
}

/// 文書の中の位置。Monaco の `Position`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

/// 文字の範囲 `[start, end)`。Monaco の `Range`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

/// 元と変更後の文字の範囲の対応。Monaco の `RangeMapping`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RangeMapping {
    pub original: Range,
    pub modified: Range,
}

/// 変更された行の範囲の対応と、その中の文字単位の変更。Monaco の `DetailedLineRangeMapping`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailedLineRangeMapping {
    pub original: LineRange,
    pub modified: LineRange,
    /// Monaco では undefined になりうるので Option にする。
    pub inner_changes: Option<Vec<RangeMapping>>,
}

/// 差分の結果。Monaco の `LinesDiff`（移動検出は移植しないので moves はない）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinesDiff {
    pub changes: Vec<DetailedLineRangeMapping>,
    /// 時間上限に当たって、範囲をまとめた粗い結果になったか（「簡易表示」）。
    /// 世代の取り消しで止まった結果は捨てるので、ここには含めない（設計書 6 章の 2）。
    pub hit_timeout: bool,
}

/// 差分の計算の設定。Monaco の `ILinesDiffComputerOptions`（computeMoves は移植しない）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffOptions {
    pub ignore_trim_whitespace: bool,
    /// 0 は上限なし。現行の差分エディタは 5,000。
    pub max_computation_time_ms: u64,
    pub extend_to_subwords: bool,
}

/// 計算を続けてよいか。Monaco の `ITimeout`。
///
/// 時間上限に加えて、engine が「新しい世代が来ていないか」をここで返し、計算を取り消す。
/// テストでは時計を差し替えて、時間切れを決定的に起こす。
pub trait Timeout {
    fn is_valid(&self) -> bool;
}

/// 打ち切らない。Monaco の `InfiniteTimeout`。フィクスチャとの照合に使う。
#[derive(Clone, Copy, Debug, Default)]
pub struct InfiniteTimeout;

impl Timeout for InfiniteTimeout {
    fn is_valid(&self) -> bool {
        true
    }
}
