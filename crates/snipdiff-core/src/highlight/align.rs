//! 左右の入力で、同じ内容の行が続く範囲を求める。片側の解析の結果を、もう片側で使い回すため。
//!
//! 差分の計算（Monaco の移植）は使わない。文字の単位まで比べるうえ、全面置換では時間の上限まで回り、
//! ハイライトの解析より先に終わる保証がないため。ここでは前後の一致する行を除いた残りで、左右に
//! 1 回ずつしか出ない行を目印にし（patience diff と同じ考え方）、目印の前後へ一致を広げる。
//! 最小の差分にはならないが、時間とメモリは行数にほぼ比例し、ふつうの編集では一致する行をほぼ拾える。
//! 拾い損ねた行は、使い回さずに解析するだけなので、結果の正しさには関わらない。

use std::collections::HashMap;
use std::collections::hash_map::Entry;

/// 左右で同じ内容の行が続く範囲。行は 0 始まりで、`start` は左右の開始行（添字は `Side` の順）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Run {
    pub(super) start: [u32; 2],
    pub(super) len: u32,
}

impl Run {
    pub(super) const fn end(self, slot: usize) -> u32 {
        self.start[slot] + self.len
    }
}

/// 左右の行の列（改行を含まない）から、同じ内容の行が続く範囲を、両側とも昇順に並べて返す。
pub(super) fn matching_runs(original: &[&[u16]], modified: &[&[u16]]) -> Vec<Run> {
    let lines = [original, modified];
    let mut runs = Vec::new();
    let prefix = common_prefix(original, modified);
    let suffix = common_prefix(
        original[prefix..].iter().rev(),
        modified[prefix..].iter().rev(),
    );
    push(&mut runs, [0, 0], to_u32(prefix));
    let end = [original.len() - suffix, modified.len() - suffix];

    for anchor in anchors(&original[prefix..end[0]], &modified[prefix..end[1]]) {
        let mut start = anchor.map(|line| line + prefix);
        if runs.last().is_some_and(|run: &Run| {
            start[0] < run.end(0) as usize || start[1] < run.end(1) as usize
        }) {
            // 前の目印から広げた範囲に入っている。
            continue;
        }
        let floor = runs.last().map_or([0, 0], |run| [run.end(0), run.end(1)]);
        while start[0] > floor[0] as usize
            && start[1] > floor[1] as usize
            && lines[0][start[0] - 1] == lines[1][start[1] - 1]
        {
            start = start.map(|line| line - 1);
        }
        let len = common_prefix(&original[start[0]..end[0]], &modified[start[1]..end[1]]);
        push(&mut runs, start.map(to_u32), to_u32(len));
    }
    push(&mut runs, end.map(to_u32), to_u32(suffix));
    runs
}

/// 両側に 1 回ずつしか出ない行の位置の組のうち、両側とも昇順になる最も長い並び。
fn anchors(original: &[&[u16]], modified: &[&[u16]]) -> Vec<[usize; 2]> {
    // 行 → (左の出現数, 右の出現数, 左の位置, 右の位置)
    let mut seen: HashMap<&[u16], (u32, u32, usize, usize)> = HashMap::new();
    for (at, &line) in original.iter().enumerate() {
        let entry = seen.entry(line).or_insert((0, 0, at, 0));
        entry.0 += 1;
    }
    for (at, &line) in modified.iter().enumerate() {
        if let Entry::Occupied(mut entry) = seen.entry(line) {
            let entry = entry.get_mut();
            entry.1 += 1;
            entry.3 = at;
        }
    }
    // HashMap を走査する順は決まらないが、残る組は右の位置がすべて違う（右に 1 回だけ出る行）ので、
    // 右の位置で並べ直せば順は決まる。
    let mut pairs: Vec<[usize; 2]> = seen
        .into_values()
        .filter(|&(left, right, ..)| left == 1 && right == 1)
        .map(|(_, _, left, right)| [left, right])
        .collect();
    pairs.sort_unstable_by_key(|pair| pair[1]);
    longest_increasing(&pairs)
}

