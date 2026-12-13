//! 制御文字の記号（設計書 2.1・5 章）。
//!
//! TextKit は制御文字を幅 0 で置き、U+0085・U+2028・U+2029 では改行する。core の行の区切りは LF だけなので、
//! レイアウトのデリゲートでこれらを改行させず、core の `control_glyph` が記号を返す文字には記号の幅の箱を取る
//! （`NSControlCharacterAction::Whitespace` と、箱の大きさを返す `boundingBoxForControlGlyph`）。記号はテキスト
//! ビューが文字を描いた後に、その箱に描く。
//!
//! 双方向の書式制御文字（U+202E など）の並べ替えは、TextKit が文字列から求めるので、記号に置き換えても止まら
//! ない（Monaco は DOM に制御文字を書かないので並べ替えない）。名札と枠で文字があることを示す。

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2_app_kit::{
    NSBezierPath, NSColor, NSControlCharacterAction, NSFont, NSLayoutManager, NSTextContainer,
    NSTextView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use snipdiff_core::unicode::{BOM, ControlGlyph, control_glyph};

use crate::colors::Rgba;
use crate::ffi;

/// 制御文字の記号の描き方。書式（`TextStyle`）から作り、レイアウトのデリゲートとテキストビューに写す。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ControlStyle {
    /// 設定の renderControlCharacters。
    pub(crate) render: bool,
    /// 1 桁の幅（pt）。
    pub(crate) column_width: f64,
    /// 本文の文字の大きさ（pt）。
    pub(crate) font_size: f64,
}

/// 記号のフォント。Control Pictures（U+2400 台）は等幅フォントになく、代わりのフォントが環境で変わらない
/// よう固定する（設計書 5 章）。
const SYMBOL_FONT: &str = "AppleSymbols";

/// テキストの位置 `index` の UTF-16 の単位 `unit` の代わりに描く記号。
fn glyph_for(unit: u16, index: usize, style: ControlStyle) -> Option<ControlGlyph> {
    // テキストの先頭の BOM は、Monaco がモデルを作るときに取り除くので描かない。
    if index == 0 && unit == BOM {
        return None;
    }
    control_glyph(unit, style.render)
}

/// TextKit が制御文字に提案した動作 `proposed` を、記号を描く文字なら箱を取る動作に替える。
pub(crate) fn action(
    layout: &NSLayoutManager,
    style: ControlStyle,
    proposed: NSControlCharacterAction,
    index: usize,
) -> NSControlCharacterAction {
    let glyph =
        ffi::line_layout::unit_at(layout, index).and_then(|unit| glyph_for(unit, index, style));
    if glyph.is_some() {
        NSControlCharacterAction::Whitespace
    } else {
        proposed
    }
}

/// 記号の箱（行の矩形の中の座標）。横はグリフの位置から記号の桁数の分。
pub(crate) fn bounding_box(
    layout: &NSLayoutManager,
    style: ControlStyle,
    proposed: NSRect,
    position: NSPoint,
    index: usize,
) -> NSRect {
    let columns = ffi::line_layout::unit_at(layout, index)
        .and_then(|unit| glyph_for(unit, index, style))
        .map_or(0, ControlGlyph::columns);
    NSRect::new(
        NSPoint::new(position.x, 0.0),
        NSSize::new(
            f64::from(columns) * style.column_width,
            proposed.size.height,
        ),
    )
}

thread_local! {
    /// 記号の背景の色（Monaco の `mtkcontrol`。外観によらない）。メインスレッドだけで使う。
    static BACKGROUND: OnceCell<Retained<NSColor>> = const { OnceCell::new() };
}

