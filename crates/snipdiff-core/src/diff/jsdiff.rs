// 移植元: jsdiff（npm の diff）8.0.2 の
//   libesm/diff/base.js（Diff の diff・diffWithOptionsObj・addToPath・extractCommon・buildValues）
//   libesm/diff/character.js（diffChars）
//
// BSD 3-Clause License
//
// Copyright (c) 2009-2015, Kevin Decker <kpdecker@gmail.com>
// All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
// 1. Redistributions of source code must retain the above copyright notice, this
//    list of conditions and the following disclaimer.
//
// 2. Redistributions in binary form must reproduce the above copyright notice,
//    this list of conditions and the following disclaimer in the documentation
//    and/or other materials provided with the distribution.
//
// 3. Neither the name of the copyright holder nor the names of its
//    contributors may be used to endorse or promote products derived from
//    this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
// DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
// FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
// DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
// SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
// CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
// OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

//! 文字の差分。jsdiff 8.0.2 の `diffChars`（Compact の文字範囲に使う。設計書 3 章）。
//!
//! - 文字は `Array.from` と同じくコードポイントで分ける（孤立サロゲートは 1 文字）。部品の長さは UTF-16 の
//!   単位で返す（現行の Compact は `part.value.length` で位置を進めるため）。
//! - 部品（jsdiff の component）のつながりは、持ち分を数える表（`path_pool.rs`）に置く。jsdiff は 1 歩ごとに
//!   部品を作って GC に任せ、maxEditLength 4,096 では 1 回で最大で約 1,700 万個になりうるため。`Rc` で
//!   持たないのは、長いつながりを手放すときにスタックがあふれ、取り消しも遅れるため（設計書 3 章）。
//! - 打ち切りには jsdiff の `timeout`（1 回ごとの期限）を使わず、呼ぶ側と共有する判定（`Budget`）を、
//!   jsdiff が期限を見るのと同じ場所（編集距離を 1 つ進める前）で見る。
//! - 非同期の版（`callback`）と、`oneChangePerToken`・`ignoreCase`・`comparator`・`useLongestToken` は、
//!   現行が `diffChars` を引数なしで呼ぶので移植しない。

use super::compact::Budget;
use super::js;
use super::path_pool::PathTable;

/// 部品の種類。jsdiff の change object の `added`・`removed`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PartKind {
    /// 両方にある（`added` も `removed` も偽）。
    Common,
    /// 変更後にだけある（`added`）。
    Added,
    /// 元にだけある（`removed`）。
    Removed,
}

/// 差分の部品。jsdiff の change object のうち、Compact が使う種類と `value.length`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Part {
    pub(super) kind: PartKind,
    /// 部品の文字列の長さ（UTF-16 の単位）。
    pub(super) units: usize,
}

/// `diff_chars` の結果。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// 差分の部品（jsdiff の戻り値）。
    Parts(Vec<Part>),
    /// 編集距離が `max_edit_length` を超えた（jsdiff は `undefined` を返す）。
    TooLong,
    /// 判定（作業量・壁時計・取り消し）で止めた。部品の表や数が `u32` に収まらないときもここに入れる。
    Stopped,
}

/// 文字（jsdiff の token）。コードポイントか、孤立サロゲートのコードユニット。
///
/// 孤立サロゲート（0xD800〜0xDFFF）はどのコードポイントとも重ならないので、等しさは JS の文字列の比較と同じになる。
type Token = u32;

/// `Array.from(text)` と同じ分け方。
fn tokenize(text: &[u16]) -> Vec<Token> {
    char::decode_utf16(text.iter().copied())
        .map(|unit| unit.map_or_else(|lone| u32::from(lone.unpaired_surrogate()), u32::from))
        .collect()
}

/// 文字の UTF-16 の長さ。
const fn units(token: Token) -> usize {
    if token > 0xFFFF { 2 } else { 1 }
}

/// jsdiff の部品（component）。`count` は文字の数。
///
/// 経路の表の 1 段を 16 バイトに収める（maxEditLength 4,096 では 1 回で数百万段が生きうる）。
#[derive(Clone, Copy, Debug)]
struct Component {
    count: u32,
    kind: PartKind,
}

type Components = PathTable<Component>;

const _: () = assert!(
    Components::NODE_SIZE == 16,
    "部品の 1 段は 16 バイト（数百万段が生きうる）"
);

