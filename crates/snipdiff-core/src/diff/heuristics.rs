// 移植元: monaco-editor 0.54.0 の
//   esm/vs/editor/common/diff/defaultLinesDiffComputer/heuristicSequenceOptimizations.js
// Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.

//! 差分の見た目を整えるヒューリスティック。Monaco の `heuristicSequenceOptimizations`。

use std::collections::VecDeque;

use super::js;
use super::line_sequence::LineSequence;
use super::sequence::{OffsetPair, OffsetRange, Sequence, SequenceDiff};
use super::slice_sequence::LinesSliceCharSequence;

/// ずらして結合し、区切りの良い位置へ寄せる。Monaco の `optimizeSequenceDiffs`。
pub(crate) fn optimize_sequence_diffs<S: Sequence + ?Sized>(
    sequence1: &S,
    sequence2: &S,
    diffs: Vec<SequenceDiff>,
) -> Vec<SequenceDiff> {
    let mut result = join_sequence_diffs_by_shifting(sequence1, sequence2, diffs);
    // 2 回呼ぶと良くなることがある（移植元のコメント）。
    result = join_sequence_diffs_by_shifting(sequence1, sequence2, result);
    shift_sequence_diffs(sequence1, sequence2, &mut result);
    result
}

/// 挿入・削除だけの差分を左へ寄せて前の差分とつなぎ、次に右へ寄せて後ろの差分とつなぐ。
///
/// 例: `import { Baz, Bar } from "foo";` に `, Foo` を足すと、「Bar の後ろの ,」と「空白の後ろの Foo 」の
/// 2 つに分かれるのを、「Bar の後ろの , Foo」の 1 つにする（移植元のコメント）。
fn join_sequence_diffs_by_shifting<S: Sequence + ?Sized>(
    sequence1: &S,
    sequence2: &S,
    diffs: Vec<SequenceDiff>,
) -> Vec<SequenceDiff> {
    let Some(&first) = diffs.first() else {
        return diffs;
    };

    // まず全部をできるだけ左へ寄せ、つなげるものはつなぐ。
    let mut result = vec![first];
    for &diff in &diffs[1..] {
        let prev_result = *result.last().unwrap_or(&first);
        let mut cur = diff;
        if cur.seq1.is_empty() || cur.seq2.is_empty() {
            let length = cur.seq1.start - prev_result.seq1.end_exclusive;
            let mut d = 1;
            while d <= length {
                if sequence1.element(cur.seq1.start - d)
                    != sequence1.element(cur.seq1.end_exclusive - d)
                    || sequence2.element(cur.seq2.start - d)
                        != sequence2.element(cur.seq2.end_exclusive - d)
                {
                    break;
                }
                d += 1;
            }
            d -= 1;
            if d == length {
                // 前の差分とつなぐ。
                if let Some(last) = result.last_mut() {
                    *last = SequenceDiff::new(
                        OffsetRange::new(prev_result.seq1.start, cur.seq1.end_exclusive - length),
                        OffsetRange::new(prev_result.seq2.start, cur.seq2.end_exclusive - length),
                    );
                }
                continue;
            }
            cur = cur.delta(-d);
        }
        result.push(cur);
    }

    // 次に全部を右へ寄せ、つなげるものはもう一度つなぐ。
    let mut result2 = Vec::with_capacity(result.len());
    for i in 0..result.len().strict_sub(1) {
        let next_result = result[i + 1];
        let mut cur = result[i];
        if cur.seq1.is_empty() || cur.seq2.is_empty() {
            let length = next_result.seq1.start - cur.seq1.end_exclusive;
            let mut d = 0;
            while d < length {
                if !sequence1.is_strongly_equal(cur.seq1.start + d, cur.seq1.end_exclusive + d)
                    || !sequence2.is_strongly_equal(cur.seq2.start + d, cur.seq2.end_exclusive + d)
                {
                    break;
                }
                d += 1;
            }
            if d == length {
                // 後ろの差分とつなぎ、その結果を次の回で見る。
                result[i + 1] = SequenceDiff::new(
                    OffsetRange::new(cur.seq1.start + length, next_result.seq1.end_exclusive),
                    OffsetRange::new(cur.seq2.start + length, next_result.seq2.end_exclusive),
                );
                continue;
            }
            if d > 0 {
                cur = cur.delta(d);
            }
        }
        result2.push(cur);
    }
    if let Some(&last) = result.last() {
        result2.push(last);
    }
    result2
}