/// 右の位置の昇順に並んだ組から、左の位置も昇順になる最も長い部分列（patience sorting）。
fn longest_increasing(pairs: &[[usize; 2]]) -> Vec<[usize; 2]> {
    // piles[k] は、長さ k + 1 の部分列の末尾にできる組のうち、左の位置が最も小さいものの添字。
    let mut piles: Vec<usize> = Vec::new();
    let mut previous = vec![None; pairs.len()];
    for (at, pair) in pairs.iter().enumerate() {
        let pile = piles.partition_point(|&top| pairs[top][0] < pair[0]);
        previous[at] = pile.checked_sub(1).map(|below| piles[below]);
        if pile == piles.len() {
            piles.push(at);
        } else {
            piles[pile] = at;
        }
    }
    let mut chain = Vec::with_capacity(piles.len());
    let mut at = piles.last().copied();
    while let Some(index) = at {
        chain.push(pairs[index]);
        at = previous[index];
    }
    chain.reverse();
    chain
}

fn common_prefix<'a>(
    original: impl IntoIterator<Item = &'a &'a [u16]>,
    modified: impl IntoIterator<Item = &'a &'a [u16]>,
) -> usize {
    original
        .into_iter()
        .zip(modified)
        .take_while(|(left, right)| left == right)
        .count()
}

/// 空でない範囲を足す。直前の範囲に左右とも続いていれば、つなげる。
fn push(runs: &mut Vec<Run>, start: [u32; 2], len: u32) {
    if len == 0 {
        return;
    }
    match runs.last_mut() {
        Some(last) if last.end(0) == start[0] && last.end(1) == start[1] => last.len += len,
        _ => runs.push(Run { start, len }),
    }
}

/// 行の数と位置は、行の索引（`LineIndex`）と同じく `u32` に収まる。
fn to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Run, matching_runs};

    fn runs(original: &str, modified: &str) -> Vec<(u32, u32, u32)> {
        let original: Vec<Vec<u16>> = original
            .split('\n')
            .map(|line| line.encode_utf16().collect())
            .collect();
        let modified: Vec<Vec<u16>> = modified
            .split('\n')
            .map(|line| line.encode_utf16().collect())
            .collect();
        let original: Vec<&[u16]> = original.iter().map(Vec::as_slice).collect();
        let modified: Vec<&[u16]> = modified.iter().map(Vec::as_slice).collect();
        matching_runs(&original, &modified)
            .into_iter()
            .map(|Run { start, len }| (start[0], start[1], len))
            .collect()
    }

    #[test]
    fn 同じ内容は全体が_1_つの範囲になる() {
        assert_eq!(runs("a\nb\nc", "a\nb\nc"), [(0, 0, 3)]);
    }

    #[test]
    fn 書き換えた行の前後が範囲になる() {
        assert_eq!(runs("a\nb\nc\nd", "a\nB\nc\nd"), [(0, 0, 1), (2, 2, 2)]);
    }

    #[test]
    fn 挿入と削除で行がずれても対応を拾う() {
        assert_eq!(
            runs("a\nb\nc\nd\ne", "a\nX\nY\nb\nc\ne"),
            [(0, 0, 1), (1, 3, 2), (4, 5, 1)]
        );
    }

    #[test]
    fn 何度も出る行は目印にせず_目印から広げた範囲で拾う() {
        // `}` と空の行は何度も出るので目印にならないが、目印 `f()` の前後に広げて拾う。
        assert_eq!(
            runs("x\n}\n\nf()\n}\n\ny", "X\n}\n\nf()\n}\n\nY"),
            [(1, 1, 5)]
        );
    }

    #[test]
    fn 入れ替えた塊は片方だけを拾う() {
        let found = runs("p\nq\nr\ns", "r\ns\np\nq");
        assert_eq!(found.iter().map(|run| run.2).sum::<u32>(), 2);
        assert!(
            found
                .array_windows::<2>()
                .all(|[before, after]| before.0 < after.0 && before.1 < after.1)
        );
    }

    #[test]
    fn 一致する行がなければ空() {
        assert_eq!(runs("a\nb", "c\nd"), []);
    }
}
