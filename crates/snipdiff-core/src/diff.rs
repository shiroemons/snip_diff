//! 行と文字の差分。Monaco 0.54 の `DefaultLinesDiffComputer` を移植する（設計書 3 章）。

mod types;

pub use types::{
    DetailedLineRangeMapping, DiffOptions, InfiniteTimeout, LineRange, LinesDiff, Position, Range,
    RangeMapping, Timeout,
};
