//! 入力ペインと差分ビューで共通の文字の見た目（設計書 5 章）。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSColor, NSFont, NSLayoutManager, NSMutableParagraphStyle, NSParagraphStyle};
use objc2_foundation::{
    NSArray, NSAttributedStringKey, NSDictionary, NSObjectProtocol as _, NSRect,
};

use crate::control_glyphs::ControlStyle;
use crate::ffi;

/// 行の高さ。フォントサイズ × 1.5 を整数に丸める（Monaco の macOS の既定と同じ）。
pub(crate) fn line_height(font_size: f64) -> f64 {
    (font_size * 1.5).round()
}

/// 全ペインで同じにする、1 行の縦の寸法。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LineMetrics {
    /// 行の高さ。
    pub(crate) height: f64,
    /// 文字が載る部分の上端からベースラインまで。等幅フォントだけの行で TextKit が決める位置。
    pub(crate) baseline: f64,
    /// 文字が載る部分の高さ（フォントの自然な行の高さ）。行の中央に置く。Compact の文字の背景は、
    /// 現行（CSS のインラインの背景）と同じくこの高さで塗る。
    pub(crate) text_height: f64,
}

impl LineMetrics {
    /// TextKit が提案した行の寸法を、固定の寸法に直す（レイアウトのデリゲートから呼ぶ）。
    ///
    /// 代わりのフォント（ヒラギノ・韓国語のフォントなど）は等幅フォントと上下の寸法が違い、
    /// TextKit はその行のベースラインを下げ、行の前に間隔があると行の矩形も高くする。
    /// `before` と `after` は行の前後の間隔（差分ビューのすき間）。行の矩形はその間隔と行の高さの
    /// 和にし、文字が載る部分はその間に置く。ベースラインは行の矩形の上端から測る。
    pub(crate) fn fix(
        self,
        (before, after): (f64, f64),
        fragment: &mut NSRect,
        used: &mut NSRect,
        baseline: &mut f64,
    ) {
        fragment.size.height = before + self.height + after;
        used.origin.y = fragment.origin.y + before;
        used.size.height = self.height;
        *baseline = before + self.baseline;
    }
}

/// 全ペインで共有する文字の見た目。行の寸法は全ペインで同じ値にし、左右の行の y をそろえる。
#[derive(Debug)]
pub(crate) struct TextStyle {
    pub(crate) font: Retained<NSFont>,
    pub(crate) paragraph: Retained<NSParagraphStyle>,
    pub(crate) attributes: Retained<NSDictionary<NSAttributedStringKey, AnyObject>>,
    pub(crate) metrics: LineMetrics,
    /// 文字を行の中央に置くために上げるベースラインの量（`NSBaselineOffsetAttributeName`）。
    baseline_offset: f64,
    /// 1 桁の幅（等幅フォントの送り幅）。
    pub(crate) digit_width: f64,
    /// 制御文字の記号の描き方。レイアウトのデリゲートとテキストビューに写す。
    pub(crate) controls: ControlStyle,
    /// タブ位置の間隔（桁）。空白の印の描き方にも使う。
    pub(crate) tab_size: u32,
}

impl TextStyle {
    /// `tab_size` はタブ位置の間隔（桁）。0 は 1 として扱う（core の空白の印と同じ）。`render_controls` は
    /// 設定の renderControlCharacters。
    pub(crate) fn new(font_size: f64, tab_size: u32, render_controls: bool) -> Self {
        let font = ffi::appkit::monospaced_font(font_size);
        let height = line_height(font_size);
        let digit_width = font.maximumAdvancement().width;
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setMinimumLineHeight(height);
        paragraph.setMaximumLineHeight(height);
        // タブは tab_size 桁ごとに止める（Monaco と同じ）。AppKit の既定は 28pt ごとの
        // タブ位置で、桁とずれる（14pt の等幅で約 3.3 桁）。
        paragraph.setTabStops(Some(&NSArray::new()));
        paragraph.setDefaultTabInterval(f64::from(tab_size.max(1)) * digit_width);
        let paragraph = Retained::into_super(paragraph);
        // 行の高さを広げた分は文字の上に入るので、その半分だけベースラインを上げて、
        // 文字を行の中央に置く。
        let layout = NSLayoutManager::new();
        let natural = layout.defaultLineHeightForFont(&font);
        let baseline_offset = ((height - natural) / 2.0).max(0.0);
        let attributes =
            ffi::appkit::text_attributes(&font, &paragraph, baseline_offset, &NSColor::textColor());
        let metrics = LineMetrics {
            height,
            baseline: (height - natural).max(0.0) + layout.defaultBaselineOffsetForFont(&font),
            text_height: natural.min(height),
        };
        Self {
            font,
            paragraph,
            attributes,
            metrics,
            baseline_offset,
            digit_width,
            controls: ControlStyle {
                render: render_controls,
                column_width: digit_width,
                font_size,
            },
            tab_size,
        }
    }

