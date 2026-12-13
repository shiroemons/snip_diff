//! 検出した範囲を、ペインに表示中のテキストの位置で引く（設計書 5 章の前景の枠と、8 章の説明）。
//!
//! 検出はテキストの 1 つの版に対して行い、結果はその版の位置で持つ。表示中のテキストは、打鍵の直後や
//! 差分の結果が遅れたときに別の版になっていることがある。ハイライトの色と同じく、2 つの版の違いを
//! 編集の窓（[`EditWindow`]）で表し、窓の外の範囲は位置をずらして引く。窓に掛かる範囲は、次の検出の
//! 結果が届くまで描かない（Monaco の装飾は編集に合わせて動くが、編集した文字の上の装飾は消える）。

use std::ops::Range;
use std::sync::Arc;

use super::describe::{Description, describe, describe_marked};
use super::detect::{HighlightKind, UnicodeHighlights, compute_highlights};
use crate::highlight::{EditWindow, ProjectedSources};
use crate::session::UnicodeHighlight;
use crate::text::LineIndex;
use crate::view::Side;

/// 強調する文字 1 つ。位置は UTF-16 のオフセット。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub range: Range<usize>,
    pub kind: HighlightKind,
    /// 判定に使った文字（説明を引く）。
    pub code_point: u32,
}

/// 多すぎて枠を描かないときに知らせる、件数が最も多い種類（Monaco の帯の文言の選び方）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Crowded {
    NonBasicAscii,
    Ambiguous,
    Invisible,
}

impl Crowded {
    /// 帯の文言。Monaco の「This document contains many … unicode characters」に当たる。
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::NonBasicAscii => "ASCII 以外の文字が多いため、枠の表示を省いています",
            Self::Ambiguous => "紛らわしい文字が多いため、枠の表示を省いています",
            Self::Invisible => "不可視文字が多いため、枠の表示を省いています",
        }
    }
}

/// テキストの 1 つの版を検出した結果。
#[derive(Clone, Debug)]
pub struct UnicodeScan {
    pub side: Side,
    /// 検出の元にしたテキスト。表示中のテキストが別の版なら、[`EditWindow`] で位置を対応させて使う。
    pub text: Arc<[u16]>,
    /// 検出に使った設定。設定を変えた後に届いた、前の設定の結果を見分ける。
    pub options: UnicodeHighlight,
    /// 枠を描く文字（位置の順）。多すぎるときは空。
    marks: Arc<[Mark]>,
    /// 多すぎて枠を描かない（Monaco は範囲を 1 つも描かず、帯を出す）。
    pub crowded: Option<Crowded>,
}

impl UnicodeScan {
    /// `text`（LF に正規化したもの）を検出する。
    ///
    /// コメントと文字列の中を除く設定（`include_comments`・`include_strings` が偽）は、ハイライトの解析の
    /// 結果で判定する。その判定はまだ組み込んでいないので、ここでは除かない（既定はどちらも対象で、
    /// Plain Text では常に対象）。
    #[must_use]
    pub fn new(side: Side, text: Arc<[u16]>, options: UnicodeHighlight) -> Self {
        let index = LineIndex::new(&text);
        let highlights = compute_highlights(&text, &index, options, |_, _| false);
        Self::from_highlights(side, text, &index, options, &highlights)
    }

    fn from_highlights(
        side: Side,
        text: Arc<[u16]>,
        index: &LineIndex,
        options: UnicodeHighlight,
        highlights: &UnicodeHighlights,
    ) -> Self {
        let crowded = highlights.has_more.then(|| crowded(highlights));
        let mut marks: Vec<Mark> = Vec::new();
        if crowded.is_none() {
            for range in &highlights.ranges {
                let mark = Mark {
                    range: range.offsets(index),
                    kind: range.kind,
                    code_point: range.code_point,
                };
                // BMP の外の文字は同じ範囲が 2 回入ることがある（detect の `UnicodeHighlights`）。
                if marks.last() != Some(&mark) {
                    marks.push(mark);
                }
            }
        }
        Self {
            side,
            text,
            options,
            marks: marks.into(),
            crowded,
        }
    }