/// 挿入・削除だけの差分を、前後の差分に触れない範囲で区切りの良い位置へずらす。
///
/// 例: `import { I[Arr, I]Bar } from "foo";` を `import { [IArr, ]IBar } from "foo";` にする（移植元のコメント）。
fn shift_sequence_diffs<S: Sequence + ?Sized>(
    sequence1: &S,
    sequence2: &S,
    diffs: &mut [SequenceDiff],
) {
    for i in 0..diffs.len() {
        // 前の差分は、この回の前にずらした後の値を見る（移植元と同じく配列をその場で書き換える）。
        let prev_diff = i.checked_sub(1).map(|p| diffs[p]);
        let diff = diffs[i];
        let next_diff = diffs.get(i + 1).copied();
        let seq1_valid_range = OffsetRange::new(
            prev_diff.map_or(0, |p| p.seq1.end_exclusive + 1),
            next_diff.map_or_else(|| sequence1.signed_len(), |n| n.seq1.start - 1),
        );
        let seq2_valid_range = OffsetRange::new(
            prev_diff.map_or(0, |p| p.seq2.end_exclusive + 1),
            next_diff.map_or_else(|| sequence2.signed_len(), |n| n.seq2.start - 1),
        );
        if diff.seq1.is_empty() {
            diffs[i] = shift_diff_to_better_position(
                diff,
                sequence1,
                sequence2,
                seq1_valid_range,
                seq2_valid_range,
            );
        } else if diff.seq2.is_empty() {
            diffs[i] = shift_diff_to_better_position(
                diff.swap(),
                sequence2,
                sequence1,
                seq2_valid_range,
                seq1_valid_range,
            )
            .swap();
        }
    }
}

fn shift_diff_to_better_position<S: Sequence + ?Sized>(
    diff: SequenceDiff,
    sequence1: &S,
    sequence2: &S,
    seq1_valid_range: OffsetRange,
    seq2_valid_range: OffsetRange,
) -> SequenceDiff {
    // 速さのため、ずらす量に上限を置く（移植元のコメント）。
    const MAX_SHIFT_LIMIT: isize = 100;

    // 前後の差分には触れない。
    let mut delta_before = 1;
    while diff.seq1.start - delta_before >= seq1_valid_range.start
        && diff.seq2.start - delta_before >= seq2_valid_range.start
        && sequence2.is_strongly_equal(
            diff.seq2.start - delta_before,
            diff.seq2.end_exclusive - delta_before,
        )
        && delta_before < MAX_SHIFT_LIMIT
    {
        delta_before += 1;
    }
    delta_before -= 1;

    let mut delta_after = 0;
    while diff.seq1.start + delta_after < seq1_valid_range.end_exclusive
        && diff.seq2.end_exclusive + delta_after < seq2_valid_range.end_exclusive
        && sequence2.is_strongly_equal(
            diff.seq2.start + delta_after,
            diff.seq2.end_exclusive + delta_after,
        )
        && delta_after < MAX_SHIFT_LIMIT
    {
        delta_after += 1;
    }

    if delta_before == 0 && delta_after == 0 {
        return diff;
    }

    // 区切りのスコアが最も高いずらし方を選ぶ（同点なら先に見つけた方）。
    let mut best_delta = 0;
    let mut best_score = -1;
    for delta in -delta_before..=delta_after {
        let seq2_offset_start = diff.seq2.start + delta;
        let seq2_offset_end_exclusive = diff.seq2.end_exclusive + delta;
        let seq1_offset = diff.seq1.start + delta;
        let score = sequence1.boundary_score(seq1_offset)
            + sequence2.boundary_score(seq2_offset_start)
            + sequence2.boundary_score(seq2_offset_end_exclusive);
        if score > best_score {
            best_score = score;
            best_delta = delta;
        }
    }
    diff.delta(best_delta)
}

