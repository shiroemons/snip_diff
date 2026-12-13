//! 対角線ごとの経路の表。Myers（Monaco の `FastArrayNegativeIndices` に置く `SnakePath`）と、
//! jsdiff の `bestPath` の部品のつながり（`lastComponent` から `previousComponent` へ。jsdiff.rs）が使う。
//! jsdiff の `oldPos` は経路でなく枠ごとの値なので、表には置かず jsdiff.rs の側で持つ。
//!
//! 経路は前の段へつながる一方向のリストで、ほかの対角線の経路と前の部分を共有する。JS では届かなくなった
//! 段を GC が後で片付けるが、Rust で `Rc` にすると、計算を止めるときに生きている段を 1 つずつ解放する
//! ことになる。2 万行の全面置換では生きている段が約 80 万になり、取り消してから戻るまでに約 70ms
//! かかった（予算は 10ms。設計書 16 章）。
//!
//! そこで段を 1 本の `Vec` に置き、持ち分の数を自分で数える。
//! - 届かなくなった段は、その場で空きの一覧に戻して使い回す。メモリは生きている段の数で決まり、
//!   計算の間に膨らまない（段を消さない arena にしない理由。設計書 3 章）。
//! - 計算の終わりには持ち分を手放さず、表ごと捨てる。段も持ち分も drop の処理を持たないので、
//!   `Vec` の解放だけで済む。
//!
//! 持ち分の数を間違えると、使っている段が使い回されて、差分が黙って壊れる。そこで持ち分を数える処理は
//! このモジュールの中に閉じ込め、外には対角線を指す操作（`share`・`extend`・`replace_head`・`clear`・
//! `head`・`walk`）だけを出す。

use std::num::NonZeroU32;

/// 段を指す持ち分。`Clone` も `Copy` も付けないので、数えずに複製することも、手放した後に使うことも
/// できない。drop の処理も持たない（表を捨てるときに、段ごとの処理を走らせないため）。
#[derive(Debug)]
struct PathRef(NonZeroU32);

impl PathRef {
    const fn index(&self) -> usize {
        // 段の番号は 1 から始まる（`Option<PathRef>` を 4 バイトにするため）。
        (self.0.get() - 1) as usize
    }
}

#[derive(Debug)]
struct Node<T> {
    /// 前の段の持ち分。空きの一覧にある段では `None`。
    prev: Option<PathRef>,
    /// この段を指す持ち分の数（表の枠と、後ろの段の `prev`）。0 の段は空きの一覧にある。
    refs: u32,
    value: T,
}

/// 段の数が `u32` に収まらない（約 40 億段。実際には起きない）。
#[derive(Debug)]
pub(super) struct Full;

/// 対角線ごとの経路の表。Monaco の `FastArrayNegativeIndices` と同じく、負の添字も持て、どの添字にも
/// 書け、まだ書いていない添字は空（JS の `undefined`）を返す。
#[derive(Debug)]
pub(super) struct PathTable<T> {
    nodes: Vec<Node<T>>,
    /// 持ち分が 0 になった段。新しい段はここから使い回す。
    free: Vec<PathRef>,
    positive: Vec<Option<PathRef>>,
    negative: Vec<Option<PathRef>>,
}

impl<T: Copy> PathTable<T> {
    /// 1 段の大きさ（バイト）。使う側で固定する。
    pub(super) const NODE_SIZE: usize = size_of::<Node<T>>();

