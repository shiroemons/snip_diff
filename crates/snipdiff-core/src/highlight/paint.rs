//! ハイライトの結果を、ペインに表示中のテキストの位置で引く（設計書 7 章）。
//!
//! 結果は、その元にしたテキストの版の位置で持つ。表示中のテキストは、打鍵の直後や差分の結果が
//! 遅れたときに別の版になっていることがある。2 つの版の違いを 1 つのまとまった範囲（編集の窓）で
//! 表し、窓の外は結果の位置をずらして引く。窓の中（まだ解析していない文字）は、短ければ直前の文字の
//! 色を延ばす（Monaco が打鍵した文字に直前のトークンを延ばすのと同じで、打鍵のたびに色が点滅しない）。

use std::ops::Range;
use std::sync::Arc;

use super::session::HighlightResult;
use super::styles::StyleId;
use crate::text::LineIndex;
use crate::view::{LineSources, Side};

/// 編集の窓がこの長さ（UTF-16）以下なら、窓の中に直前の文字の色を延ばす。打鍵や短い置換は延ばし、
/// 貼り付けた塊は、解析の結果が届くまで既定の色にする（塊全体が 1 色に塗られて見えないように）。
const EXTEND_LIMIT: usize = 64;

/// スライスの比較（memcmp）で進める塊の長さ。
const CHUNK: usize = 256;

/// 結果の元にした版（base）と、表示中の版（current）の位置の対応。
///
/// 2 つの版は、1 つのまとまった範囲（窓）の外では同じ文字が並ぶ。窓の前は同じ位置に、窓の後ろは
/// 窓の終わりからの距離が同じ位置にある。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditWindow(Option<Window>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    /// 窓の始まり（2 つの版で同じ位置）。
    start: usize,
    /// current での窓の終わり（含まない）。
    end: usize,
    /// base での窓の終わり（含まない）。
    base_end: usize,
}

impl EditWindow {
    /// 2 つの版が同じ。
    pub const IDENTITY: Self = Self(None);

    /// 2 つの版を比べて、前後で一致する部分の外側を窓にする。
    #[must_use]
    pub fn between(base: &[u16], current: &[u16]) -> Self {
        // 同じ版（同じ Arc）なら中身を比べない。
        if std::ptr::eq(base, current) || base == current {
            return Self::IDENTITY;
        }
        let prefix = common_prefix(base, current);
        let suffix = common_suffix(&base[prefix..], &current[prefix..]);
        Self(Some(Window {
            start: prefix,
            end: current.len() - suffix,
            base_end: base.len() - suffix,
        }))
    }

    /// current に編集が 1 つ加わった。`at` から `removed` 文字を消し、`inserted` 文字を入れた
    /// （位置は編集の前の current のもの）。
    pub fn record(&mut self, at: usize, removed: usize, inserted: usize) {
        // 窓がなければ、編集の位置に長さ 0 の窓があるとみなす。
        let window = self.0.unwrap_or(Window {
            start: at,
            end: at,
            base_end: at,
        });
        // 編集の前の current の位置で、窓と編集の範囲を合わせる。間に挟まる文字は 2 つの版で同じだが、
        // 窓を 1 つに保つために含める。
        let end = window.end.max(at + removed);
        self.0 = Some(Window {
            start: window.start.min(at),
            end: end - removed + inserted,
            base_end: window.base_end + (end - window.end),
        });
    }

    /// 2 つの対応をつなぐ。`self` は base → mid、`next` は mid → current の対応。
    #[must_use]
    pub fn then(self, next: Self) -> Self {
        match (self.0, next.0) {
            (None, window) | (window, None) => Self(window),
            (Some(first), Some(second)) => {
                // first の current と second の base は、同じ mid の版。mid の位置で 2 つの窓を合わせ、
                // 終わりをそれぞれの版の位置に直す。
                let mid_end = first.end.max(second.base_end);
                Self(Some(Window {
                    start: first.start.min(second.start),
                    end: second.end + (mid_end - second.base_end),
                    base_end: first.base_end + (mid_end - first.end),
                }))
            }
        }
    }