/// 2 文字以下の一致を挟む差分をつなぐ。Monaco の `removeShortMatches`。
pub(crate) fn remove_short_matches(diffs: Vec<SequenceDiff>) -> Vec<SequenceDiff> {
    let mut result: Vec<SequenceDiff> = Vec::with_capacity(diffs.len());
    for s in diffs {
        if let Some(last) = result.last_mut()
            && (s.seq1.start - last.seq1.end_exclusive <= 2
                || s.seq2.start - last.seq2.end_exclusive <= 2)
        {
            *last = SequenceDiff::new(last.seq1.join(s.seq1), last.seq2.join(s.seq2));
        } else {
            result.push(s);
        }
    }
    result
}

/// 単語（または部分語）の一部だけが変わったとき、単語の全体を変更にする。
/// Monaco の `extendDiffsToEntireWordIfAppropriate`。
pub(crate) fn extend_diffs_to_entire_word_if_appropriate(
    sequence1: &LinesSliceCharSequence,
    sequence2: &LinesSliceCharSequence,
    diffs: &[SequenceDiff],
    find_parent: fn(&LinesSliceCharSequence, isize) -> Option<OffsetRange>,
    force: bool,
) -> Vec<SequenceDiff> {
    let mut equal_mappings: VecDeque<SequenceDiff> =
        SequenceDiff::invert(diffs, sequence1.signed_len()).into();
    let mut additional = Vec::new();
    let mut last_point = OffsetPair::ZERO;

    let mut scan_word = |pair: OffsetPair,
                         equal_mapping: SequenceDiff,
                         equal_mappings: &mut VecDeque<SequenceDiff>| {
        if pair.offset1 < last_point.offset1 || pair.offset2 < last_point.offset2 {
            return;
        }
        let (Some(w1), Some(w2)) = (
            find_parent(sequence1, pair.offset1),
            find_parent(sequence2, pair.offset2),
        ) else {
            return;
        };
        let mut w = SequenceDiff::new(w1, w2);
        // 単語は pair を含むので、等しい部分との重なりは必ずある（Monaco は確かめずに使う）。
        let Some(equal_part) = w.intersect(equal_mapping) else {
            return;
        };
        let mut equal_chars1 = equal_part.seq1.len();
        let mut equal_chars2 = equal_part.seq2.len();

        // 単語は前の等しい部分には触れない（もう処理した）が、後ろの等しい部分には触れうる。
        while let Some(&next) = equal_mappings.front() {
            let intersects = next.seq1.intersects(w.seq1) || next.seq2.intersects(w.seq2);
            if !intersects {
                break;
            }
            // 重なりがあるので、単語は空ではない。等しい部分の先頭は左右で同じ文字なので、両方とも単語になる。
            let (Some(v1), Some(v2)) = (
                find_parent(sequence1, next.seq1.start),
                find_parent(sequence2, next.seq2.start),
            ) else {
                break;
            };
            let v = SequenceDiff::new(v1, v2);
            let Some(equal_part) = v.intersect(next) else {
                break;
            };
            equal_chars1 += equal_part.seq1.len();
            equal_chars2 += equal_part.seq2.len();
            w = w.join(v);
            if w.seq1.end_exclusive >= next.seq1.end_exclusive {
                // 単語が次の等しい部分を越えて続く。
                equal_mappings.pop_front();
            } else {
                break;
            }
        }

        let equal_chars = equal_chars1 + equal_chars2;
        let word_chars = w.seq1.len() + w.seq2.len();
        // Monaco は `equal < (w1 + w2) * 2 / 3` を浮動小数点で比べる。2 倍した整数を 3 で割った値は
        // 整数にならない限り丸めで整数をまたがないので、両辺を 3 倍した整数の比較と同じになる。
        if (force && equal_chars < word_chars) || equal_chars * 3 < word_chars * 2 {
            additional.push(w);
        }
        last_point = w.end_exclusives();
    };

    while let Some(next) = equal_mappings.pop_front() {
        if next.seq1.is_empty() {
            continue;
        }
        scan_word(next.starts(), next, &mut equal_mappings);
        // 等しい部分は空でないので、-1 した位置は左右で等しい文字（移植元のコメント）。
        scan_word(next.end_exclusives().delta(-1), next, &mut equal_mappings);
    }

    merge_sequence_diffs(diffs, &additional)
}