    /// 枠を描く文字の数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.marks.len()
    }

    /// 枠を描く文字がないか。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// base の範囲 `chars` に掛かる文字（位置の順）。
    fn overlapping(&self, chars: Range<usize>) -> &[Mark] {
        // 範囲は重ならずに位置の順に並ぶので、終わりで二分探索できる。
        let first = self
            .marks
            .partition_point(|mark| mark.range.end <= chars.start);
        let last = self
            .marks
            .partition_point(|mark| mark.range.start < chars.end);
        self.marks.get(first..last.max(first)).unwrap_or_default()
    }
}

/// Monaco の `_updateState`: 件数が最も多い種類。同じ数なら ASCII 以外・紛らわしい・不可視の順。
fn crowded(highlights: &UnicodeHighlights) -> Crowded {
    let max = highlights
        .ambiguous_count
        .max(highlights.non_basic_ascii_count)
        .max(highlights.invisible_count);
    if highlights.non_basic_ascii_count >= max {
        Crowded::NonBasicAscii
    } else if highlights.ambiguous_count >= max {
        Crowded::Ambiguous
    } else {
        Crowded::Invisible
    }
}

/// ペイン 1 枚に描く枠。
///
/// 入力ペインと、折りたたまない Side by Side の差分ペインは、表示中のテキストがその側の版なので、
/// 結果の位置をずらして引く（`direct`）。折りたたんだり Unified にしたりした差分ペインは、表示行を
/// 元の側の行に写してから、その側の結果で引く（`projected`）。
#[derive(Clone, Debug)]
pub struct PaneMarks(Source);

#[derive(Clone, Debug)]
enum Source {
    Direct(Versioned),
    Projected {
        map: ProjectedSources,
        /// 左右の結果（まだ届いていない側は `None`）。
        sides: [Option<Versioned>; 2],
    },
}

/// 検出の結果 1 つと、その版から表示中の版（射影では射影の元にしたテキスト）への位置の対応。
#[derive(Clone, Debug)]
struct Versioned {
    scan: UnicodeScan,
    window: EditWindow,
}

impl Versioned {
    /// 表示中の範囲 `chars` に掛かる文字を、表示中の位置に写して `out` に足す。`shift` は、写した位置に
    /// 足す量（射影したペインの、表示行と元の行の始まりの差）。
    fn collect(&self, chars: Range<usize>, shift: isize, out: &mut Vec<Mark>) {
        for mark in self.scan.overlapping(self.window.to_base(chars.clone())) {
            let Some(range) = self.window.to_current(mark.range.clone()) else {
                continue;
            };
            if range.end <= chars.start || range.start >= chars.end {
                continue;
            }
            out.push(Mark {
                range: range.start.saturating_add_signed(shift)
                    ..range.end.saturating_add_signed(shift),
                ..mark.clone()
            });
        }
    }
}

impl PaneMarks {
    /// 表示中のテキストがその側の版のペイン（`window` は検出の元にした版から表示中の版への対応）。
    #[must_use]
    pub const fn direct(scan: UnicodeScan, window: EditWindow) -> Self {
        Self(Source::Direct(Versioned { scan, window }))
    }

    /// 射影した差分ペイン。`sides` は左右の結果と、その版から射影の元にしたテキストへの位置の対応。
    #[must_use]
    pub fn projected(map: ProjectedSources, sides: [Option<(UnicodeScan, EditWindow)>; 2]) -> Self {
        Self(Source::Projected {
            map,
            sides: sides.map(|side| side.map(|(scan, window)| Versioned { scan, window })),
        })
    }