    pub(super) const fn new() -> Self {
        const {
            assert!(
                !std::mem::needs_drop::<Node<T>>(),
                "段に drop の処理があると、表を捨てるときに段ごとの処理が走る"
            );
        }
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            positive: Vec::new(),
            negative: Vec::new(),
        }
    }

    /// 対角線 `from` の経路を、`k` にも置く（Monaco の `paths.set(k, paths.get(from))`）。
    pub(super) fn share(&mut self, k: isize, from: isize) {
        let path = self.retain(from);
        self.set(k, path);
    }

    /// 対角線 `from` の経路（`None` なら空の経路）の先に段を足して、`k` に置く。
    ///
    /// `Err` のときは `from` の経路の持ち分が 1 つ多いまま残るが、呼ぶ側は計算をやめて表ごと捨てる。
    pub(super) fn extend(&mut self, k: isize, from: Option<isize>, value: T) -> Result<(), Full> {
        let prev = from.and_then(|from| self.retain(from));
        let path = self.push(prev, value)?;
        self.set(k, Some(path));
        Ok(())
    }

    /// 対角線 `from` の経路の先頭の段だけを `value` の段に替えた経路を、`k` に置く。新しい段は `from` の
    /// 先頭の段の前の段につなぎ、`from` の経路は変えない（jsdiff の `addToPath` が、最後の部品と同じ種類の
    /// 部品を数を 1 つ増やして作り直すとき。最後の部品はほかの対角線と共有していることがあるので、書き換えない）。
    /// `from` の経路が空なら、空の経路の先に足す。
    ///
    /// `Err` のときの扱いは `extend` と同じ。
    pub(super) fn replace_head(&mut self, k: isize, from: isize, value: T) -> Result<(), Full> {
        let prev = self
            .slot(from)
            .and_then(|head| self.nodes[head.index()].prev.as_ref())
            .map(|prev| prev.0);
        let prev = prev.map(|id| self.retain_id(id));
        let path = self.push(prev, value)?;
        self.set(k, Some(path));
        Ok(())
    }

    /// 対角線 `k` の枠を空にする（jsdiff が `bestPath[k]` に `undefined` を入れるとき）。
    pub(super) fn clear(&mut self, k: isize) {
        let (slots, i) = if k < 0 {
            (&mut self.negative, k.unsigned_abs() - 1)
        } else {
            (&mut self.positive, k.unsigned_abs())
        };
        if let Some(old) = slots.get_mut(i).and_then(Option::take) {
            self.release(old);
        }
    }

    /// 対角線 `k` の経路の先頭の段の値。空の経路なら `None`。
    pub(super) fn head(&self, k: isize) -> Option<&T> {
        self.walk(k).next()
    }

    /// 対角線 `k` の経路の値を、終点から前へ順に返す。
    pub(super) fn walk(&self, k: isize) -> impl Iterator<Item = &T> {
        let mut next = self.slot(k);
        std::iter::from_fn(move || {
            let node = &self.nodes[next?.index()];
            next = node.prev.as_ref();
            Some(&node.value)
        })
    }

    fn slot(&self, k: isize) -> Option<&PathRef> {
        let (slots, i) = if k < 0 {
            (&self.negative, k.unsigned_abs() - 1)
        } else {
            (&self.positive, k.unsigned_abs())
        };
        slots.get(i)?.as_ref()
    }

    /// 対角線 `k` の経路の持ち分を 1 つ増やして返す。
    fn retain(&mut self, k: isize) -> Option<PathRef> {
        let id = self.slot(k)?.0;
        Some(self.retain_id(id))
    }

    /// 段 `id` の持ち分を 1 つ増やして返す。
    fn retain_id(&mut self, id: NonZeroU32) -> PathRef {
        let node = &mut self.nodes[PathRef(id).index()];
        node.refs = node.refs.strict_add(1);
        PathRef(id)
    }

    /// 段を足す。`prev` の持ち分は、そのまま新しい段に移る。
    fn push(&mut self, prev: Option<PathRef>, value: T) -> Result<PathRef, Full> {
        let node = Node {
            prev,
            refs: 1,
            value,
        };
        if let Some(path) = self.free.pop() {
            let slot = &mut self.nodes[path.index()];
            debug_assert!(
                slot.refs == 0 && slot.prev.is_none(),
                "空きの一覧の段は、持ち分も前の段も持たない"
            );
            *slot = node;
            return Ok(path);
        }
        let id = u32::try_from(self.nodes.len())
            .ok()
            .and_then(|len| NonZeroU32::MIN.checked_add(len))
            .ok_or(Full)?;
        self.nodes.push(node);
        Ok(PathRef(id))
    }

    /// 対角線 `k` の枠に書く。新しい値の持ち分を取ってから古い値を手放すので、同じ段を `k` と隣の枠で
    /// 共有していても、数え間違えない。
    fn set(&mut self, k: isize, path: Option<PathRef>) {
        let (slots, i) = if k < 0 {
            (&mut self.negative, k.unsigned_abs() - 1)
        } else {
            (&mut self.positive, k.unsigned_abs())
        };
        if i >= slots.len() {
            slots.resize_with(i + 1, || None);
        }
        let old = std::mem::replace(&mut slots[i], path);
        if let Some(old) = old {
            self.release(old);
        }
    }

    /// 持ち分を手放す。0 になった段は空きの一覧に戻し、前の段の持ち分も同じ手順で手放す（再帰しない）。
    fn release(&mut self, path: PathRef) {
        let mut next = Some(path);
        while let Some(path) = next {
            let node = &mut self.nodes[path.index()];
            // 0 の段を手放すのは数え間違い（二重の解放）。段が使い回されて差分が黙って壊れないよう、
            // release ビルドでも止める（panic は engine が JobPanic として届ける）。
            node.refs = node.refs.strict_sub(1);
            if node.refs > 0 {
                return;
            }
            next = node.prev.take();
            self.free.push(path);
        }
    }
}

