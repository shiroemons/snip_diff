// 移植元: monaco-editor 0.54.0 の
//   esm/vs/editor/common/diff/defaultLinesDiffComputer/algorithms/myersDiffAlgorithm.js
// Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.

//! O(ND) の Myers の差分。Monaco の `MyersDiffAlgorithm`。
//!
//! Monaco の実装の癖も、そのまま写す。
//! - 対角線の範囲の下限 `-min(d, 列 2 の長さ + d % 2)` は、列 2 の長さが奇数のとき偶奇がずれる
//!   （上限も列 1 について同じ）。ずれたときは、まだ書いていない対角線の値を読む。
//! - 値の配列（`FastInt32Array`）は長さ 10 から 2 倍ずつ伸びる `Int32Array` で、伸長前の長さの外を
//!   読むと `undefined` になり、そこから `NaN` の位置と `NaN` の経路ができる。`NaN` を `Int32Array` に
//!   書くと 0 になる。
//!
//! どちらも結果の差分に影響しうる（tests/fixtures/diff/algorithms.json で Monaco と突き合わせる）。
//!
//! 経路（Monaco の `SnakePath`）は、持ち分を数える表（`path_pool.rs`）に置く。計算を止めるときに段を
//! 1 つずつ解放せず、表ごと捨てるため（全面置換の取り消しの遅れ。設計書 3 章）。

#[cfg(test)]
mod reference;

use std::num::NonZeroU32;

use super::js;
use super::path_pool::PathTable;
use super::sequence::{DiffAlgorithmResult, OffsetRange, Sequence, SequenceDiff};
use super::timeout::Deadline;

/// 対角線の上で一致が続いた区間。Monaco の `SnakePath` の位置と長さ。
///
/// 段ができるのは一致が 1 つ以上伸びたときだけなので、位置は 0 以上、長さは 1 以上になる。
/// `u32` に詰め、長さの 0 を空き値にして、表の 1 段を 20 バイトに収める（経路の `Option<Snake>` も
/// 12 バイトのまま）。
#[derive(Clone, Copy, Debug)]
struct Snake {
    x: u32,
    y: u32,
    length: NonZeroU32,
}

impl Snake {
    /// 位置か長さが `u32` に収まらなければ `None`（呼ぶ側は時間切れと同じ扱いにする）。
    fn new(x: isize, y: isize, length: isize) -> Option<Self> {
        Some(Self {
            x: u32::try_from(x).ok()?,
            y: u32::try_from(y).ok()?,
            length: NonZeroU32::new(u32::try_from(length).ok()?)?,
        })
    }

    /// 一致の始まりの位置（列 1, 列 2）。
    fn start(self) -> (isize, isize) {
        (signed(self.x), signed(self.y))
    }

    /// 一致の終わりの位置（列 1, 列 2）。
    fn end(self) -> (isize, isize) {
        let length = signed(self.length.get());
        (signed(self.x) + length, signed(self.y) + length)
    }
}

fn signed(value: u32) -> isize {
    js::signed(value as usize)
}

/// 経路の表の 1 段。`None` は Monaco で `x`・`y`・`length` が `NaN` になった段。
type Paths = PathTable<Option<Snake>>;

const _: () = assert!(
    Paths::NODE_SIZE == 20,
    "経路の 1 段は 20 バイト（全面置換で約 80 万段になる）"
);