    /// 表示中のテキストに編集が 1 つ加わった（`EditWindow::record` と同じ引数）。射影した差分ペインは
    /// 読み取り専用で、世代ごとに作り直すので記録しない。
    pub fn record(&mut self, at: usize, removed: usize, inserted: usize) {
        if let Source::Direct(versioned) = &mut self.0 {
            versioned.window.record(at, removed, inserted);
        }
    }

    /// 表示中の範囲 `chars` に掛かる文字（表示中の位置、位置の順）。
    #[must_use]
    pub fn in_range(&self, chars: Range<usize>) -> Vec<Mark> {
        let mut out = Vec::new();
        if chars.is_empty() {
            return out;
        }
        match &self.0 {
            Source::Direct(versioned) => versioned.collect(chars, 0, &mut out),
            Source::Projected { map, sides } => {
                let first = map.pane.line_of_offset(chars.start);
                let last = map.pane.line_of_offset(chars.end - 1);
                for line in first..=last {
                    let Some((side, source_line)) = map.lines.source_of(line) else {
                        continue;
                    };
                    let slot = usize::from(side == Side::Modified);
                    let Some(versioned) = &sides[slot] else {
                        continue;
                    };
                    let pane_line = map.pane.line_range(line);
                    let source_start = map.sides[slot].line_start(source_line);
                    // 表示行の中の、`chars` に掛かる部分を元の行の位置に直す。
                    let start = chars.start.max(pane_line.start);
                    let end = chars.end.min(pane_line.end);
                    if start >= end {
                        continue;
                    }
                    let to_source = |at: usize| at - pane_line.start + source_start;
                    let shift = signed(pane_line.start) - signed(source_start);
                    versioned.collect(to_source(start)..to_source(end), shift, &mut out);
                }
            }
        }
        out
    }

    /// 表示中の位置 `offset` の文字に枠があれば、その文字。
    #[must_use]
    pub fn at(&self, offset: usize) -> Option<Mark> {
        self.in_range(offset..offset + 1)
            .into_iter()
            .find(|mark| mark.range.contains(&offset))
    }

    /// 多すぎて枠を描かない側の、件数が最も多い種類。射影した差分ペインは、左右のどちらかが多すぎれば返す。
    #[must_use]
    pub fn crowded(&self) -> Option<Crowded> {
        match &self.0 {
            Source::Direct(versioned) => versioned.scan.crowded,
            Source::Projected { sides, .. } => sides
                .iter()
                .flatten()
                .find_map(|versioned| versioned.scan.crowded),
        }
    }
}

/// 表示中のテキスト `text` の位置 `offset` にある文字の範囲と説明（マウスを置いた文字と、カーソル位置の
/// 文字）。`mark` はその位置の枠（[`PaneMarks::at`]）。
///
/// 枠のある文字は枠の種類で説明する（ASCII 以外の文字として強調しただけの文字にも説明を出す）。枠のない
/// 文字は、説明のある文字だけ（現行と同じく、強調したかによらない。多すぎて枠を省いたときも出る）。
/// サロゲートペアの後ろの半分の位置は、その文字の位置とみなす。
#[must_use]
pub fn describe_at(
    text: &[u16],
    offset: usize,
    mark: Option<&Mark>,
) -> Option<(Range<usize>, Description)> {
    if let Some(mark) = mark.filter(|mark| mark.range.contains(&offset)) {
        return Some((
            mark.range.clone(),
            describe_marked(mark.kind, mark.code_point),
        ));
    }
    let in_second_half = offset
        .checked_sub(1)
        .and_then(|before| text.get(before..=offset))
        .is_some_and(|pair| {
            (0xD800..=0xDBFF).contains(&pair[0]) && (0xDC00..=0xDFFF).contains(&pair[1])
        });
    let start = if in_second_half { offset - 1 } else { offset };
    let code_point = char::decode_utf16(text.get(start..)?.iter().copied())
        .next()?
        .ok()?;
    describe(u32::from(code_point))
        .map(|description| (start..start + code_point.len_utf16(), description))
}

