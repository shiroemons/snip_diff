// 移植元: monaco-editor 0.54.0 の
//   esm/vs/editor/common/diff/defaultLinesDiffComputer/algorithms/diffAlgorithm.js
//   esm/vs/editor/common/core/ranges/offsetRange.js
// Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.

//! 列の上の位置の範囲と、2 つの列の差分の 1 件。アルゴリズムとヒューリスティックが共有する。

/// 差分をとる列。Monaco の `ISequence`。
///
/// 位置は JS と同じく符号付きで受け、範囲の外は `None`（JS の `undefined`）を返す。
/// Monaco の Myers は、片方の列が短いときに負の位置の要素を読むことがあり、
/// `undefined` どうしでない比較は常に「等しくない」になる。その振る舞いを写すため。
pub(crate) trait Sequence {
    fn len(&self) -> usize;

    /// 要素の比較に使う値（行の列は前後の空白を除いた行の番号、文字の列は UTF-16 のコードユニット）。
    fn element(&self, offset: isize) -> Option<u32>;

    /// `offset` の位置で区切るときの良さ。大きいほど区切りに向く。
    fn boundary_score(&self, length: isize) -> i32;

    /// 2 つの位置の要素が、比較の値でなく元の内容で等しいか。
    fn is_strongly_equal(&self, offset1: isize, offset2: isize) -> bool;

    fn signed_len(&self) -> isize {
        super::js::signed(self.len())
    }
}

/// 半開区間 `[start, end_exclusive)`。Monaco の `OffsetRange`。
///
/// Monaco は `start > end_exclusive` で例外を投げるが、そうなるのは移植元の不具合のときだけで、
/// 有効な差分からは起きない。ここでは panic させず、そのまま持つ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OffsetRange {
    pub(crate) start: isize,
    pub(crate) end_exclusive: isize,
}

impl OffsetRange {
    pub(crate) const fn new(start: isize, end_exclusive: isize) -> Self {
        Self {
            start,
            end_exclusive,
        }
    }

    pub(crate) const fn of_length(length: isize) -> Self {
        Self::new(0, length)
    }

    pub(crate) const fn is_empty(self) -> bool {
        self.start == self.end_exclusive
    }

    pub(crate) const fn len(self) -> isize {
        self.end_exclusive - self.start
    }

    pub(crate) const fn delta(self, offset: isize) -> Self {
        Self::new(self.start + offset, self.end_exclusive + offset)
    }

    pub(crate) const fn delta_start(self, offset: isize) -> Self {
        Self::new(self.start + offset, self.end_exclusive)
    }

    pub(crate) const fn delta_end(self, offset: isize) -> Self {
        Self::new(self.start, self.end_exclusive + offset)
    }

    pub(crate) fn join(self, other: Self) -> Self {
        Self::new(
            self.start.min(other.start),
            self.end_exclusive.max(other.end_exclusive),
        )
    }

    /// 重なりか接する範囲。離れていれば `None`（Monaco の `undefined`）。
    pub(crate) fn intersect(self, other: Self) -> Option<Self> {
        let start = self.start.max(other.start);
        let end = self.end_exclusive.min(other.end_exclusive);
        (start <= end).then_some(Self::new(start, end))
    }

    /// 空でない重なりがあるか。
    pub(crate) fn intersects(self, other: Self) -> bool {
        self.start.max(other.start) < self.end_exclusive.min(other.end_exclusive)
    }
}

/// 2 つの列の位置の組。Monaco の `OffsetPair`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OffsetPair {
    pub(crate) offset1: isize,
    pub(crate) offset2: isize,
}

impl OffsetPair {
    pub(crate) const ZERO: Self = Self::new(0, 0);
    /// Monaco の `OffsetPair.max`（`Number.MAX_SAFE_INTEGER`）。どの位置よりも後ろであればよい。
    pub(crate) const MAX: Self = Self::new(isize::MAX, isize::MAX);

    pub(crate) const fn new(offset1: isize, offset2: isize) -> Self {
        Self { offset1, offset2 }
    }

