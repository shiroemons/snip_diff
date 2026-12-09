// 移植元: monaco-editor 0.54.0 の
//   esm/vs/editor/common/diff/defaultLinesDiffComputer/algorithms/dynamicProgrammingDiffing.js
// Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.

//! スコア関数つきの O(MN) の差分。Monaco の `DynamicProgrammingDiffing`。
//!
//! 小さい入力（行は左右の合計が 1,700 行未満、文字は 500 文字未満）で使う。

use super::sequence::{DiffAlgorithmResult, OffsetRange, Sequence, SequenceDiff};
use super::timeout::Deadline;

/// 進んだ向き。Monaco は 1（列 1 を進む）・2（列 2 を進む）・3（斜め）の数で持つ。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Horizontal,
    Vertical,
    Diagonal,
}

/// 2 つの列の差分を、一致のスコアの合計が最大になるように求める。
///
/// `equality_score(i, j)` は一致した要素の組に足すスコア。Monaco で省略したとき（文字の差分）は常に 1。
/// スコアは浮動小数点で、合計の比較は Monaco と同じく厳密な等号で行う（同点の扱いを一致させるため、
/// スコアの計算に使う `log` も V8 と同じものにしてある。fdlibm.rs を見る）。
pub(crate) fn compute<S, F>(
    sequence1: &S,
    sequence2: &S,
    deadline: &Deadline<'_>,
    equality_score: F,
) -> DiffAlgorithmResult
where
    S: Sequence + ?Sized,
    F: Fn(usize, usize) -> f64,
{
    let (len1, len2) = (sequence1.len(), sequence2.len());
    if len1 == 0 || len2 == 0 {
        return DiffAlgorithmResult::trivial(len1, len2);
    }

    // Array2D と同じく (s1, s2) を s1 + s2 * len1 に置く。
    let index = |s1: usize, s2: usize| s1 + s2 * len1;
    // lcs_lengths[i, j]: 列 1 の i まで・列 2 の j までの、スコアの最大の合計。
    let mut lcs_lengths = vec![0.0_f64; len1 * len2];
    let mut directions = vec![Direction::Horizontal; len1 * len2];
    // 斜めに続いた長さ。連続した一致を優先するために足す。
    let mut lengths = vec![0_u32; len1 * len2];

    for s1 in 0..len1 {
        // Monaco は 1 マスごとに時間を確かめるが、1 回の確認で時計を読むので、ここでは 1 列ごとにする。
        // 列は最長で 850 マス（左右の合計 1,700 行未満）なので、止まるまでの遅れは無視できる。
        if !deadline.is_valid() {
            return DiffAlgorithmResult::trivial_timed_out(len1, len2);
        }
        for s2 in 0..len2 {
            let horizontal_len = if s1 == 0 {
                0.0
            } else {
                lcs_lengths[index(s1 - 1, s2)]
            };
            let vertical_len = if s2 == 0 {
                0.0
            } else {
                lcs_lengths[index(s1, s2 - 1)]
            };

            let extended_seq_score = if sequence1.element(super::js::signed(s1))
                == sequence2.element(super::js::signed(s2))
            {
                let mut score = if s1 == 0 || s2 == 0 {
                    0.0
                } else {
                    lcs_lengths[index(s1 - 1, s2 - 1)]
                };
                if s1 > 0 && s2 > 0 && directions[index(s1 - 1, s2 - 1)] == Direction::Diagonal {
                    // 斜めの連続を優先する（移植元のコメント）。
                    score += f64::from(lengths[index(s1 - 1, s2 - 1)]);
                }
                score + equality_score(s1, s2)
            } else {
                -1.0
            };

            let new_value = horizontal_len.max(vertical_len).max(extended_seq_score);
            let cell = index(s1, s2);
            if same(new_value, extended_seq_score) {
                // 斜めを優先する（移植元のコメント）。
                let prev_len = if s1 > 0 && s2 > 0 {
                    lengths[index(s1 - 1, s2 - 1)]
                } else {
                    0
                };
                lengths[cell] = prev_len + 1;
                directions[cell] = Direction::Diagonal;
            } else if same(new_value, horizontal_len) {
                lengths[cell] = 0;
                directions[cell] = Direction::Horizontal;
            } else {
                // 最大値は 3 つのどれかに等しいので、残りは縦。
                lengths[cell] = 0;
                directions[cell] = Direction::Vertical;
            }
            lcs_lengths[cell] = new_value;
        }
    }

    // 後ろからたどる。
    let mut result = Vec::new();
    let mut last_aligning_pos1 = super::js::signed(len1);
    let mut last_aligning_pos2 = super::js::signed(len2);
    let mut report_decreasing_aligning_positions = |s1: isize, s2: isize| {
        if s1 + 1 != last_aligning_pos1 || s2 + 1 != last_aligning_pos2 {
            result.push(SequenceDiff::new(
                OffsetRange::new(s1 + 1, last_aligning_pos1),
                OffsetRange::new(s2 + 1, last_aligning_pos2),
            ));
        }
        last_aligning_pos1 = s1;
        last_aligning_pos2 = s2;
    };
    let (mut s1, mut s2) = (len1, len2);
    // s1・s2 は「次に見るマス + 1」。0 になったら列の先頭を越えた。
    while s1 > 0 && s2 > 0 {
        match directions[index(s1 - 1, s2 - 1)] {
            Direction::Diagonal => {
                report_decreasing_aligning_positions(
                    super::js::signed(s1 - 1),
                    super::js::signed(s2 - 1),
                );
                s1 -= 1;
                s2 -= 1;
            }
            Direction::Horizontal => s1 -= 1,
            Direction::Vertical => s2 -= 1,
        }
    }
    report_decreasing_aligning_positions(-1, -1);
    result.reverse();
    DiffAlgorithmResult {
        diffs: result,
        hit_timeout: false,
    }
}

/// Monaco の `===`。スコアは足し算の順まで同じにしてあるので、厳密に等しいかで向きを選ぶ。
#[expect(
    clippy::float_cmp,
    reason = "Monaco と同じく、同点を厳密な等号で判定する"
)]
fn same(a: f64, b: f64) -> bool {
    a == b
}
