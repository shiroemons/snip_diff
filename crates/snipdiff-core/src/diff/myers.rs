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

use std::rc::Rc;

use super::js;
use super::sequence::{DiffAlgorithmResult, OffsetRange, Sequence, SequenceDiff};
use super::timeout::Deadline;

/// 対角線の上で一致が続いた区間。Monaco の `SnakePath`。
///
/// 経路は `prev` でつながる一方向のリストで、Monaco と同じく進むたびに作り、
/// 届かなくなった経路はその場で消す（`Vec` の arena にまとめると、計算の間は解放されず、
/// 全面置換で大きく膨らむため。設計書 3 章のメモリの項）。
struct SnakePath {
    prev: Option<Rc<Self>>,
    /// `None` は Monaco で `x`・`y`・`length` が `NaN` になった経路。
    snake: Option<Snake>,
}

#[derive(Clone, Copy)]
struct Snake {
    x: isize,
    y: isize,
    length: isize,
}

impl Drop for SnakePath {
    /// 既定の `Drop` は `prev` を再帰でたどるので、数万〜百万段の経路ではスタックがあふれる。
    /// スタックあふれは panic ではないので engine の `catch_unwind` でも止まらず、アプリごと落ちる。
    /// そこで前から 1 段ずつ外し、ほかから参照されている段に着いたらそこで止める（設計書 3 章）。
    fn drop(&mut self) {
        let mut prev = self.prev.take();
        while let Some(node) = prev {
            // 外した段の `prev` は空にしてから捨てるので、ここで再帰は起きない。
            // ほかの経路と共有している段（`into_inner` が `None` を返す段）は、最後の持ち主が捨てるときに
            // 同じ手順で外す。
            prev = Rc::into_inner(node).and_then(|mut node| node.prev.take());
        }
    }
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

/// Monaco の `FastArrayNegativeIndices`（経路の配列）。普通の JS の配列なので、どの位置にも書ける。
struct PathArray {
    positive: Vec<Option<Rc<SnakePath>>>,
    negative: Vec<Option<Rc<SnakePath>>>,
}

impl PathArray {
    const fn new() -> Self {
        Self {
            positive: Vec::new(),
            negative: Vec::new(),
        }
    }

    const fn slot(index: isize) -> (bool, usize) {
        if index < 0 {
            (true, index.unsigned_abs().strict_sub(1))
        } else {
            (false, index.unsigned_abs())
        }
    }

    fn get(&self, index: isize) -> Option<Rc<SnakePath>> {
        let (negative, i) = Self::slot(index);
        let array = if negative {
            &self.negative
        } else {
            &self.positive
        };
        array.get(i).cloned().flatten()
    }

    fn set(&mut self, index: isize, value: Option<Rc<SnakePath>>) {
        let (negative, i) = Self::slot(index);
        let array = if negative {
            &mut self.negative
        } else {
            &mut self.positive
        };
        if i >= array.len() {
            array.resize_with(i + 1, || None);
        }
        array[i] = value;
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
    let mut paths = PathArray::new();
    paths.set(
        0,
        (first != 0).then(|| {
            Rc::new(SnakePath {
                prev: None,
                snake: Some(Snake {
                    x: 0,
                    y: 0,
                    length: first,
                }),
            })
        }),
    );

    let mut d: isize = 0;
    let end_k = 'outer: loop {
        d += 1;
        if !deadline.is_valid() {
            return DiffAlgorithmResult::trivial_timed_out(seq_x.len(), seq_y.len());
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
                let prev = paths.get(k - 1);
                paths.set(k, Some(Rc::new(SnakePath { prev, snake: None })));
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
            let last_path = if x == top {
                paths.get(k + 1)
            } else {
                paths.get(k - 1)
            };
            let path = if new_max_x == x {
                last_path
            } else {
                Some(Rc::new(SnakePath {
                    prev: last_path,
                    snake: Some(Snake {
                        x,
                        y,
                        length: new_max_x - x,
                    }),
                }))
            };
            paths.set(k, path);
            if let Some(vk) = v.get(k)
                && vk == n
                && vk - k == m
            {
                break 'outer k;
            }
            k += 2;
        }
    };

    let path = paths.get(end_k);
    // 経路の表を先に捨て、終点から届く段だけを残す。
    drop(paths);
    backtrack(path.as_deref(), seq_x.len(), seq_y.len())
}

/// 終点の経路を後ろからたどり、一致した区間の間を差分にする。
fn backtrack(mut path: Option<&SnakePath>, len_x: usize, len_y: usize) -> DiffAlgorithmResult {
    let mut result = Vec::new();
    let mut last_aligning_pos1 = js::signed(len_x);
    let mut last_aligning_pos2 = js::signed(len_y);
    loop {
        if path.is_some_and(|node| node.snake.is_none()) {
            // Monaco では `NaN` の範囲を出してしまう場合。フィクスチャ（`NaN` の段を作る入力を含む）と
            // ランダムな入力の突き合わせでは、`NaN` の段が終点の経路に残ることはなかった。
            // 残ったときは、壊れた範囲を出さずに範囲全体を 1 つの変更にする。
            return DiffAlgorithmResult::trivial(len_x, len_y);
        }
        let snake = path.and_then(|node| node.snake);
        let (end_x, end_y) = snake.map_or((0, 0), |s| (s.x + s.length, s.y + s.length));
        if end_x != last_aligning_pos1 || end_y != last_aligning_pos2 {
            result.push(SequenceDiff::new(
                OffsetRange::new(end_x, last_aligning_pos1),
                OffsetRange::new(end_y, last_aligning_pos2),
            ));
        }
        let (Some(node), Some(snake)) = (path, snake) else {
            break;
        };
        last_aligning_pos1 = snake.x;
        last_aligning_pos2 = snake.y;
        path = node.prev.as_deref();
    }
    result.reverse();
    DiffAlgorithmResult {
        diffs: result,
        hit_timeout: false,
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::{Snake, SnakePath};

    /// 100 万段の経路を捨ててもスタックがあふれない（既定の `Drop` なら再帰であふれる）。
    /// テストのスレッドのスタック（既定 2 MiB）より小さい 256 KiB のスレッドで確かめる。
    #[test]
    fn dropping_a_million_step_path_does_not_overflow_the_stack() {
        let handle = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                let mut path: Option<Rc<SnakePath>> = None;
                for i in 0..1_000_000 {
                    path = Some(Rc::new(SnakePath {
                        prev: path,
                        snake: Some(Snake {
                            x: i,
                            y: i,
                            length: 1,
                        }),
                    }));
                }
                // 途中の段をほかの経路と共有していても、最後まで外せる。
                let shared = path.as_ref().and_then(|p| p.prev.clone());
                drop(path);
                drop(shared);
            })
            .expect("スレッドを作れない");
        handle.join().expect("経路を捨てるスレッドが異常終了した");
    }
}