#[cfg(test)]
impl<T: Copy> PathTable<T> {
    /// 生きている段の数。
    pub(super) const fn live(&self) -> usize {
        self.nodes.len() - self.free.len()
    }

    /// 表に置いた段の数。空きの段を先に使い回すので、生きている段の数の最大と同じ。
    pub(super) const fn allocated(&self) -> usize {
        self.nodes.len()
    }

    /// 持ち分の数が、枠と生きている段の `prev` から数え直した数と一致し、空きの一覧が持ち分 0 の段と
    /// 一致することを確かめる。全段を見るので重い（呼ぶ側で回数を絞る）。
    pub(super) fn assert_consistent(&self) {
        let mut counted = vec![0_u32; self.nodes.len()];
        let slots = self.positive.iter().chain(&self.negative).flatten();
        let prevs = self
            .nodes
            .iter()
            .filter(|node| node.refs > 0)
            .filter_map(|node| node.prev.as_ref());
        for path in slots.chain(prevs) {
            counted[path.index()] += 1;
        }
        for (i, (node, count)) in self.nodes.iter().zip(&counted).enumerate() {
            assert_eq!(node.refs, *count, "段 {i} の持ち分の数が合わない");
            assert!(
                node.refs > 0 || node.prev.is_none(),
                "空きの段 {i} が前の段を持っている"
            );
        }
        let mut listed = vec![false; self.nodes.len()];
        for path in &self.free {
            let i = path.index();
            assert_eq!(
                self.nodes[i].refs, 0,
                "空きの一覧に、生きている段 {i} がある"
            );
            assert!(!listed[i], "段 {i} が空きの一覧に 2 回ある");
            listed[i] = true;
        }
        let unused = self.nodes.iter().filter(|node| node.refs == 0).count();
        assert_eq!(unused, self.free.len(), "空きの一覧から漏れた段がある");
    }