    /// 2 つの版が同じか。
    #[must_use]
    pub const fn is_identity(self) -> bool {
        self.0.is_none()
    }

    /// base の範囲を current の範囲に写す。窓に掛かる範囲（編集で変わったかもしれない文字）は `None`。
    /// 窓の端に接するだけの範囲は写す。
    #[must_use]
    pub fn to_current(self, base: Range<usize>) -> Option<Range<usize>> {
        let Some(window) = self.0 else {
            return Some(base);
        };
        if base.end <= window.start {
            Some(base)
        } else if base.start >= window.base_end {
            let shift = |at: usize| at - window.base_end + window.end;
            Some(shift(base.start)..shift(base.end))
        } else {
            None
        }
    }

    /// current の範囲を、base でそれを覆う範囲に直す。窓に掛かる端は、窓の外側の端に広げる。
    #[must_use]
    pub fn to_base(self, current: Range<usize>) -> Range<usize> {
        let Some(window) = self.0 else {
            return current;
        };
        // 始まりは窓の後ろかを先に見る。消しただけの編集（current の窓が空）では、窓の位置から始まる
        // 文字は窓の後ろの文字なので、base でも消した文字の後ろに写す。
        let start = if current.start >= window.end {
            current.start - window.end + window.base_end
        } else if current.start <= window.start {
            current.start
        } else {
            window.start
        };
        let end = if current.end <= window.start {
            current.end
        } else if current.end >= window.end {
            current.end - window.end + window.base_end
        } else {
            window.base_end
        };
        start..end.max(start)
    }
}

/// ペイン 1 枚に描く色。
///
/// 入力ペインと、折りたたまない Side by Side の差分ペインは、表示中のテキストがその側の版なので、結果の
/// 位置をそのまま引く（`new`）。折りたたんだり Unified にしたりした差分ペインは、表示行を元の側の行に
/// 写してから、その側の結果で引く（`projected`）。
#[derive(Clone, Debug)]
pub struct PaneStyles(Styles);

#[derive(Clone, Debug)]
enum Styles {
    Direct(SourceStyles),
    Projected {
        map: ProjectedSources,
        /// 左右の色（ハイライトの結果がまだない側は `None`）。
        sides: [Option<SourceStyles>; 2],
    },
}

/// 射影した差分ペインの表示行と、元にした左右のテキストの対応。
#[derive(Clone, Debug)]
pub struct ProjectedSources {
    /// 表示行が元にした側と行。
    pub lines: Arc<LineSources>,
    /// 差分ペインのテキストの索引。
    pub pane: Arc<LineIndex>,
    /// 射影の元にした左右のテキストの索引（左、右の順）。
    pub sides: [Arc<LineIndex>; 2],
}

impl PaneStyles {
    #[must_use]
    pub const fn new(result: HighlightResult, window: EditWindow) -> Self {
        Self(Styles::Direct(SourceStyles { result, window }))
    }

    /// 射影した差分ペインの色。`sides` は左右の結果と、結果の元にした版から射影の元にしたテキストへの
    /// 位置の対応。
    #[must_use]
    pub fn projected(
        map: ProjectedSources,
        sides: [Option<(HighlightResult, EditWindow)>; 2],
    ) -> Self {
        Self(Styles::Projected {
            map,
            sides: sides.map(|side| side.map(|(result, window)| SourceStyles { result, window })),
        })
    }

    /// 表示中のテキストに編集が 1 つ加わった（`EditWindow::record` と同じ引数）。
    ///
    /// 射影した差分ペインは読み取り専用で、テキストは世代ごとに差し替え、差し替えた直後に色も
    /// 作り直すので、編集を記録しない。
    pub fn record(&mut self, at: usize, removed: usize, inserted: usize) {
        if let Styles::Direct(styles) = &mut self.0 {
            styles.window.record(at, removed, inserted);
        }
    }