    pub(crate) const fn delta(self, offset: isize) -> Self {
        Self::new(self.offset1 + offset, self.offset2 + offset)
    }
}

/// 列 1 の範囲を列 2 の範囲に置き換える、差分の 1 件。Monaco の `SequenceDiff`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SequenceDiff {
    pub(crate) seq1: OffsetRange,
    pub(crate) seq2: OffsetRange,
}

impl SequenceDiff {
    pub(crate) const fn new(seq1: OffsetRange, seq2: OffsetRange) -> Self {
        Self { seq1, seq2 }
    }

    pub(crate) const fn from_offset_pairs(start: OffsetPair, end_exclusive: OffsetPair) -> Self {
        Self::new(
            OffsetRange::new(start.offset1, end_exclusive.offset1),
            OffsetRange::new(start.offset2, end_exclusive.offset2),
        )
    }

    /// 差分の間の、等しい部分の並び。Monaco の `SequenceDiff.invert`。
    pub(crate) fn invert(diffs: &[Self], doc1_length: isize) -> Vec<Self> {
        let mut result = Vec::with_capacity(diffs.len() + 1);
        let mut previous: Option<Self> = None;
        // forEachAdjacent と同じく、先頭の前と末尾の後ろも 1 組として数える。
        for current in diffs.iter().copied().map(Some).chain([None]) {
            let start = previous.map_or(OffsetPair::ZERO, Self::end_exclusives);
            let end = current.map_or_else(
                || {
                    let shift = previous.map_or(0, |p| p.seq2.end_exclusive - p.seq1.end_exclusive);
                    OffsetPair::new(doc1_length, shift + doc1_length)
                },
                Self::starts,
            );
            result.push(Self::from_offset_pairs(start, end));
            previous = current;
        }
        result
    }

    pub(crate) const fn swap(self) -> Self {
        Self::new(self.seq2, self.seq1)
    }

    pub(crate) fn join(self, other: Self) -> Self {
        Self::new(self.seq1.join(other.seq1), self.seq2.join(other.seq2))
    }

    pub(crate) const fn delta(self, offset: isize) -> Self {
        Self::new(self.seq1.delta(offset), self.seq2.delta(offset))
    }

    pub(crate) const fn delta_start(self, offset: isize) -> Self {
        Self::new(self.seq1.delta_start(offset), self.seq2.delta_start(offset))
    }

    pub(crate) const fn delta_end(self, offset: isize) -> Self {
        Self::new(self.seq1.delta_end(offset), self.seq2.delta_end(offset))
    }

    pub(crate) fn intersect(self, other: Self) -> Option<Self> {
        Some(Self::new(
            self.seq1.intersect(other.seq1)?,
            self.seq2.intersect(other.seq2)?,
        ))
    }

    pub(crate) const fn starts(self) -> OffsetPair {
        OffsetPair::new(self.seq1.start, self.seq2.start)
    }

    pub(crate) const fn end_exclusives(self) -> OffsetPair {
        OffsetPair::new(self.seq1.end_exclusive, self.seq2.end_exclusive)
    }
}

/// アルゴリズムの結果。Monaco の `DiffAlgorithmResult`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiffAlgorithmResult {
    pub(crate) diffs: Vec<SequenceDiff>,
    /// 時間の上限に当たって、範囲全体を 1 つの差分にしたか。
    pub(crate) hit_timeout: bool,
}

impl DiffAlgorithmResult {
    pub(crate) fn trivial(len1: usize, len2: usize) -> Self {
        Self::whole(len1, len2, false)
    }

    pub(crate) fn trivial_timed_out(len1: usize, len2: usize) -> Self {
        Self::whole(len1, len2, true)
    }

    fn whole(len1: usize, len2: usize, hit_timeout: bool) -> Self {
        Self {
            diffs: vec![SequenceDiff::new(
                OffsetRange::of_length(super::js::signed(len1)),
                OffsetRange::of_length(super::js::signed(len2)),
            )],
            hit_timeout,
        }
    }
}