    /// 枠の持ち分をすべて手放す。手放し忘れがなければ、生きている段は 0 になる。
    pub(super) fn release_all(&mut self) {
        let paths: Vec<PathRef> = self
            .positive
            .iter_mut()
            .chain(&mut self.negative)
            .filter_map(Option::take)
            .collect();
        for path in paths {
            self.release(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::PathTable;

    /// 比べるための模型。Rc で持つ経路（移植の前の持ち方）。
    struct ModelNode {
        prev: Option<Rc<Self>>,
        value: u32,
    }

    #[derive(Default)]
    struct Model {
        slots: std::collections::BTreeMap<isize, Rc<ModelNode>>,
    }

    impl Model {
        fn share(&mut self, k: isize, from: isize) {
            match self.slots.get(&from).cloned() {
                Some(path) => self.slots.insert(k, path),
                None => self.slots.remove(&k),
            };
        }

        fn extend(&mut self, k: isize, from: Option<isize>, value: u32) {
            let prev = from.and_then(|from| self.slots.get(&from).cloned());
            self.slots.insert(k, Rc::new(ModelNode { prev, value }));
        }

        fn replace_head(&mut self, k: isize, from: isize, value: u32) {
            let prev = self.slots.get(&from).and_then(|head| head.prev.clone());
            self.slots.insert(k, Rc::new(ModelNode { prev, value }));
        }

        fn clear(&mut self, k: isize) {
            self.slots.remove(&k);
        }

        fn walk(&self, k: isize) -> Vec<u32> {
            let mut values = Vec::new();
            let mut next = self.slots.get(&k).map(Rc::as_ref);
            while let Some(node) = next {
                values.push(node.value);
                next = node.prev.as_deref();
            }
            values
        }
    }

    /// `share`・`extend`・`replace_head`・`clear`・上書きを乱択で並べ、どの対角線の経路も Rc の模型と同じになる。
    /// 最後に枠をすべて手放すと、生きている段は 0 に戻る（手放し忘れがない）。
    #[test]
    fn random_operations_match_the_rc_model_and_release_everything() {
        let mut state = 0x9e37_79b9_u32;
        let mut next = move |bound: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state % bound
        };
        let diagonal = |r: u32| isize::try_from(r).unwrap_or(0) - 6;
        let mut table = PathTable::new();
        let mut model = Model::default();
        for step in 0..20_000_u32 {
            let k = diagonal(next(13));
            // 隣の対角線を多めに選ぶ（Myers が読む枠）。同じ枠を選ぶ場合も混ぜる。
            let from = match next(4) {
                0 => k - 1,
                1 => k + 1,
                2 => k,
                _ => diagonal(next(13)),
            };
            match next(5) {
                0 => {
                    table.share(k, from);
                    model.share(k, from);
                }
                1 => {
                    table
                        .extend(k, Some(from), step)
                        .expect("段は u32 に収まる");
                    model.extend(k, Some(from), step);
                }
                2 => {
                    table
                        .replace_head(k, from, step)
                        .expect("段は u32 に収まる");
                    model.replace_head(k, from, step);
                }
                3 if next(4) == 0 => {
                    // 空にするのは少なめにする（経路が伸びず、共有が減るため）。
                    table.clear(k);
                    model.clear(k);
                }
                _ => {
                    table.extend(k, None, step).expect("段は u32 に収まる");
                    model.extend(k, None, step);
                }
            }
            if step % 64 == 0 {
                table.assert_consistent();
            }
            for k in -7..=7 {
                let walked: Vec<u32> = table.walk(k).copied().collect();
                assert_eq!(walked, model.walk(k), "step={step} k={k}");
                assert_eq!(
                    table.head(k).copied(),
                    walked.first().copied(),
                    "step={step} k={k} の先頭の段"
                );
            }
        }
        table.assert_consistent();
        table.release_all();
        assert_eq!(table.live(), 0, "手放し忘れた段がある");
        table.assert_consistent();
    }

    /// 100 万段のつながりを手放しても、スタックがあふれない（手放すのはループで、再帰しない）。
    /// テストのスレッドのスタック（既定 2 MiB）より小さい 256 KiB のスレッドで確かめる。
    #[test]
    fn releasing_a_million_step_path_does_not_overflow_the_stack() {
        let handle = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                let mut table = PathTable::new();
                for i in 0..1_000_000_u32 {
                    table.extend(0, Some(0), i).expect("段は u32 に収まる");
                }
                // 途中の段をほかの枠と共有していても、最後まで外せる。
                table.extend(1, Some(0), 0).expect("段は u32 に収まる");
                assert_eq!(table.live(), 1_000_001, "つながりの段の数が合わない");
                table.release_all();
                table.live()
            })
            .expect("スレッドを作れない");
        let live = handle.join().expect("経路を手放すスレッドが異常終了した");
        assert_eq!(live, 0, "手放し忘れた段がある");
    }

    /// 0 の段を手放す（二重の解放）と、release ビルドでも止まる。
    #[test]
    #[should_panic(expected = "attempt to subtract with overflow")]
    fn releasing_a_freed_step_panics() {
        let mut table = PathTable::new();
        table.extend(0, None, 1_u32).expect("段は u32 に収まる");
        let id = table.slot(0).map(|path| path.0).expect("枠 0 に経路がある");
        table.release_all();
        table.release(super::PathRef(id));
    }
}