    /// 同じ文字の大きさ・タブ幅・制御文字の表示で作った書式か（折り返しだけを切り替えたときに、書式を付け
    /// 直さないため）。
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        let other_font: &AnyObject = &other.font;
        self.tab_size == other.tab_size
            && self.controls == other.controls
            && self.font.isEqual(Some(other_font))
    }

    /// 本文と同じフォント・段落スタイル・ベースラインの補正で、文字の色だけを変えた属性。
    /// 行番号をこれで描くと、本文の行と同じ高さに同じベースラインで並ぶ。
    pub(crate) fn attributes_with_color(
        &self,
        color: &NSColor,
    ) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
        ffi::appkit::text_attributes(&self.font, &self.paragraph, self.baseline_offset, color)
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSTextContainer, NSTextStorage};
    use objc2_foundation::{NSPoint, NSSize};

    use super::*;
    use crate::ffi::appkit::JAPANESE_FONT;
    use crate::ffi::line_layout::LineLayoutDelegate;

    /// 現行の設定 `fontSize` の既定値。
    const DEFAULT_FONT_SIZE: f64 = 14.0;

    #[test]
    fn 行の高さはフォントサイズの_1_5_倍を丸めた値() {
        assert_eq!(line_height(14.0), 21.0);
        assert_eq!(line_height(13.0), 20.0);
        assert_eq!(line_height(10.0), 15.0);
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.01
    }

    /// 等幅フォントにない文字（日本語・韓国語・絵文字）を含む行と、含まない行。
    const MIXED_LINES: [&str; 8] = [
        "abc",
        "設定を読み込む",
        "abc 日本語 xyz",
        "（全角）",
        "한국어",
        "abc 😀 x",
        "😀",
        "abc",
    ];

    /// ビューを作らずに、行を並べて実際にレイアウトしたもの。
    struct Laid {
        storage: Retained<NSTextStorage>,
        layout: Retained<NSLayoutManager>,
        /// 各行の文字の範囲（UTF-16）。
        lines: Vec<Range<usize>>,
        /// レイアウトのデリゲートは弱参照なので、ここで持つ。
        _delegate: Option<Retained<LineLayoutDelegate>>,
    }

    impl Laid {
        /// `fixed` は、入力ペインと同じく行の寸法をそろえるデリゲートを付けるか。
        fn new(style: &TextStyle, lines: &[&str], fixed: bool) -> Self {
            let units: Vec<u16> = lines.join("\n").encode_utf16().collect();
            let storage = NSTextStorage::new();
            storage.setAttributedString(&ffi::appkit::attributed_string(&units, &style.attributes));
            let layout = NSLayoutManager::new();
            let delegate = fixed.then(|| LineLayoutDelegate::new(style));
            if let Some(delegate) = &delegate {
                layout.setDelegate(Some(ProtocolObject::from_ref(&**delegate)));
            }
            let container = NSTextContainer::new();
            container.setSize(NSSize::new(f64::MAX, f64::MAX));
            layout.addTextContainer(&container);
            storage.addLayoutManager(&layout);
            layout.ensureLayoutForTextContainer(&container);
            let lines = lines
                .iter()
                .scan(0, |start, line| {
                    let range = *start..*start + line.encode_utf16().count();
                    *start = range.end + 1;
                    Some(range)
                })
                .collect();
            Self {
                storage,
                layout,
                lines,
                _delegate: delegate,
            }
        }

        /// 文字のグリフの位置。x は行頭から、y は行の上端からベースラインまで。
        fn location(&self, char_index: usize) -> NSPoint {
            let glyph = self.layout.glyphIndexForCharacterAtIndex(char_index);
            self.layout.locationForGlyphAtIndex(glyph)
        }

        /// 行の、文字が載る部分の矩形。
        fn line_rect(&self, line: usize) -> NSRect {
            let glyph = self
                .layout
                .glyphIndexForCharacterAtIndex(self.lines[line].start);
            ffi::diff_layout::line_used_rect(&self.layout, glyph)
        }

        /// 置き換えの後に、文字を描くフォントの PostScript 名。
        fn font_name(&self, char_index: usize) -> Option<String> {
            ffi::appkit::font_at(&self.storage, char_index).map(|font| font.fontName().to_string())
        }
    }

    #[test]
    fn タブは_tab_size_桁ごとに止まり空白で字下げした位置とそろう() {
        crate::test_support::with_appkit(|| {
            let style = TextStyle::new(DEFAULT_FONT_SIZE, 4, true);
            let laid = Laid::new(
                &style,
                &[
                    "\tx",
                    "    x",
                    "  \tx",
                    "\t\tx",
                    "        x",
                    "abcde\tx",
                    "        x",
                ],
                true,
            );
            let x: Vec<f64> = laid
                .lines
                .iter()
                .map(|line| laid.location(line.end - 1).x)
                .collect();
            assert!(near(x[0], x[1]), "タブ 1 つと空白 4 つ: {x:?}");
            assert!(
                near(x[2], x[1]),
                "空白 2 つの後のタブは 4 桁目で止まる: {x:?}"
            );
            assert!(near(x[3], x[4]), "タブ 2 つと空白 8 つ: {x:?}");
            assert!(near(x[5], x[6]), "5 文字の後のタブは 8 桁目で止まる: {x:?}");
        });
    }

    #[test]
    fn 等幅フォントにない日本語はヒラギノ角ゴシックで描く() {
        crate::test_support::with_appkit(|| {
            let style = TextStyle::new(DEFAULT_FONT_SIZE, 4, true);
            let laid = Laid::new(&style, &["abc 設定をよむ"], true);
            assert_eq!(laid.font_name(0), Some(style.font.fontName().to_string()));
            for index in 4..8 {
                assert_eq!(
                    laid.font_name(index).as_deref(),
                    Some(JAPANESE_FONT),
                    "{index} 文字目"
                );
            }
        });
    }

    /// 行の上端の y の列。
    fn tops(laid: &Laid) -> Vec<f64> {
        (0..laid.lines.len())
            .map(|line| laid.line_rect(line).origin.y)
            .collect()
    }

    /// 行の上端（段落の前の間隔を含む）からベースラインまでの列。
    fn baselines(laid: &Laid) -> Vec<f64> {
        laid.lines
            .iter()
            .map(|line| laid.location(line.start).y)
            .collect()
    }

    #[test]
    fn 代わりのフォントの行も等幅フォントだけの行と同じ高さとベースラインに並ぶ() {
        crate::test_support::with_appkit(|| {
            // 差分ビューは行の上端と固定の行の高さで背景とすき間を描くので、上端と
            // ベースラインがどの行も同じ間隔・同じ位置になることを、全サイズで確かめる。
            for size in 10..=36_u32 {
                let style = TextStyle::new(f64::from(size), 4, true);
                let height = style.metrics.height;
                // デリゲートなしの等幅フォントだけの行が、TextKit の本来の位置。そろえても動かさない。
                let natural = Laid::new(&style, &["abc"], false).location(0).y;
                let laid = Laid::new(&style, &MIXED_LINES, true);
                for (row, (top, baseline)) in
                    (0_u32..).zip(tops(&laid).into_iter().zip(baselines(&laid)))
                {
                    assert!(
                        near(top, height * f64::from(row)),
                        "{size}pt の {row} 行目の上端: {top}"
                    );
                    assert!(
                        near(baseline, natural),
                        "{size}pt の {row} 行目のベースライン: {baseline} と {natural}"
                    );
                }
            }
        });
    }

    #[test]
    fn 行の前後の間隔があっても行の矩形は間隔と行の高さの和になり文字はその間に載る() {
        let metrics = LineMetrics {
            height: 21.0,
            baseline: 16.0,
            text_height: 17.0,
        };
        // 14pt で、2 段のすき間の後の日本語の行に TextKit が提案する寸法（間隔 42 + 行 21 に、
        // ヒラギノの寸法の分 7 が足され、ベースラインも 1 下がる）。
        let mut fragment = NSRect::new(NSPoint::new(0.0, 100.0), NSSize::new(500.0, 70.0));
        let mut used = NSRect::new(NSPoint::new(0.0, 142.0), NSSize::new(80.0, 28.0));
        let mut baseline = 59.0;
        metrics.fix((42.0, 0.0), &mut fragment, &mut used, &mut baseline);
        assert_eq!(fragment.origin.y, 100.0);
        assert_eq!(fragment.size.height, 63.0);
        assert_eq!(used.origin.y, 142.0);
        assert_eq!(used.size.height, 21.0);
        assert_eq!(baseline, 58.0);

        // 最後の行の後ろのすき間（行の後の間隔）は、文字の下に入る。
        metrics.fix((0.0, 42.0), &mut fragment, &mut used, &mut baseline);
        assert_eq!(fragment.size.height, 63.0);
        assert_eq!(used.origin.y, 100.0);
        assert_eq!(baseline, 16.0);
    }
}
