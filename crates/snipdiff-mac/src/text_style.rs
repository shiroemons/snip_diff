//! 入力ペインと差分ビューで共通の文字の見た目（設計書 5 章）。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSFont, NSLayoutManager, NSMutableParagraphStyle, NSParagraphStyle};
use objc2_foundation::{NSArray, NSAttributedStringKey, NSDictionary};

use crate::ffi;

/// フォントサイズの既定値（現行の設定 `fontSize` の既定値と同じ）。
pub(crate) const DEFAULT_FONT_SIZE: f64 = 14.0;

/// 行の高さ。フォントサイズ × 1.5 を整数に丸める（Monaco の macOS の既定と同じ）。
pub(crate) fn line_height(font_size: f64) -> f64 {
    (font_size * 1.5).round()
}

/// 全ペインで共有する文字の見た目。行の高さは全ペインで同じ値にし、左右の行の y をそろえる。
#[derive(Debug)]
pub(crate) struct TextStyle {
    pub(crate) font: Retained<NSFont>,
    pub(crate) paragraph: Retained<NSParagraphStyle>,
    pub(crate) attributes: Retained<NSDictionary<NSAttributedStringKey, AnyObject>>,
    pub(crate) line_height: f64,
}

impl TextStyle {
    /// `tab_size` はタブ位置の間隔（桁）。0 は 1 として扱う（core の空白の印と同じ）。
    pub(crate) fn new(font_size: f64, tab_size: u32) -> Self {
        let font = ffi::appkit::monospaced_font(font_size);
        let height = line_height(font_size);
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setMinimumLineHeight(height);
        paragraph.setMaximumLineHeight(height);
        // タブは tab_size 桁ごとに止める（Monaco と同じ）。AppKit の既定は 28pt ごとの
        // タブ位置で、桁とずれる（14pt の等幅で約 3.3 桁）。
        paragraph.setTabStops(Some(&NSArray::new()));
        paragraph
            .setDefaultTabInterval(f64::from(tab_size.max(1)) * font.maximumAdvancement().width);
        let paragraph = Retained::into_super(paragraph);
        // 行の高さを広げた分は文字の上に入るので、その半分だけベースラインを上げて、
        // 文字を行の中央に置く。
        let natural = NSLayoutManager::new().defaultLineHeightForFont(&font);
        let baseline_offset = ((height - natural) / 2.0).max(0.0);
        let attributes = ffi::appkit::text_attributes(&font, &paragraph, baseline_offset);
        Self {
            font,
            paragraph,
            attributes,
            line_height: height,
        }
    }
}

#[cfg(test)]
mod tests {
    use objc2_app_kit::{NSTextContainer, NSTextStorage};
    use objc2_foundation::NSSize;

    use super::*;

    #[test]
    fn 行の高さはフォントサイズの_1_5_倍を丸めた値() {
        assert_eq!(line_height(14.0), 21.0);
        assert_eq!(line_height(13.0), 20.0);
        assert_eq!(line_height(10.0), 15.0);
    }

    /// 各行の最後の文字 `x` の横の位置を、実際にレイアウトして求める。
    fn last_char_x(style: &TextStyle, lines: &[&str]) -> Vec<f64> {
        let text = lines.join("\n");
        let units: Vec<u16> = text.encode_utf16().collect();
        let storage = NSTextStorage::new();
        storage.setAttributedString(&ffi::appkit::attributed_string(&units, &style.attributes));
        let layout = NSLayoutManager::new();
        let container = NSTextContainer::new();
        container.setSize(NSSize::new(f64::MAX, f64::MAX));
        layout.addTextContainer(&container);
        storage.addLayoutManager(&layout);
        layout.ensureLayoutForTextContainer(&container);
        let mut start = 0;
        lines
            .iter()
            .map(|line| {
                let end = start + line.encode_utf16().count();
                start = end + 1;
                let glyph = layout.glyphIndexForCharacterAtIndex(end - 1);
                layout.locationForGlyphAtIndex(glyph).x
            })
            .collect()
    }

    #[test]
    fn タブは_tab_size_桁ごとに止まり空白で字下げした位置とそろう() {
        let style = TextStyle::new(DEFAULT_FONT_SIZE, 4);
        let x = last_char_x(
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
        );
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        assert!(near(x[0], x[1]), "タブ 1 つと空白 4 つ: {x:?}");
        assert!(
            near(x[2], x[1]),
            "空白 2 つの後のタブは 4 桁目で止まる: {x:?}"
        );
        assert!(near(x[3], x[4]), "タブ 2 つと空白 8 つ: {x:?}");
        assert!(near(x[5], x[6]), "5 文字の後のタブは 8 桁目で止まる: {x:?}");
    }
}
