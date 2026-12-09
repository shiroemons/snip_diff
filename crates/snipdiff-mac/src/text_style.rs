//! 入力ペインと差分ビューで共通の文字の見た目（設計書 5 章）。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSFont, NSLayoutManager, NSMutableParagraphStyle, NSParagraphStyle};
use objc2_foundation::{NSAttributedStringKey, NSDictionary};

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
    pub(crate) fn new(font_size: f64) -> Self {
        let font = ffi::appkit::monospaced_font(font_size);
        let height = line_height(font_size);
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setMinimumLineHeight(height);
        paragraph.setMaximumLineHeight(height);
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
    use super::*;

    #[test]
    fn 行の高さはフォントサイズの_1_5_倍を丸めた値() {
        assert_eq!(line_height(14.0), 21.0);
        assert_eq!(line_height(13.0), 20.0);
        assert_eq!(line_height(10.0), 15.0);
    }
}