    /// 表示中のテキストの `offset` の文字の色と、同じ色が続く範囲の終わり（表示中の位置、含まない）。
    /// 終わりは必ず `offset` より後ろ。
    #[must_use]
    pub fn run_at(&self, offset: usize) -> (StyleId, usize) {
        match &self.0 {
            Styles::Direct(styles) => styles.run_at(offset),
            Styles::Projected { map, sides } => projected_run(map, sides, offset),
        }
    }

    /// 表示中のテキストの範囲 `chars` で、`other` と色が同じか（描き直しが要らないか）。
    ///
    /// 射影した差分ペインは、同じ射影と同じ結果どうしのときだけ同じとみなす。
    #[must_use]
    pub fn same_in(&self, other: &Self, chars: Range<usize>) -> bool {
        match (&self.0, &other.0) {
            (Styles::Direct(mine), Styles::Direct(theirs)) => mine.same_in(theirs, chars),
            (
                Styles::Projected { map, sides },
                Styles::Projected {
                    map: other_map,
                    sides: other_sides,
                },
            ) => {
                Arc::ptr_eq(&map.lines, &other_map.lines)
                    && sides.iter().zip(other_sides).all(|pair| match pair {
                        (None, None) => true,
                        (Some(mine), Some(theirs)) => mine.identical(theirs),
                        _ => false,
                    })
            }
            _ => false,
        }
    }
}

/// 射影した差分ペインの `offset` の文字の色。表示行の中だけを引き、改行は既定の色にする。
fn projected_run(
    map: &ProjectedSources,
    sides: &[Option<SourceStyles>; 2],
    offset: usize,
) -> (StyleId, usize) {
    let line = map.pane.line_of_offset(offset);
    let line_start = map.pane.line_start(line);
    let line_end = map.pane.line_end(line);
    if offset >= line_end {
        return (StyleId::DEFAULT, offset + 1);
    }
    let Some((side, source_line)) = map.lines.source_of(line) else {
        return (StyleId::DEFAULT, line_end);
    };
    let slot = match side {
        Side::Original => 0,
        Side::Modified => 1,
    };
    let Some(styles) = &sides[slot] else {
        return (StyleId::DEFAULT, line_end);
    };
    let source_offset = map.sides[slot].line_start(source_line) + (offset - line_start);
    let (style, source_end) = styles.run_at(source_offset);
    let end = offset.saturating_add(source_end.saturating_sub(source_offset));
    (style, end.min(line_end).max(offset + 1))
}

/// ハイライトの結果 1 つと、結果の元にした版から表示中の版（射影では射影の元にしたテキスト）への
/// 位置の対応。
#[derive(Clone, Debug)]
struct SourceStyles {
    result: HighlightResult,
    window: EditWindow,
}