/// テキストビューが文字を描いた後に、`dirty` に掛かる制御文字の記号を描く。
pub(crate) fn draw(
    view: &NSTextView,
    layout: &NSLayoutManager,
    container: &NSTextContainer,
    style: ControlStyle,
    dirty: NSRect,
) {
    let origin = view.textContainerOrigin();
    let rect = NSRect::new(
        NSPoint::new(dirty.origin.x - origin.x, dirty.origin.y - origin.y),
        dirty.size,
    );
    // まだレイアウトしていない所は描かれないので、レイアウトを足さずに引く。
    let glyphs =
        layout.glyphRangeForBoundingRectWithoutAdditionalLayout_inTextContainer(rect, container);
    let chars = ffi::diff_layout::char_range_for_glyphs(layout, glyphs);
    if chars.length == 0 {
        return;
    }
    let units = ffi::appkit::copy_utf16_range(&view.string(), chars);
    for (index, unit) in (chars.location..).zip(units) {
        let Some(glyph) = glyph_for(unit, index, style) else {
            continue;
        };
        if let Some(frame) = crate::unicode::char_frame(view, layout, container, index..index + 1) {
            draw_glyph(glyph, frame, style);
        }
    }
}

/// 記号 1 つを箱 `frame` に描く。Control Pictures と名札は Monaco の `mtkcontrol` と同じく白い文字に暗い赤の
/// 背景、U+FFFD は本文と同じ色で描く。
fn draw_glyph(glyph: ControlGlyph, frame: NSRect, style: ControlStyle) {
    let (font, color) = match glyph {
        ControlGlyph::Picture(_) => (
            NSFont::fontWithName_size(&NSString::from_str(SYMBOL_FONT), style.font_size)
                .unwrap_or_else(|| ffi::appkit::monospaced_font(style.font_size)),
            NSColor::whiteColor(),
        ),
        ControlGlyph::CodeLabel(_) => (
            ffi::appkit::monospaced_font(style.font_size),
            NSColor::whiteColor(),
        ),
        ControlGlyph::Replacement => (
            ffi::appkit::monospaced_font(style.font_size),
            NSColor::textColor(),
        ),
    };
    if glyph != ControlGlyph::Replacement {
        BACKGROUND.with(|color| {
            color
                .get_or_init(|| {
                    ffi::color::dynamic_color(MTK_CONTROL_BACKGROUND, MTK_CONTROL_BACKGROUND)
                })
                .setFill();
        });
        NSBezierPath::fillRect(frame);
    }
    let text = NSString::from_str(&glyph.text());
    let mut attributes = ffi::appkit::font_attributes(&font, &color);
    let mut size = ffi::appkit::string_size(&text, &attributes);
    // 代わりのフォントの記号は 1 桁より広いことがあるので、箱に収まるまで縮める。
    if size.width > frame.size.width && size.width > 0.0 {
        let scaled = font.pointSize() * frame.size.width / size.width;
        let font = font.fontWithSize(scaled);
        attributes = ffi::appkit::font_attributes(&font, &color);
        size = ffi::appkit::string_size(&text, &attributes);
    }
    ffi::appkit::draw_string(
        &text,
        NSPoint::new(
            frame.origin.x + (frame.size.width - size.width) / 2.0,
            frame.origin.y + (frame.size.height - size.height) / 2.0,
        ),
        &attributes,
    );
}

/// Monaco の `.mtkcontrol` の背景（rgb(150, 0, 0)）。
const MTK_CONTROL_BACKGROUND: Rgba = Rgba {
    red: 150,
    green: 0,
    blue: 0,
    alpha: 0xFF,
};

#[cfg(test)]
mod tests {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::NSTextStorage;

    use super::*;
    use crate::ffi::line_layout::LineLayoutDelegate;
    use crate::text_style::TextStyle;

    /// `text` を入力ペインと同じ書式とデリゲートで並べた結果。
    struct Laid {
        layout: Retained<NSLayoutManager>,
        /// 1 桁の幅。
        column: f64,
        _storage: Retained<NSTextStorage>,
        container: Retained<NSTextContainer>,
        _delegate: Retained<LineLayoutDelegate>,
    }

    impl Laid {
        fn new(text: &str, render: bool) -> Self {
            let style = TextStyle::new(14.0, 4, render);
            let units: Vec<u16> = text.encode_utf16().collect();
            let storage = NSTextStorage::new();
            storage.setAttributedString(&ffi::appkit::attributed_string(&units, &style.attributes));
            let layout = NSLayoutManager::new();
            let delegate = LineLayoutDelegate::new(&style);
            layout.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            let container = NSTextContainer::new();
            container.setSize(NSSize::new(f64::MAX, f64::MAX));
            layout.addTextContainer(&container);
            storage.addLayoutManager(&layout);
            layout.ensureLayoutForTextContainer(&container);
            Self {
                layout,
                column: style.digit_width,
                _storage: storage,
                container,
                _delegate: delegate,
            }
        }