/// 2 つの並んだ差分の列を、位置の順に合わせ、重なり・接するものをつなぐ。Monaco の `mergeSequenceDiffs`。
fn merge_sequence_diffs(diffs1: &[SequenceDiff], diffs2: &[SequenceDiff]) -> Vec<SequenceDiff> {
    let mut result: Vec<SequenceDiff> = Vec::with_capacity(diffs1.len() + diffs2.len());
    let (mut i, mut j) = (0, 0);
    loop {
        // 始まりが同じなら 2 つ目の列（単語への拡張）を先に取る（移植元の `<` のとおり）。
        let next = match (diffs1.get(i), diffs2.get(j)) {
            (Some(&sd1), Some(sd2)) if sd1.seq1.start < sd2.seq1.start => {
                i += 1;
                sd1
            }
            (Some(&sd1), None) => {
                i += 1;
                sd1
            }
            (_, Some(&sd2)) => {
                j += 1;
                sd2
            }
            (None, None) => break,
        };
        if let Some(last) = result.last_mut()
            && last.seq1.end_exclusive >= next.seq1.start
        {
            *last = last.join(next);
        } else {
            result.push(next);
        }
    }
    result
}

/// 空白を除くと 4 文字以下の一致行を挟む差分をつなぐ。Monaco の `removeVeryShortMatchingLinesBetweenDiffs`。
pub(crate) fn remove_very_short_matching_lines_between_diffs(
    sequence1: &LineSequence<'_>,
    diffs: Vec<SequenceDiff>,
) -> Vec<SequenceDiff> {
    repeat_joining(diffs, |before, after| {
        let unchanged_range = OffsetRange::new(before.seq1.end_exclusive, after.seq1.start);
        sequence1.non_whitespace_len_at_most(unchanged_range, 4)
            && (before.seq1.len() + before.seq2.len() > 5
                || after.seq1.len() + after.seq2.len() > 5)
    })
}

/// 隣り合う差分を `should_join` でつなぐことを、つなぐものがなくなるまで（最大 11 回）繰り返す。
///
/// Monaco の `do { ... } while (counter++ < 10 && shouldRepeat)` と同じ回数にする。
fn repeat_joining(
    mut diffs: Vec<SequenceDiff>,
    should_join: impl Fn(SequenceDiff, SequenceDiff) -> bool,
) -> Vec<SequenceDiff> {
    let Some(&first) = diffs.first() else {
        return diffs;
    };
    let mut counter = 0;
    loop {
        let mut should_repeat = false;
        let mut result = vec![diffs.first().copied().unwrap_or(first)];
        for &cur in &diffs[1..] {
            let last_result = *result.last().unwrap_or(&first);
            if should_join(last_result, cur) {
                should_repeat = true;
                if let Some(last) = result.last_mut() {
                    *last = last.join(cur);
                }
            } else {
                result.push(cur);
            }
        }
        diffs = result;
        let keep_going = counter < 10 && should_repeat;
        counter += 1;
        if !keep_going {
            return diffs;
        }
    }
}