impl SourceStyles {
    /// 同じ版の同じ結果か。
    fn identical(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.result.text, &other.result.text)
            && Arc::ptr_eq(&self.result.lines, &other.result.lines)
            && self.result.language == other.result.language
            && self.window == other.window
    }

    /// 表示中のテキストの `offset` の文字の色と、同じ色が続く範囲の終わり（表示中の位置、含まない）。
    /// 終わりは必ず `offset` より後ろ。
    #[must_use]
    fn run_at(&self, offset: usize) -> (StyleId, usize) {
        let Some(window) = self.window.0 else {
            return self.base_run(offset);
        };
        let (style, end) = if offset < window.start {
            let (style, end) = self.base_run(offset);
            (style, end.min(window.start))
        } else if offset >= window.end {
            let (style, end) = self.base_run(offset - window.end + window.base_end);
            (
                style,
                end.saturating_sub(window.base_end)
                    .saturating_add(window.end),
            )
        } else {
            let extend = window.end - window.start <= EXTEND_LIMIT;
            let style = match window.start.checked_sub(1) {
                Some(before) if extend => self.base_run(before).0,
                _ => StyleId::DEFAULT,
            };
            (style, window.end)
        };
        (style, end.max(offset + 1))
    }

    /// 表示中のテキストの範囲 `chars` で、`other` と色が同じか（描き直しが要らないか）。
    ///
    /// 同じ版の結果どうしなら、範囲に掛かる行の結果を `Arc` で比べる（解析の結果は、変わらない行の
    /// `Arc` を使い回す）。版や位置の対応が違えば、同じとはみなさない。
    #[must_use]
    fn same_in(&self, other: &Self, chars: Range<usize>) -> bool {
        if !Arc::ptr_eq(&self.result.text, &other.result.text)
            || self.window != other.window
            || self.result.language != other.result.language
        {
            return false;
        }
        // 範囲を結果の元にした版の位置に直す。
        let (start, end) = match self.window.0 {
            None => (chars.start, chars.end),
            Some(window) => {
                let start = if chars.start < window.end && chars.end > window.start {
                    // 窓に掛かるときは、窓の中に色を延ばす元の、直前の文字から比べる。
                    chars.start.min(window.start.saturating_sub(1))
                } else if chars.start < window.start {
                    chars.start
                } else {
                    chars.start - window.end + window.base_end
                };
                let end = if chars.end <= window.start {
                    chars.end
                } else if chars.end >= window.end {
                    chars.end - window.end + window.base_end
                } else {
                    window.base_end
                };
                (start, end)
            }
        };
        let index = &self.result.index;
        let first = index.line_of_offset(start) as usize;
        let last = index.line_of_offset(end) as usize;
        let lines = first - 1..last;
        match (
            self.result.lines.get(lines.clone()),
            other.result.lines.get(lines),
        ) {
            (Some(mine), Some(theirs)) => mine
                .iter()
                .zip(theirs)
                .all(|(mine, theirs)| Arc::ptr_eq(mine, theirs)),
            _ => false,
        }
    }

    /// 結果の元にした版の位置 `offset` の文字の色と、同じ色が続く範囲の終わり（元の版の位置）。
    fn base_run(&self, offset: usize) -> (StyleId, usize) {
        let index = &self.result.index;
        if offset >= index.text_len() {
            return (StyleId::DEFAULT, usize::MAX);
        }
        let line = index.line_of_offset(offset);
        let start = index.line_start(line);
        if let Some(tokens) = self.result.lines.get(line as usize - 1) {
            let in_line = offset - start;
            let found = tokens.partition_point(|token| token.end as usize <= in_line);
            if let Some(token) = tokens.get(found) {
                return (token.style, start + token.end as usize);
            }
        }
        // 行の残り（結果の最後の既定の色の範囲と改行）は、次の行の行頭まで既定の色。
        (StyleId::DEFAULT, index.line_range_with_eol(line).end)
    }
}

/// 2 つの列の先頭から一致する長さ。
fn common_prefix(a: &[u16], b: &[u16]) -> usize {
    let len = a.len().min(b.len());
    let mut at = 0;
    // 塊ごとにスライスで比べる（整数のスライスの比較は memcmp になる）。
    while at + CHUNK <= len && a[at..at + CHUNK] == b[at..at + CHUNK] {
        at += CHUNK;
    }
    at + a[at..len]
        .iter()
        .zip(&b[at..len])
        .take_while(|(x, y)| x == y)
        .count()
}