        /// 文字 `index` の左端の x（行の矩形の中）。
        fn x(&self, index: usize) -> f64 {
            let glyph = self.layout.glyphIndexForCharacterAtIndex(index);
            self.layout.locationForGlyphAtIndex(glyph).x
        }

        /// 文字 `index` の行の上端。
        fn line_top(&self, index: usize) -> f64 {
            let glyph = self.layout.glyphIndexForCharacterAtIndex(index);
            ffi::diff_layout::line_fragment_rect(&self.layout, glyph)
                .origin
                .y
        }

        /// `a`・文字 1 つ・`b` と並べたときの、間の文字の幅を桁で数える。行の幅から数えるので、双方向の
        /// 書式制御文字が後ろの文字を並べ替えても数えられる。
        fn columns_between(&self) -> f64 {
            let used = self
                .layout
                .usedRectForTextContainer(&self.container)
                .size
                .width;
            let padding = self.container.lineFragmentPadding();
            (used - padding - padding) / self.column - 2.0
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn 改行扱いの文字でも行を分けず_設定によらず記号の_1_桁を取る() {
        crate::test_support::with_appkit(|| {
            for render in [true, false] {
                for separator in ['\u{0085}', '\u{2028}', '\u{2029}'] {
                    let laid = Laid::new(&format!("a{separator}b"), render);
                    assert!(
                        near(laid.line_top(0), laid.line_top(2)),
                        "U+{:04X} で改行した",
                        u32::from(separator)
                    );
                    assert!(
                        near(laid.columns_between(), 1.0),
                        "U+{:04X}",
                        u32::from(separator)
                    );
                }
            }
        });
    }

    #[test]
    fn c0_制御文字と_del_は表示するときだけ記号の_1_桁を取る() {
        crate::test_support::with_appkit(|| {
            for control in ['\u{0001}', '\u{001B}', '\u{007F}'] {
                assert!(near(
                    Laid::new(&format!("a{control}b"), true).columns_between(),
                    1.0
                ));
                assert!(near(
                    Laid::new(&format!("a{control}b"), false).columns_between(),
                    0.0
                ));
            }
            // NUL は表示しないときも U+FFFD で描く（Monaco と同じ）。
            assert!(near(Laid::new("a\u{0000}b", false).columns_between(), 1.0));
        });
    }

    #[test]
    fn 双方向の書式制御文字は表示するときだけ名札の_8_桁を取る() {
        crate::test_support::with_appkit(|| {
            for control in ['\u{202E}', '\u{200E}', '\u{2066}', '\u{061C}'] {
                assert!(near(
                    Laid::new(&format!("a{control}b"), true).columns_between(),
                    8.0
                ));
                assert!(near(
                    Laid::new(&format!("a{control}b"), false).columns_between(),
                    0.0
                ));
            }
        });
    }

    #[test]
    fn 先頭の_bom_は描かず_途中の_u_feff_は記号の_1_桁を取る() {
        crate::test_support::with_appkit(|| {
            let laid = Laid::new("\u{FEFF}ab", true);
            assert!(near(laid.x(1), laid.x(0)));
            assert!(near(Laid::new("a\u{FEFF}b", true).columns_between(), 1.0));
        });
    }

    #[test]
    fn 改行とタブとゼロ幅スペースは今までどおり() {
        crate::test_support::with_appkit(|| {
            let laid = Laid::new("a\nb", true);
            assert!(laid.line_top(2) > laid.line_top(0));
            // タブは次のタブ位置（4 桁）まで。
            let tab = Laid::new("a\tb", true);
            assert!(near((tab.x(2) - tab.x(0)) / tab.column, 4.0));
            assert!(near(Laid::new("a\u{200B}b", true).columns_between(), 0.0));
        });
    }
}