#[cfg(test)]
thread_local! {
    /// `NaN` の段が終点の経路に残った回数（テストで 0 を確かめる。並行に走るほかのテストと混ざらない
    /// ように、スレッドごとに数える）。
    static NAN_ENDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Monaco の `FastInt32Array`。負の添字を持てる `Int32Array` の組で、長さの伸び方まで同じにする。
///
/// 値は `Int32Array` に入るので符号付きの 32 ビットに収まるが、ここでは位置の型のまま持つ
/// （位置は列の長さを超えないので、値は変わらない）。
struct FastInt32Array {
    positive: Vec<isize>,
    negative: Vec<isize>,
}

impl FastInt32Array {
    fn new() -> Self {
        Self {
            positive: vec![0; 10],
            negative: vec![0; 10],
        }
    }

    /// 伸長前の長さの外は `None`（JS の `undefined`）。
    fn get(&self, index: isize) -> Option<isize> {
        if index < 0 {
            self.negative
                .get(index.unsigned_abs().strict_sub(1))
                .copied()
        } else {
            self.positive.get(index.unsigned_abs()).copied()
        }
    }

    fn set(&mut self, index: isize, value: isize) {
        let (array, i) = if index < 0 {
            (&mut self.negative, index.unsigned_abs().strict_sub(1))
        } else {
            (&mut self.positive, index.unsigned_abs())
        };
        if i >= array.len() {
            // 移植元は長さを 1 回だけ 2 倍にする。それでも足りない位置への書き込みは、
            // `Int32Array` の範囲外への代入として黙って捨てられる。
            let doubled = array.len() * 2;
            array.resize(doubled, 0);
        }
        if let Some(slot) = array.get_mut(i) {
            *slot = value;
        }
    }
}

/// 2 つの列の差分を Myers の方法で求める。Monaco の `MyersDiffAlgorithm.compute`。
#[expect(
    clippy::many_single_char_names,
    reason = "論文と移植元の記号（n・m・d・k・V・x・y）のまま写し、突き合わせやすくする"
)]
pub(crate) fn compute<S: Sequence + ?Sized>(
    seq_x: &S,
    seq_y: &S,
    deadline: &Deadline<'_>,
) -> DiffAlgorithmResult {
    // よくある特別な場合。早く返すと大幅に速くなる（移植元のコメント）。
    if seq_x.len() == 0 || seq_y.len() == 0 {
        return DiffAlgorithmResult::trivial(seq_x.len(), seq_y.len());
    }
    let n = seq_x.signed_len();
    let m = seq_y.signed_len();
    // 時間切れ・取り消しのとき。経路の表が `u32` に収まらないときも同じにする。表は手放さずに捨てる。
    let stopped = || DiffAlgorithmResult::trivial_timed_out(seq_x.len(), seq_y.len());

    // y は負になりうる（偶奇のずれで、まだ書いていない対角線の 0 を読んだとき）。
    // 負の位置の要素は `None` なので、一致は続かない（JS の `undefined` との比較と同じ）。
    #[expect(
        clippy::suspicious_operation_groupings,
        reason = "列 1 の x 番目と列 2 の y 番目を比べるのが正しい（対角線の上を進む）"
    )]
    let x_after_snake = |mut x: isize, mut y: isize| {
        while x < n && y < m && seq_x.element(x) == seq_y.element(y) {
            x += 1;
            y += 1;
        }
        x
    };

    // V[k]: 対角線 k で終わる、非対角の辺をちょうど d 本使う最長の経路の x。
    let first = x_after_snake(0, 0);
    let mut v = FastInt32Array::new();
    v.set(0, first);
    let mut paths = Paths::new();
    if first != 0 && extend_snake(&mut paths, 0, None, (0, 0), first).is_none() {
        return stopped();
    }

    let mut d: isize = 0;
    let end_k = 'outer: loop {
        d += 1;
        if !deadline.is_valid() {
            return stopped();
        }
        // 全段を見るので、表が小さいときに間引いて確かめる（乱択のテストを重くしない）。
        #[cfg(test)]
        if d.cast_unsigned().is_power_of_two() && paths.live() <= 4096 {
            paths.assert_consistent();
        }
        // 論文は k = -d..=d だが、結果に関わらない対角線は飛ばす（移植元のコメント）。
        let lower_bound = -(d.min(m + d % 2));
        let upper_bound = d.min(n + d % 2);
        let mut k = lower_bound;
        while k <= upper_bound {
            // 上（列 2 の要素を足す）と左（列 1 の要素を消す）から来る (d-1) の経路の x。
            let max_x_top = if k == upper_bound {
                Some(-1)
            } else {
                v.get(k + 1)
            };
            let max_x_left = if k == lower_bound {
                Some(-1)
            } else {
                v.get(k - 1).map(|x| x + 1)
            };
            let (Some(top), Some(left)) = (max_x_top, max_x_left) else {
                // どちらかが `undefined` なので、Monaco では x・y が `NaN` になる。`NaN` は範囲の判定を
                // すり抜け、`Int32Array` には 0 として入り、経路は左の対角線から `NaN` の段を伸ばす
                // （`NaN === top` は偽なので、左を選ぶ）。
                v.set(k, 0);
                if paths.extend(k, Some(k - 1), None).is_err() {
                    return stopped();
                }
                k += 2;
                continue;
            };
            let x = top.max(left).min(n);
            let y = x - k;
            if x > n || y > m {
                // この対角線は結果に関わらない（移植元のコメント）。
                k += 2;
                continue;
            }
            let new_max_x = x_after_snake(x, y);
            v.set(k, new_max_x);
            let last_path = if x == top { k + 1 } else { k - 1 };
            if new_max_x == x {
                paths.share(k, last_path);
            } else if extend_snake(&mut paths, k, Some(last_path), (x, y), new_max_x - x).is_none()
            {
                return stopped();
            }
            if let Some(vk) = v.get(k)
                && vk == n
                && vk - k == m
            {
                break 'outer k;
            }
            k += 2;
        }
    };

    #[cfg(test)]
    paths.assert_consistent();
    backtrack(paths.walk(end_k), seq_x.len(), seq_y.len())
}