/// 対角線ごとの `bestPath[k]` の `oldPos`。`None` は jsdiff で `bestPath[k]` が `undefined` のとき。
///
/// 部品のつながりは表（`Components`）の同じ対角線に置く。`oldPos` は部品でなく経路ごとの値なので、
/// 表の段には入れない。
struct OldPositions {
    /// 空の枠は `EMPTY`。`Option<isize>` の半分の大きさにして、探索の間にキャッシュに収める。
    values: Vec<isize>,
    /// 対角線 0 の添字。
    origin: isize,
}

impl OldPositions {
    /// `oldPos` は -1 以上なので、どの値とも重ならない。
    const EMPTY: isize = isize::MIN;

    /// 編集距離 `max_edit_length` までで読み書きする対角線（`-d - 1..=d + 1`）を持つ。
    fn new(max_edit_length: isize) -> Self {
        let origin = max_edit_length + 2;
        Self {
            values: vec![Self::EMPTY; (2 * origin + 1).cast_unsigned()],
            origin,
        }
    }

    fn get(&self, k: isize) -> Option<isize> {
        let i = usize::try_from(k + self.origin).ok()?;
        self.values
            .get(i)
            .copied()
            .filter(|&old_pos| old_pos != Self::EMPTY)
    }

    fn set(&mut self, k: isize, old_pos: Option<isize>) {
        if let Some(slot) = usize::try_from(k + self.origin)
            .ok()
            .and_then(|i| self.values.get_mut(i))
        {
            *slot = old_pos.unwrap_or(Self::EMPTY);
        }
    }
}

/// 2 つの文字列の文字の差分を求める。jsdiff の `diffChars(old, new, { maxEditLength })`。
///
/// `max_edit_length` を超えたら `TooLong`、`budget` が止めたら `Stopped` を返す。`budget` には、編集距離の
/// 探索で見た対角線の数と、一致を伸ばした文字の数を足す（文字に分ける分は呼ぶ側が足す）。
pub(super) fn diff_chars(
    old: &[u16],
    new: &[u16],
    max_edit_length: usize,
    budget: &mut Budget<'_>,
) -> Outcome {
    let old = tokenize(old);
    let new = tokenize(new);
    // 編集距離（削除と追加の数）は長さの差を下回らないので、差が上限を超えたら探索しても届かない。jsdiff は
    // 上限まで探索してから undefined を返すが、結果は同じなので、ほかの文字の変更のために作業量を残す。
    if old.len().abs_diff(new.len()) > max_edit_length {
        return Outcome::TooLong;
    }
    let max_edit_length = js::signed(max_edit_length.min(old.len() + new.len()));
    let mut search = Search {
        old: &old,
        new: &new,
        old_len: js::signed(old.len()),
        new_len: js::signed(new.len()),
        paths: Components::new(),
        old_pos: OldPositions::new(max_edit_length),
    };
    search
        .run(max_edit_length, budget)
        .unwrap_or(Outcome::Stopped)
}

struct Search<'t> {
    old: &'t [Token],
    new: &'t [Token],
    old_len: isize,
    new_len: isize,
    /// jsdiff の `bestPath[k].lastComponent` から前へのつながり。
    paths: Components,
    /// jsdiff の `bestPath[k].oldPos`。
    old_pos: OldPositions,
}

/// 見る対角線の範囲。jsdiff の `minDiagonalToConsider`・`maxDiagonalToConsider`（初期値は ±Infinity）。
///
/// ある対角線で右端に着いたら、それより右の対角線は見なくてよい。下端に着いたら左も同じ（移植元のコメント）。
struct Diagonals {
    min: isize,
    max: isize,
}

/// 編集距離 1 つ分を見た結果。
enum Step {
    /// 対角線 `k` で両方の列の端に着いた。
    Reached(isize),
    /// まだ着かない。
    Continue,
}