/// 長い変更の間の短い一致をつなぎ、行頭・行末の短い残りも変更に含める。
/// Monaco の `removeVeryShortMatchingTextBetweenLongDiffs`。
pub(crate) fn remove_very_short_matching_text_between_long_diffs(
    sequence1: &LinesSliceCharSequence,
    sequence2: &LinesSliceCharSequence,
    diffs: Vec<SequenceDiff>,
) -> Vec<SequenceDiff> {
    let diffs = repeat_joining(diffs, |before, after| {
        let unchanged_range = OffsetRange::new(before.seq1.end_exclusive, after.seq1.start);
        let unchanged_line_count = sequence1.count_lines_in(unchanged_range);
        if unchanged_line_count > 5 || unchanged_range.len() > 500 {
            return false;
        }
        let unchanged_text = js::trim(sequence1.text(unchanged_range));
        // `split(/\r\n|\r|\n/).length > 1` は改行を含むこと。
        if unchanged_text.len() > 20
            || unchanged_text
                .iter()
                .any(|&unit| unit == 0x0A || unit == 0x0D)
        {
            return false;
        }
        let weight = |range1: OffsetRange, range2: OffsetRange| {
            let side1 = sequence1.count_lines_in(range1) * 40 + range1.len();
            let side2 = sequence2.count_lines_in(range2) * 40 + range2.len();
            combined_weight(side1, side2)
        };
        // TODO（移植元）: ニューラルネットで数から結果を出せるかもしれない。
        weight(before.seq1, before.seq2) + weight(after.seq1, after.seq2) > join_threshold()
    });

    // 行頭・行末に残った短い一致（空白を除いて 3 文字以下）を、長い変更に含める。
    let mut new_diffs: Vec<SequenceDiff> = Vec::with_capacity(diffs.len());
    for (i, &cur) in diffs.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| diffs[p]);
        let next = diffs.get(i + 1).copied();
        let should_mark_as_changed = |text: &[u16]| {
            !text.is_empty() && js::trim(text).len() <= 3 && cur.seq1.len() + cur.seq2.len() > 100
        };

        let mut new_diff = cur;
        let full_range1 = sequence1.extend_to_full_lines(cur.seq1);
        let prefix = sequence1.text(OffsetRange::new(full_range1.start, cur.seq1.start));
        if should_mark_as_changed(prefix) {
            new_diff = new_diff.delta_start(-js::signed(prefix.len()));
        }
        let suffix = sequence1.text(OffsetRange::new(
            cur.seq1.end_exclusive,
            full_range1.end_exclusive,
        ));
        if should_mark_as_changed(suffix) {
            new_diff = new_diff.delta_end(js::signed(suffix.len()));
        }

        let available_space = SequenceDiff::from_offset_pairs(
            prev.map_or(OffsetPair::ZERO, SequenceDiff::end_exclusives),
            next.map_or(OffsetPair::MAX, SequenceDiff::starts),
        );
        // 広げた範囲は元の差分を含み、元の差分は前後の差分の間にあるので、重なりは必ずある。
        let result = new_diff.intersect(available_space).unwrap_or(cur);
        if let Some(last) = new_diffs.last_mut()
            && result.starts() == last.end_exclusives()
        {
            *last = last.join(result);
        } else {
            new_diffs.push(result);
        }
    }
    new_diffs
}

/// 片側の重みの上限（`2 * 40 + 50`）。
const MAX_WEIGHT: f64 = 130.0;

/// `Math.pow(Math.pow(cap(a), 1.5) + Math.pow(cap(b), 1.5), 1.5)`。
///
/// `powf` の最後のビットは V8 の `Math.pow` と違いうるが、引数は 0〜130 の整数なので、
/// しきい値との比較の結果が変わらないことをテストで確かめてある（`join_threshold_margin_is_wide`）。
fn combined_weight(side1: isize, side2: isize) -> f64 {
    let cap = |v: isize| js::number(usize::try_from(v).unwrap_or(0)).min(MAX_WEIGHT);
    (cap(side1).powf(1.5) + cap(side2).powf(1.5)).powf(1.5)
}

/// `((max ** 1.5) ** 1.5) * 1.3`。
fn join_threshold() -> f64 {
    MAX_WEIGHT.powf(1.5).powf(1.5) * 1.3
}

#[cfg(test)]
mod tests {
    use super::{MAX_WEIGHT, combined_weight, join_threshold};

    /// `combined_weight` の和としきい値の差が、`powf` の誤差（数 ulp）よりずっと大きいこと。
    /// これが成り立てば、`powf` と V8 の `Math.pow` の最後のビットの違いで、つなぐかどうかの判定は変わらない。
    #[test]
    fn join_threshold_margin_is_wide() {
        let max: isize = 130;
        assert_eq!(
            MAX_WEIGHT.to_bits(),
            130.0_f64.to_bits(),
            "上限の値が変わったらこのテストも直す"
        );
        let mut weights: Vec<f64> = (0..=max)
            .flat_map(|a| (a..=max).map(move |b| combined_weight(a, b)))
            .collect();
        weights.sort_by(f64::total_cmp);
        weights.dedup();
        let threshold = join_threshold();
        let mut nearest = f64::INFINITY;
        for &a in &weights {
            let target = threshold - a;
            let i = weights.partition_point(|&b| b < target);
            for b in [i.checked_sub(1), Some(i)]
                .into_iter()
                .flatten()
                .filter_map(|j| weights.get(j))
            {
                nearest = nearest.min(((a + b) - threshold).abs() / threshold);
            }
        }
        assert!(
            nearest > 1e-9,
            "しきい値に近すぎる組がある（相対差 {nearest}）"
        );
    }
}