/// `from` の経路の先に、`start` から `length` だけ一致が続いた段を足して、対角線 `k` に置く。
/// 位置か段の数が `u32` に収まらなければ `None`（呼ぶ側は時間切れと同じ扱いにする）。
fn extend_snake(
    paths: &mut Paths,
    k: isize,
    from: Option<isize>,
    start: (isize, isize),
    length: isize,
) -> Option<()> {
    let snake = Snake::new(start.0, start.1, length)?;
    paths.extend(k, from, Some(snake)).ok()
}

/// 終点の経路を後ろからたどり、一致した区間の間を差分にする。`steps` は終点から前への段。
fn backtrack<'a>(
    steps: impl Iterator<Item = &'a Option<Snake>>,
    len_x: usize,
    len_y: usize,
) -> DiffAlgorithmResult {
    let mut result = Vec::new();
    let mut last_aligning_pos1 = js::signed(len_x);
    let mut last_aligning_pos2 = js::signed(len_y);
    // 段を終えたら、経路の始まり（位置 0）までの間も見る。
    for step in steps.map(Some).chain([None]) {
        let snake = match step {
            Some(None) => {
                // Monaco では `NaN` の範囲を出してしまう場合。フィクスチャ（`NaN` の段を作る入力を含む）と
                // ランダムな入力の突き合わせでは、`NaN` の段が終点の経路に残ることはなかった。
                // 残ったときは、壊れた範囲を出さずに範囲全体を 1 つの変更にする。
                #[cfg(test)]
                NAN_ENDS.with(|count| count.set(count.get() + 1));
                return DiffAlgorithmResult::trivial(len_x, len_y);
            }
            Some(Some(snake)) => Some(*snake),
            None => None,
        };
        let (end_x, end_y) = snake.map_or((0, 0), Snake::end);
        if end_x != last_aligning_pos1 || end_y != last_aligning_pos2 {
            result.push(SequenceDiff::new(
                OffsetRange::new(end_x, last_aligning_pos1),
                OffsetRange::new(end_y, last_aligning_pos2),
            ));
        }
        let Some(snake) = snake else {
            break;
        };
        (last_aligning_pos1, last_aligning_pos2) = snake.start();
    }
    result.reverse();
    DiffAlgorithmResult {
        diffs: result,
        hit_timeout: false,
    }
}

#[cfg(test)]
mod tests {
    //! 経路の持ち方を変えた実装と、凍結した `Rc` 版（reference.rs）の突き合わせ。
    //!
    //! 正しさの基準は Monaco のフィクスチャ（tests/fixtures/diff/algorithms.json、diff/tests.rs）で、
    //! ここで守るのは経路の層（持ち分の数え方と、表の読み書きの順）だけ。`FastInt32Array` などは
    //! 両方で共有するので、その誤りはここでは見えない。

    use super::{NAN_ENDS, compute, reference};
    use crate::diff::tests::{NumberSequence, algorithm_sequences};
    use crate::diff::timeout::Deadline;
    use crate::diff::{InfiniteTimeout, SystemClock};

    /// 乱択の入力の形（列 1 の長さ, 列 2 の長さ, 要素の種類の数）。長さが近い組（偶奇のずれと経路の
    /// 共有が多い）を多めにし、25 個に 1 個は長い入力にする。
    fn shape(seed: u32) -> (usize, usize, u32) {
        let mut state = seed.wrapping_mul(0x9e37_79b9) | 1;
        let mut next = move |bound: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state % bound
        };
        let limit = if seed.is_multiple_of(25) { 2000 } else { 300 };
        let len1 = next(limit) as usize;
        let len2 = match next(3) {
            0 => len1,
            1 => len1 + 1,
            _ => next(limit) as usize,
        };
        (len1, len2, 1 + next(4))
    }

    /// 乱択の入力で、凍結した `Rc` 版と同じ差分を出す。`NaN` の段が終点の経路に残ることもない。
    #[test]
    fn matches_the_frozen_rc_version_on_random_inputs() {
        // 種の数は SNIPDIFF_MYERS_SEEDS で増やせる（ときどき多めに回すため）。
        let seeds = std::env::var("SNIPDIFF_MYERS_SEEDS")
            .ok()
            .and_then(|seeds| seeds.parse().ok())
            .unwrap_or(300_u32);
        let clock = SystemClock::new();
        for seed in 1..=seeds {
            let (len1, len2, alphabet) = shape(seed);
            let (seq1, seq2): (NumberSequence, NumberSequence) =
                algorithm_sequences(seed, len1, len2, alphabet);
            let deadline = Deadline::new(0, &InfiniteTimeout, &clock);
            let actual = compute(&seq1, &seq2, &deadline);
            let expected = reference::compute(&seq1, &seq2, &deadline);
            assert_eq!(
                actual, expected,
                "seed={seed} len1={len1} len2={len2} alphabet={alphabet}"
            );
        }
        assert_eq!(
            NAN_ENDS.with(std::cell::Cell::get),
            0,
            "NaN の段が終点の経路に残った"
        );
    }
}