/// 2 つの列の末尾から一致する長さ。
fn common_suffix(a: &[u16], b: &[u16]) -> usize {
    let len = a.len().min(b.len());
    let mut matched = 0;
    while matched + CHUNK <= len
        && a[a.len() - matched - CHUNK..a.len() - matched]
            == b[b.len() - matched - CHUNK..b.len() - matched]
    {
        matched += CHUNK;
    }
    matched
        + a[..a.len() - matched]
            .iter()
            .rev()
            .zip(b[..b.len() - matched].iter().rev())
            .take(len - matched)
            .take_while(|(x, y)| x == y)
            .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlight::Token;
    use crate::highlight::{Language, StyleTable};
    use crate::text::LineIndex;
    use crate::view::Side;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// 窓の外の文字が、2 つの版で対応する位置にあるか。
    fn holds(window: EditWindow, base: &[u16], current: &[u16]) -> bool {
        match window.0 {
            None => base == current,
            Some(window) => {
                let (head, current_tail, base_tail) = (
                    window.start,
                    &current[window.end..],
                    &base[window.base_end..],
                );
                head <= window.end
                    && head <= window.base_end
                    && current[..head] == base[..head]
                    && current_tail == base_tail
            }
        }
    }

    /// 決まった種から作る疑似乱数（線形合同法）。
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, bound: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).expect("31 ビットは usize に収まる") % bound.max(1)
        }

        fn edit(&mut self, text: &mut Vec<u16>) -> (usize, usize, usize) {
            let at = self.below(text.len() + 1);
            let removed = self.below((text.len() - at).min(8) + 1);
            let inserted = self.below(6);
            let replacement: Vec<u16> = (0..inserted)
                .map(|_| u16::try_from(self.below(4)).expect("4 未満") + u16::from(b'a'))
                .collect();
            text.splice(at..at + removed, replacement);
            (at, removed, inserted)
        }
    }

    #[test]
    fn 同じ版なら窓はない() {
        let text = units("abc\ndef");
        assert!(EditWindow::between(&text, &text).is_identity(), "同じ");
    }

    #[test]
    fn 比べて作った窓の外は2つの版で同じ文字() {
        let base = units(&"0123456789\n".repeat(100));
        let mut current = base.clone();
        current.splice(500..503, units("XYZW"));
        let window = EditWindow::between(&base, &current);
        assert_eq!(
            window,
            EditWindow(Some(Window {
                start: 500,
                end: 504,
                base_end: 503
            })),
            "置き換えた所だけが窓"
        );
        assert!(holds(window, &base, &current), "窓の外は同じ");
    }

    #[test]
    fn 範囲を写すと_窓の外は同じ文字を指し_窓に掛かる範囲は写さない() {
        let mut random = Lcg(5);
        for _ in 0..200 {
            let base = units(&"wxyz\n".repeat(20));
            let mut current = base.clone();
            let (at, removed, inserted) = random.edit(&mut current);
            let mut window = EditWindow::IDENTITY;
            window.record(at, removed, inserted);
            for start in 0..base.len() {
                let range = start..start + 1;
                match window.to_current(range.clone()) {
                    Some(mapped) => assert_eq!(
                        current[mapped.clone()],
                        base[range.clone()],
                        "{window:?}: {range:?} → {mapped:?}"
                    ),
                    None => assert!(
                        start < at + removed && start + 1 > at,
                        "窓の外なのに写さない: {window:?} {range:?}"
                    ),
                }
            }
            // 窓の外の current の文字は、base に直して写し戻すと元の文字に戻る。窓の中（入れた文字）は
            // base に対応する文字がない。
            for start in (0..current.len()).filter(|&start| start < at || start >= at + inserted) {
                let back = window.to_base(start..start + 1);
                assert_eq!(
                    window.to_current(back.clone()),
                    Some(start..start + 1),
                    "{window:?}: {start} → {back:?}"
                );
            }
        }
    }

    #[test]
    fn 編集を記録した窓は_最後の版と比べた窓を含む() {
        let mut random = Lcg(7);
        for _ in 0..200 {
            let base = units(&"line of text\n".repeat(20));
            let mut current = base.clone();
            let mut window = EditWindow::IDENTITY;
            for _ in 0..=random.below(6) {
                let (at, removed, inserted) = random.edit(&mut current);
                window.record(at, removed, inserted);
            }
            assert!(holds(window, &base, &current), "{window:?}");
        }
    }

    #[test]
    fn つないだ窓は_両方の編集を含む() {
        let mut random = Lcg(11);
        for _ in 0..200 {
            let base = units(&"abcdefgh\n".repeat(30));
            let mut mid = base.clone();
            for _ in 0..=random.below(3) {
                random.edit(&mut mid);
            }
            let first = EditWindow::between(&base, &mid);
            let mut current = mid.clone();
            let mut second = EditWindow::IDENTITY;
            for _ in 0..=random.below(3) {
                let (at, removed, inserted) = random.edit(&mut current);
                second.record(at, removed, inserted);
            }
            let joined = first.then(second);
            assert!(
                holds(joined, &base, &current),
                "{first:?} → {second:?} = {joined:?}"
            );
        }
    }

    /// 行ごとに（長さ, ID）を並べた結果。
    fn result(text: &str, lines: &[&[(u32, u16)]]) -> HighlightResult {
        let text: Arc<[u16]> = units(text).into();
        HighlightResult {
            side: Side::Original,
            language: Language::JavaScript,
            index: Arc::new(LineIndex::new(&text)),
            text,
            lines: Arc::new(
                lines
                    .iter()
                    .map(|tokens| {
                        tokens
                            .iter()
                            .scan(0, |end, &(len, style)| {
                                *end += len;
                                Some(Token {
                                    end: *end,
                                    style: StyleId(style),
                                })
                            })
                            .collect()
                    })
                    .collect(),
            ),
            styles: Arc::new(StyleTable::empty()),
            complete: true,
        }
    }

    /// 表示中の位置 0 から末尾まで、（色, 範囲）の並び。
    fn runs(styles: &PaneStyles, len: usize) -> Vec<(u16, Range<usize>)> {
        let mut runs = Vec::new();
        let mut at = 0;
        while at < len {
            let (style, end) = styles.run_at(at);
            let end = end.min(len);
            runs.push((style.0, at..end));
            at = end;
        }
        runs
    }

    #[test]
    fn 同じ版なら結果の範囲をそのまま引く() {
        // "let x" の let が 1、x が 2。2 行目の "y" が 3。
        let base = result("let x\ny", &[&[(3, 1), (1, 0), (1, 2)], &[(1, 3)]]);
        let styles = PaneStyles::new(base, EditWindow::IDENTITY);
        assert_eq!(
            runs(&styles, 7),
            [(1, 0..3), (0, 3..4), (2, 4..5), (0, 5..6), (3, 6..7)],
            "改行は既定の色"
        );
    }

    #[test]
    fn 区切りの多い行でも_範囲の途中の位置から色と終わりを引く() {
        // 長さ 1〜6 の範囲を色 1 と 2 で交互に並べ、残りの 9 文字は既定の色。
        let tokens = [(1, 1), (2, 2), (3, 1), (4, 2), (5, 1), (6, 2)];
        let base = result(&"a".repeat(30), &[&tokens]);
        let styles = PaneStyles::new(base, EditWindow::IDENTITY);
        assert_eq!(
            runs(&styles, 30),
            [
                (1, 0..1),
                (2, 1..3),
                (1, 3..6),
                (2, 6..10),
                (1, 10..15),
                (2, 15..21),
                (0, 21..30)
            ]
        );
        assert_eq!(styles.run_at(4), (StyleId(1), 6), "3〜6 の範囲の途中");
        assert_eq!(
            styles.run_at(20),
            (StyleId(2), 21),
            "最後の色の範囲の終わりの文字"
        );
        assert_eq!(styles.run_at(25), (StyleId::DEFAULT, 30), "色の範囲の後ろ");
    }

    #[test]
    fn 打鍵した文字は直前の色を延ばし_後ろの文字はずらして引く() {
        let base = result("let x\ny", &[&[(3, 1), (1, 0), (1, 2)], &[(1, 3)]]);
        // "let x" の x の後ろに "yz" を打った。
        let current = units("let xyz\ny");
        let window = EditWindow::between(&base.text, &current);
        let styles = PaneStyles::new(base, window);
        assert_eq!(
            runs(&styles, current.len()),
            [
                (1, 0..3),
                (0, 3..4),
                (2, 4..5),
                (2, 5..7),
                (0, 7..8),
                (3, 8..9)
            ],
            "打った yz は x の色、次の行の y はずれた位置で引く"
        );
    }

    #[test]
    fn 長い窓は直前の色を延ばさない() {
        let base = result("x", &[&[(1, 2)]]);
        let current = units(&format!("x{}", "a".repeat(EXTEND_LIMIT + 1)));
        let window = EditWindow::between(&base.text, &current);
        let styles = PaneStyles::new(base, window);
        assert_eq!(
            runs(&styles, current.len()),
            [(2, 0..1), (0, 1..current.len())],
            "貼り付けた塊は既定の色"
        );
    }

    #[test]
    fn 同じ版で行の結果が同じなら描き直さない() {
        let lines: Vec<&[(u32, u16)]> = vec![&[(1, 1)], &[(1, 2)], &[(1, 3)]];
        let old = result("a\nb\nc", &lines);
        let mut new = old.clone();
        // 3 行目だけが変わった結果。
        let mut changed = (*new.lines).clone();
        changed[2] = Arc::from([Token {
            end: 1,
            style: StyleId(4),
        }]);
        new.lines = Arc::new(changed);
        let old = PaneStyles::new(old, EditWindow::IDENTITY);
        let new = PaneStyles::new(new, EditWindow::IDENTITY);
        assert!(old.same_in(&new, 0..3), "1・2 行目は同じ");
        assert!(!old.same_in(&new, 2..5), "3 行目に掛かると違う");
    }

    #[test]
    fn 共通の前後は塊の境目をまたいでも正しく数える() {
        let base: Vec<u16> = (0..1000)
            .map(|i| u16::try_from(i % 97).expect("97 未満"))
            .collect();
        for at in [0, 1, 255, 256, 257, 511, 999] {
            let mut current = base.clone();
            current[at] = u16::MAX;
            assert_eq!(common_prefix(&base, &current), at, "前 {at}");
            assert_eq!(common_suffix(&base, &current), 999 - at, "後ろ {at}");
        }
        assert_eq!(common_prefix(&base, &base[..300]), 300, "短い方で止まる");
        assert_eq!(common_suffix(&base, &base[700..]), 300, "短い方で止まる");
    }

    #[test]
    fn 射影した差分ペインは表示行の元の側の色を引く() {
        use crate::diff::{DetailedLineRangeMapping, LineRange, LinesDiff};
        use crate::view::{Layout, SideText, project};

        // 左 "ab\ncd"、右 "ab\nCD"。Unified では ab, cd（左）, CD（右）の順。
        let left = SideText::new(units("ab\ncd").into());
        let right = SideText::new(units("ab\nCD").into());
        let diff = LinesDiff {
            changes: vec![DetailedLineRangeMapping {
                original: LineRange::new(2, 3),
                modified: LineRange::new(2, 3),
                inner_changes: None,
            }],
            hit_timeout: false,
        };
        let projection = project(&diff, &left, &right, Layout::Unified, &[], None);
        let pane = &projection.modified;
        // 左の 2 行目は色 1、右の 1 行目は色 2、右の 2 行目は色 3。
        let left_result = result("ab\ncd", &[&[], &[(2, 1)]]);
        let right_result = result("ab\nCD", &[&[(2, 2)], &[(2, 3)]]);
        let styles = PaneStyles::projected(
            ProjectedSources {
                lines: Arc::clone(pane.sources.as_ref().expect("Unified は元の行の対応を持つ")),
                pane: Arc::clone(&pane.text.index),
                sides: [Arc::clone(&left.index), Arc::clone(&right.index)],
            },
            [
                Some((left_result, EditWindow::IDENTITY)),
                Some((right_result, EditWindow::IDENTITY)),
            ],
        );
        // 表示中のテキストは "ab\ncd\nCD"。
        assert_eq!(
            runs(&styles, 8),
            [(2, 0..2), (0, 2..3), (1, 3..5), (0, 5..6), (3, 6..8)]
        );
        // 片側の結果がまだなければ、その側の行は既定の色。
        let partial = PaneStyles::projected(
            ProjectedSources {
                lines: Arc::clone(pane.sources.as_ref().expect("Unified は元の行の対応を持つ")),
                pane: Arc::clone(&pane.text.index),
                sides: [Arc::clone(&left.index), Arc::clone(&right.index)],
            },
            [
                None,
                Some((
                    result("ab\nCD", &[&[(2, 2)], &[(2, 3)]]),
                    EditWindow::IDENTITY,
                )),
            ],
        );
        assert_eq!(runs(&partial, 8)[2], (0, 3..5));
    }
}