fn signed(value: usize) -> isize {
    isize::try_from(value).unwrap_or(isize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{LineSources, Side};

    const OPTIONS: UnicodeHighlight = UnicodeHighlight {
        invisible_characters: true,
        ambiguous_characters: true,
        non_basic_ascii: false,
        include_comments: true,
        include_strings: true,
    };

    fn utf16(text: &str) -> Arc<[u16]> {
        text.encode_utf16().collect()
    }

    fn scan(text: &str) -> UnicodeScan {
        UnicodeScan::new(Side::Original, utf16(text), OPTIONS)
    }

    fn ranges(marks: &[Mark]) -> Vec<Range<usize>> {
        marks.iter().map(|mark| mark.range.clone()).collect()
    }

    #[test]
    fn 検出した文字をオフセットで持つ() {
        // U+200B（ゼロ幅スペース）と、キリル文字の о（U+043E）。
        let scan = scan("ab\u{200B}c\nx\u{043E}y");
        let marks = PaneMarks::direct(scan, EditWindow::IDENTITY);
        let found = marks.in_range(0..9);
        assert_eq!(ranges(&found), vec![2..3, 6..7]);
        assert_eq!(found[0].kind, HighlightKind::Invisible);
        assert_eq!(found[1].code_point, 0x043E);
    }

    #[test]
    fn bmp_の外の文字は_1_つの枠にする() {
        // U+1D41A（MATHEMATICAL BOLD SMALL A）は紛らわしい文字で、サロゲートペアで 2 単位。
        let scan = scan("x\u{1D41A}y");
        assert_eq!(scan.len(), 1, "同じ範囲が 2 回入らない");
        let marks = PaneMarks::direct(scan, EditWindow::IDENTITY);
        assert_eq!(ranges(&marks.in_range(0..4)), vec![1..3]);
    }

    #[test]
    fn 範囲に掛かる文字だけを返す() {
        let marks = PaneMarks::direct(scan("\u{200B}abc\u{200B}"), EditWindow::IDENTITY);
        assert_eq!(ranges(&marks.in_range(1..4)), Vec::<Range<usize>>::new());
        assert_eq!(ranges(&marks.in_range(3..5)), vec![4..5]);
        assert_eq!(marks.at(0).map(|mark| mark.range), Some(0..1));
        assert_eq!(marks.at(1), None);
    }

    #[test]
    fn 編集の後ろの枠はずらし_編集に掛かる枠は描かない() {
        let mut marks =
            PaneMarks::direct(scan("\u{200B}ab\u{200B}cd\u{200B}"), EditWindow::IDENTITY);
        // 2 文字目の後ろに 3 文字入れた。前の枠はそのまま、後ろの枠は 3 つずれる。
        marks.record(2, 0, 3);
        assert_eq!(ranges(&marks.in_range(0..20)), vec![0..1, 6..7, 9..10]);
        // 2 つ目の枠（いまの 6..7）を消した。消した枠は描かず、後ろの枠は 1 つ戻る。
        marks.record(6, 1, 0);
        assert_eq!(ranges(&marks.in_range(0..20)), vec![0..1, 8..9]);
    }

    #[test]
    fn 版の違いは前後の一致の外を窓にする() {
        let base = utf16("\u{200B}abc\u{200B}");
        let scan = UnicodeScan::new(Side::Modified, Arc::clone(&base), OPTIONS);
        let current = utf16("\u{200B}aXYc\u{200B}");
        let marks = PaneMarks::direct(scan, EditWindow::between(&base, &current));
        assert_eq!(ranges(&marks.in_range(0..current.len())), vec![0..1, 5..6]);
    }

    #[test]
    fn 多すぎると枠を描かず_最も多い種類を知らせる() {
        let text = "\u{200B}".repeat(super::super::MAX_HIGHLIGHTS + 1);
        let scan = scan(&text);
        assert_eq!(scan.len(), 0, "多すぎるときは枠を描かない");
        assert_eq!(scan.crowded, Some(Crowded::Invisible));
        let marks = PaneMarks::direct(scan, EditWindow::IDENTITY);
        assert_eq!(marks.crowded(), Some(Crowded::Invisible));
        assert_eq!(marks.in_range(0..10), Vec::new());
    }

    #[test]
    fn 射影したペインは表示行から元の側の行で引く() {
        // 左「a\n\u{200B}b」、右「c\nd\u{043E}」を、左の 2 行目・右の 2 行目の順に並べた 2 行のペイン。
        let left = utf16("a\n\u{200B}b");
        let right = utf16("c\nd\u{043E}");
        let pane = utf16("\u{200B}b\nd\u{043E}");
        let mut lines = LineSources::default();
        lines.push(Side::Original, 2);
        lines.push(Side::Modified, 2);
        let map = ProjectedSources {
            lines: Arc::new(lines),
            pane: Arc::new(LineIndex::new(&pane)),
            sides: [
                Arc::new(LineIndex::new(&left)),
                Arc::new(LineIndex::new(&right)),
            ],
        };
        let sides = [
            Some((
                UnicodeScan::new(Side::Original, Arc::clone(&left), OPTIONS),
                EditWindow::IDENTITY,
            )),
            Some((
                UnicodeScan::new(Side::Modified, Arc::clone(&right), OPTIONS),
                EditWindow::IDENTITY,
            )),
        ];
        let marks = PaneMarks::projected(map, sides);
        let found = marks.in_range(0..pane.len());
        assert_eq!(ranges(&found), vec![0..1, 4..5]);
        assert_eq!(found[1].code_point, 0x043E);
    }

    #[test]
    fn 位置の文字の説明は枠の種類か_説明のある文字で引く() {
        let text = utf16("a\u{200B}b\u{00E9}\u{1D41A}");
        // 枠のない、説明のない文字。
        assert_eq!(describe_at(&text, 0, None), None);
        // 枠がなくても、説明のある文字は説明する（多すぎて枠を省いたときと同じ）。
        let (range, description) = describe_at(&text, 1, None).expect("ゼロ幅スペース");
        assert_eq!(range, 1..2);
        assert_eq!(description.name, "ゼロ幅スペース (U+200B)");
        // ASCII 以外の文字として強調しただけの文字は、枠の種類で説明する。
        let mark = Mark {
            range: 3..4,
            kind: HighlightKind::NonBasicAscii,
            code_point: 0xE9,
        };
        assert_eq!(describe_at(&text, 3, None), None, "枠がなければ説明しない");
        let (range, description) = describe_at(&text, 3, Some(&mark)).expect("枠のある文字");
        assert_eq!(range, 3..4);
        assert_eq!(description.code_point, 0xE9);
        // 位置に掛からない枠は使わない。
        assert_eq!(describe_at(&text, 2, Some(&mark)), None);
        // サロゲートペアは、どちらの半分の位置でも 1 文字として引く。
        for offset in [4, 5] {
            let (range, description) = describe_at(&text, offset, None).expect("BMP の外の文字");
            assert_eq!(range, 4..6, "{offset}");
            assert_eq!(description.code_point, 0x1D41A);
        }
        assert_eq!(describe_at(&text, 6, None), None, "末尾");
    }

    #[test]
    fn 読み上げる文は浮き窓と同じ順に並べる() {
        let description = describe(0x043E).expect("キリル文字の о");
        let text = description.plain_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "紛らわしい文字");
        assert_eq!(lines[1], description.name);
        assert!(text.contains(description.description.as_ref()));
        let similar = text.find("類似文字").expect("類似文字の節");
        let risk = text.find("セキュリティリスク/影響").expect("リスクの節");
        assert!(similar < risk, "{text}");
        // 例の節の `google.com` は、記号を外して読む。
        assert!(text.contains("google.com"), "{text}");
        assert!(!text.contains('`'), "{text}");
    }
}