impl Search<'_> {
    /// `None` は部品の表や数が `u32` に収まらないとき。
    fn run(&mut self, max_edit_length: isize, budget: &mut Budget<'_>) -> Option<Outcome> {
        // 編集距離 0 の経路（先頭の一致）から始める。
        self.old_pos.set(0, Some(-1));
        let (new_pos, common) = self.extract_common(0)?;
        budget.spend(common);
        if self.old_pos.get(0)? + 1 >= self.old_len && new_pos + 1 >= self.new_len {
            // 区切りと比較の上で同じ（移植元のコメント）。
            return Some(Outcome::Parts(self.build_values(0)));
        }
        let mut diagonals = Diagonals {
            min: isize::MIN,
            max: isize::MAX,
        };
        let mut edit_length = 1;
        loop {
            if edit_length > max_edit_length {
                return Some(Outcome::TooLong);
            }
            if !budget.is_valid() {
                return Some(Outcome::Stopped);
            }
            if let Step::Reached(k) = self.exec_edit_length(edit_length, &mut diagonals, budget)? {
                return Some(Outcome::Parts(self.build_values(k)));
            }
            edit_length += 1;
        }
    }

    /// 編集距離 `d` の経路をすべて見る。jsdiff の `execEditLength`。`None` は `run` と同じ。
    fn exec_edit_length(
        &mut self,
        d: isize,
        diagonals: &mut Diagonals,
        budget: &mut Budget<'_>,
    ) -> Option<Step> {
        let mut steps: u64 = 0;
        let mut k = diagonals.min.max(-d);
        // 上限は途中で狭まるので、対角線ごとに読み直す（移植元の for の条件と同じ）。
        let step = loop {
            if k > diagonals.max.min(d) {
                break Step::Continue;
            }
            steps += 1;
            // 追加した後の newPos が列の中なら追加でき、元の列が残っていれば削除できる。
            let can_add = self
                .old_pos
                .get(k + 1)
                .filter(|&old_pos| (0..self.new_len).contains(&(old_pos - k)));
            let can_remove = self
                .old_pos
                .get(k - 1)
                .filter(|&old_pos| old_pos + 1 < self.old_len);
            // 元の列の上で原点から最も遠く、端を越えない経路から伸ばす（移植元のコメント）。
            let (from, kind, old_pos) = match (can_add, can_remove) {
                (None, None) => {
                    // この経路は行き止まりなので刈る（移植元のコメント）。
                    self.clear(k - 1);
                    self.clear(k);
                    k += 2;
                    continue;
                }
                (Some(add), Some(remove)) if remove < add => (k + 1, PartKind::Added, add),
                (Some(add), None) => (k + 1, PartKind::Added, add),
                (_, Some(remove)) => (k - 1, PartKind::Removed, remove + 1),
            };
            self.add_to_path(k, from, kind, old_pos)?;
            // jsdiff は読んだ直後に `bestPath[k - 1]` を空にする（ほかの対角線はもう読まないため）。
            // 表では k の経路を作ってから空にする。先に空にすると、k の経路がつなぐ部品を手放してしまう。
            self.clear(k - 1);
            let (new_pos, common) = self.extract_common(k)?;
            steps += common;
            let old_pos = self.old_pos.get(k)?;
            if old_pos + 1 >= self.old_len && new_pos + 1 >= self.new_len {
                // 両方の列の端に着いた（移植元のコメント）。
                break Step::Reached(k);
            }
            if old_pos + 1 >= self.old_len {
                diagonals.max = diagonals.max.min(k - 1);
            }
            if new_pos + 1 >= self.new_len {
                diagonals.min = diagonals.min.max(k + 1);
            }
            k += 2;
        };
        budget.spend(steps);
        Some(step)
    }

    /// 対角線 `from` の経路に 1 文字の部品を足した経路を `k` に置く。jsdiff の `addToPath`。
    /// 最後の部品が同じ種類なら、数を 1 つ増やした部品に置き換える（最後の部品は共有されうるので書き換えない）。
    fn add_to_path(&mut self, k: isize, from: isize, kind: PartKind, old_pos: isize) -> Option<()> {
        match self.paths.head(from).copied() {
            Some(last) if last.kind == kind => {
                let count = last.count.checked_add(1)?;
                self.paths
                    .replace_head(k, from, Component { count, kind })
                    .ok()?;
            }
            _ => self
                .paths
                .extend(k, Some(from), Component { count: 1, kind })
                .ok()?,
        }
        self.old_pos.set(k, Some(old_pos));
        Some(())
    }

    /// 対角線 `k` の経路の先で一致が続くだけ進め、一致の部品を足す。jsdiff の `extractCommon`。
    /// 進めた後の `newPos` と、一致した文字の数を返す。
    fn extract_common(&mut self, k: isize) -> Option<(isize, u64)> {
        let start = self.old_pos.get(k)?;
        let new_start = start - k;
        // 位置は -1 以上なので、次の文字の添字は 0 以上。
        let old_rest = self
            .old
            .get((start + 1).cast_unsigned()..)
            .unwrap_or_default();
        let new_rest = self
            .new
            .get((new_start + 1).cast_unsigned()..)
            .unwrap_or_default();
        let common = old_rest
            .iter()
            .zip(new_rest)
            .take_while(|(a, b)| a == b)
            .count();
        if common > 0 {
            let count = u32::try_from(common).ok()?;
            self.paths
                .extend(
                    k,
                    Some(k),
                    Component {
                        count,
                        kind: PartKind::Common,
                    },
                )
                .ok()?;
        }
        let common = js::signed(common);
        self.old_pos.set(k, Some(start + common));
        Some((new_start + common, u64::try_from(common).ok()?))
    }

    fn clear(&mut self, k: isize) {
        self.paths.clear(k);
        self.old_pos.set(k, None);
    }

    /// 対角線 `k` の経路の部品を先頭から並べ、それぞれの文字列の長さを求める。jsdiff の `buildValues`。
    fn build_values(&self, k: isize) -> Vec<Part> {
        let mut components: Vec<Component> = self.paths.walk(k).copied().collect();
        components.reverse();
        let (mut old_pos, mut new_pos) = (0, 0);
        components
            .into_iter()
            .map(|component| {
                let count = component.count as usize;
                let tokens = match component.kind {
                    PartKind::Removed => {
                        old_pos += count;
                        self.old.get(old_pos - count..old_pos)
                    }
                    PartKind::Added => {
                        new_pos += count;
                        self.new.get(new_pos - count..new_pos)
                    }
                    PartKind::Common => {
                        old_pos += count;
                        new_pos += count;
                        self.new.get(new_pos - count..new_pos)
                    }
                };
                Part {
                    kind: component.kind,
                    units: tokens.unwrap_or_default().iter().map(|&t| units(t)).sum(),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Components, Outcome, Part, PartKind, Search, diff_chars, tokenize};
    use crate::diff::InfiniteTimeout;
    use crate::diff::compact::Budget;
    use crate::diff::js;
    use crate::diff::timeout::SystemClock;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn unlimited_diff(old: &str, new: &str) -> Vec<Part> {
        let clock = SystemClock::new();
        let mut budget = Budget::new(u64::MAX, 0, &InfiniteTimeout, &clock);
        match diff_chars(&utf16(old), &utf16(new), usize::MAX, &mut budget) {
            Outcome::Parts(parts) => parts,
            other => panic!("上限なしで止まった: {other:?}"),
        }
    }

    fn part(kind: PartKind, units: usize) -> Part {
        Part { kind, units }
    }

    /// jsdiff の出力（`diffChars` の値）と同じ並び。削除は追加より前に来る。
    #[test]
    fn matches_known_jsdiff_outputs() {
        use PartKind::{Added, Common, Removed};
        assert_eq!(
            unlimited_diff("abc", "abd"),
            vec![part(Common, 2), part(Removed, 1), part(Added, 1)],
            "末尾の置換"
        );
        assert_eq!(unlimited_diff("", ""), vec![], "両方が空");
        assert_eq!(unlimited_diff("same", "same"), vec![part(Common, 4)]);
        assert_eq!(unlimited_diff("", "xyz"), vec![part(Added, 3)]);
        assert_eq!(unlimited_diff("xyz", ""), vec![part(Removed, 3)]);
        // 絵文字は 1 文字（UTF-16 では 2 単位）で、上位サロゲートが同じでも分けない。
        assert_eq!(
            unlimited_diff("a\u{1F600}b", "a\u{1F601}b"),
            vec![
                part(Common, 1),
                part(Removed, 2),
                part(Added, 2),
                part(Common, 1)
            ],
        );
    }

    /// 分け方は `Array.from` と同じ: サロゲートペアは 1 文字、孤立サロゲートも 1 文字。
    #[test]
    fn tokenizes_like_array_from() {
        let text = [0x61, 0xD83D, 0xDE00, 0xD800, 0x62, 0xDC00];
        assert_eq!(
            tokenize(&text),
            vec![0x61, 0x1F600, 0xD800, 0x62, 0xDC00],
            "コードポイントに分け、孤立サロゲートはそのまま 1 文字にする"
        );
        // 孤立した上位サロゲートと、それで始まるペアは等しくない。
        assert_eq!(
            unlimited_diff_units(&[0xD83D, 0x78], &[0xD83D, 0xDE00, 0x78]),
            vec![
                part(PartKind::Removed, 1),
                part(PartKind::Added, 2),
                part(PartKind::Common, 1)
            ],
        );
    }

    fn unlimited_diff_units(old: &[u16], new: &[u16]) -> Vec<Part> {
        let clock = SystemClock::new();
        let mut budget = Budget::new(u64::MAX, 0, &InfiniteTimeout, &clock);
        match diff_chars(old, new, usize::MAX, &mut budget) {
            Outcome::Parts(parts) => parts,
            other => panic!("上限なしで止まった: {other:?}"),
        }
    }

    /// 編集距離が `max_edit_length` を超えると `TooLong` で、ちょうどなら結果を返す。
    #[test]
    fn max_edit_length_is_inclusive() {
        let clock = SystemClock::new();
        let (old, new) = (utf16("abcd"), utf16("wxyz"));
        // 4 文字を消して 4 文字を足すので、編集距離は 8。
        let mut budget = Budget::new(u64::MAX, 0, &InfiniteTimeout, &clock);
        assert_eq!(
            diff_chars(&old, &new, 7, &mut budget),
            Outcome::TooLong,
            "7 では足りない"
        );
        let mut budget = Budget::new(u64::MAX, 0, &InfiniteTimeout, &clock);
        assert_eq!(
            diff_chars(&old, &new, 8, &mut budget),
            Outcome::Parts(vec![part(PartKind::Removed, 4), part(PartKind::Added, 4)]),
        );
    }

    /// 長さの差が `max_edit_length` を超えたら、探索せずに（作業量を使わずに）`TooLong` を返す。
    #[test]
    fn length_difference_over_the_limit_needs_no_search() {
        let clock = SystemClock::new();
        let (old, new) = (utf16("ab"), utf16("abcdefg"));
        let mut budget = Budget::new(u64::MAX, 0, &InfiniteTimeout, &clock);
        assert_eq!(diff_chars(&old, &new, 4, &mut budget), Outcome::TooLong);
        assert_eq!(budget.work(), 0, "探索した");
        // 差がちょうど上限なら、探索して結果を返す。
        let mut budget = Budget::new(u64::MAX, 0, &InfiniteTimeout, &clock);
        assert_eq!(
            diff_chars(&old, &new, 5, &mut budget),
            Outcome::Parts(vec![part(PartKind::Common, 2), part(PartKind::Added, 5)]),
        );
    }

    /// xorshift32 の乱数で、`alphabet` 種類の文字の文字列を作る。
    fn random_text(state: &mut u32, len: usize, alphabet: u32) -> Vec<u16> {
        Vec::from_fn(len, |_| {
            *state ^= *state << 13;
            *state ^= *state >> 17;
            *state ^= *state << 5;
            u16::try_from(0x61 + *state % alphabet).unwrap_or(0x61)
        })
    }

    /// 探索の途中の部品は、届かなくなったらその場で使い回す。表の段の数（生きている段の数の最大）は、
    /// 作った部品の数（作業量と同じ程度。対角線を 1 つ見るたびに 1〜2 個作る）よりずっと小さく、終わった後に
    /// 枠を手放すと生きている段は 0 に戻る（手放し忘れがない）。
    #[test]
    fn components_are_reused_while_searching() {
        let mut state = 7_u32;
        let old = tokenize(&random_text(&mut state, 3000, 4));
        let new = tokenize(&random_text(&mut state, 3000, 4));
        let max_edit_length = 600;
        let mut search = Search {
            old: &old,
            new: &new,
            old_len: js::signed(old.len()),
            new_len: js::signed(new.len()),
            paths: Components::new(),
            old_pos: super::OldPositions::new(max_edit_length),
        };
        let clock = SystemClock::new();
        let mut budget = Budget::new(u64::MAX, 0, &InfiniteTimeout, &clock);
        let outcome = search.run(max_edit_length, &mut budget);
        assert_eq!(
            outcome,
            Some(Outcome::TooLong),
            "乱数の文字列の編集距離は 600 を超える"
        );
        let work = budget.work();
        let allocated = search.paths.allocated();
        assert!(
            allocated * 10 < usize::try_from(work).unwrap_or(usize::MAX),
            "段の数 {allocated} が、作業量 {work} に比べて多すぎる（使い回していない）"
        );
        search.paths.assert_consistent();
        search.paths.release_all();
        assert_eq!(search.paths.live(), 0, "手放し忘れた部品がある");
    }

    /// 大きな入力でも再帰しないので、小さいスタックで最後まで動き、表を捨てられる。
    #[test]
    fn large_inputs_run_on_a_small_stack() {
        let handle = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                let mut state = 11_u32;
                let old = random_text(&mut state, 200_000, 3);
                let new = random_text(&mut state, 200_000, 3);
                let clock = SystemClock::new();
                let mut budget = Budget::new(u64::MAX, 0, &InfiniteTimeout, &clock);
                diff_chars(&old, &new, 1500, &mut budget)
            })
            .expect("スレッドを作れない");
        let outcome = handle.join().expect("差分のスレッドが異常終了した");
        assert_eq!(
            outcome,
            Outcome::TooLong,
            "乱数の文字列は 1,500 では届かない"
        );
    }
}
