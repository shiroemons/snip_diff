//! 色の役割と色の対応表（設計書 5 章）。
//!
//! 描画命令は色の役割だけを持ち、色の値はこの 1 か所で決める。値は Monaco 0.54 の vs / vs-dark の
//! 既定値（`diffEditor.*` と `editorWhitespace.foreground` と `editorLineNumber.foreground` と
//! `foreground`）。

use objc2::rc::Retained;
use objc2_app_kit::NSColor;
use snipdiff_core::view::ColorRole;

use crate::ffi;

/// sRGB の色。各成分と不透明度は 0〜255。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rgba {
    pub(crate) red: u8,
    pub(crate) green: u8,
    pub(crate) blue: u8,
    pub(crate) alpha: u8,
}

impl Rgba {
    /// `#rrggbbaa` の値から作る。
    const fn hex(value: u32) -> Self {
        let [red, green, blue, alpha] = value.to_be_bytes();
        Self {
            red,
            green,
            blue,
            alpha,
        }
    }
}

/// 役割ごとの（ライト, ダーク）の色。
pub(crate) const fn palette(role: ColorRole) -> (Rgba, Rgba) {
    match role {
        // rgba(155, 185, 85, 0.2)。不透明度 0.2 は 51 / 255。
        ColorRole::InsertedLineBackground => (Rgba::hex(0x9bb9_5533), Rgba::hex(0x9bb9_5533)),
        // 削除は行も文字も #ff000033（rgba(255, 0, 0, 0.2)）。
        ColorRole::RemovedLineBackground | ColorRole::RemovedTextBackground => {
            (Rgba::hex(0xff00_0033), Rgba::hex(0xff00_0033))
        }
        ColorRole::InsertedTextBackground => (Rgba::hex(0x9ccc_2c40), Rgba::hex(0x9ccc_2c33)),
        ColorRole::DiagonalFill => (Rgba::hex(0x2222_2233), Rgba::hex(0xcccc_cc33)),
        ColorRole::Whitespace => (Rgba::hex(0x3333_3333), Rgba::hex(0xe3e4_e229)),
        ColorRole::LineNumber => (Rgba::hex(0x2378_93ff), Rgba::hex(0x8585_85ff)),
        // 帯の文字は diffEditor.unchangedRegionForeground（既定は foreground）。背景の
        // unchangedRegionBackground は sideBar.background を指すが、Monaco 単体にはその色がなく
        // 透明になる（現行の見た目）ので、背景は塗らない。
        ColorRole::FoldBand => (Rgba::hex(0x6161_61ff), Rgba::hex(0xcccc_ccff)),
        // Compact は現行の DiffEditor.css の色で、ライトとダークで同じ。空行は不透明度を下げた 40。
        ColorRole::CompactInsertedText => (Rgba::hex(0x3fb9_5080), Rgba::hex(0x3fb9_5080)),
        ColorRole::CompactRemovedText => (Rgba::hex(0xf851_4980), Rgba::hex(0xf851_4980)),
        ColorRole::CompactInsertedEmptyLine => (Rgba::hex(0x3fb9_5040), Rgba::hex(0x3fb9_5040)),
        ColorRole::CompactRemovedEmptyLine => (Rgba::hex(0xf851_4940), Rgba::hex(0xf851_4940)),
    }
}

/// 役割ごとの色。外観に追従する `NSColor` を起動時に 1 回だけ作り、描画のたびに使い回す。
#[derive(Debug)]
pub(crate) struct Palette {
    inserted_line: Retained<NSColor>,
    removed_line: Retained<NSColor>,
    inserted_text: Retained<NSColor>,
    removed_text: Retained<NSColor>,
    diagonal_fill: Retained<NSColor>,
    whitespace: Retained<NSColor>,
    line_number: Retained<NSColor>,
    fold_band: Retained<NSColor>,
    compact_inserted_text: Retained<NSColor>,
    compact_removed_text: Retained<NSColor>,
    compact_inserted_empty_line: Retained<NSColor>,
    compact_removed_empty_line: Retained<NSColor>,
    fold_band_shadow: Retained<NSColor>,
}

impl Palette {
    pub(crate) fn new() -> Self {
        let make = |role| {
            let (light, dark) = palette(role);
            ffi::color::dynamic_color(light, dark)
        };
        Self {
            inserted_line: make(ColorRole::InsertedLineBackground),
            removed_line: make(ColorRole::RemovedLineBackground),
            inserted_text: make(ColorRole::InsertedTextBackground),
            removed_text: make(ColorRole::RemovedTextBackground),
            diagonal_fill: make(ColorRole::DiagonalFill),
            whitespace: make(ColorRole::Whitespace),
            line_number: make(ColorRole::LineNumber),
            fold_band: make(ColorRole::FoldBand),
            compact_inserted_text: make(ColorRole::CompactInsertedText),
            compact_removed_text: make(ColorRole::CompactRemovedText),
            compact_inserted_empty_line: make(ColorRole::CompactInsertedEmptyLine),
            compact_removed_empty_line: make(ColorRole::CompactRemovedEmptyLine),
            fold_band_shadow: ffi::color::dynamic_color(FOLD_BAND_SHADOW.0, FOLD_BAND_SHADOW.1),
        }
    }

    pub(crate) fn color(&self, role: ColorRole) -> &NSColor {
        match role {
            ColorRole::InsertedLineBackground => &self.inserted_line,
            ColorRole::RemovedLineBackground => &self.removed_line,
            ColorRole::InsertedTextBackground => &self.inserted_text,
            ColorRole::RemovedTextBackground => &self.removed_text,
            ColorRole::DiagonalFill => &self.diagonal_fill,
            ColorRole::Whitespace => &self.whitespace,
            ColorRole::LineNumber => &self.line_number,
            ColorRole::FoldBand => &self.fold_band,
            ColorRole::CompactInsertedText => &self.compact_inserted_text,
            ColorRole::CompactRemovedText => &self.compact_removed_text,
            ColorRole::CompactInsertedEmptyLine => &self.compact_inserted_empty_line,
            ColorRole::CompactRemovedEmptyLine => &self.compact_removed_empty_line,
        }
    }

    /// 折りたたみの帯の上下の縁の影の色。
    pub(crate) fn fold_band_shadow(&self) -> &NSColor {
        &self.fold_band_shadow
    }
}

/// 折りたたみの帯の縁の影（ライト, ダーク）。Monaco の `diffEditor.unchangedRegionShadow`。
const FOLD_BAND_SHADOW: (Rgba, Rgba) = (Rgba::hex(0x7373_73bf), Rgba::hex(0x0000_00ff));

/// ステータスバーの追加の行数の文字色（ライト, ダーク）。現行の index.css の `--diff-add-text`。
const STAT_ADDED: (Rgba, Rgba) = (Rgba::hex(0x1163_29ff), Rgba::hex(0x3fb9_50ff));
/// ステータスバーの削除の行数の文字色（ライト, ダーク）。現行の index.css の `--diff-del-text`。
const STAT_REMOVED: (Rgba, Rgba) = (Rgba::hex(0x8207_1eff), Rgba::hex(0xf851_49ff));

pub(crate) fn stat_added() -> Retained<NSColor> {
    ffi::color::dynamic_color(STAT_ADDED.0, STAT_ADDED.1)
}

pub(crate) fn stat_removed() -> Retained<NSColor> {
    ffi::color::dynamic_color(STAT_REMOVED.0, STAT_REMOVED.1)
}

/// overview ruler の色（ライト, ダーク）。Monaco 0.54 の差分エディタの既定値。帯は
/// `diffEditor.insertedTextBackground`・`removedTextBackground` の不透明度を 2 倍にした色
/// （`OverviewRulerFeature`）、背景は style.css の `.diffOverview`、つまみは `scrollbarSlider.*`。
const OVERVIEW_INSERTED: (Rgba, Rgba) = (Rgba::hex(0x9ccc_2c80), Rgba::hex(0x9ccc_2c66));
const OVERVIEW_REMOVED: (Rgba, Rgba) = (Rgba::hex(0xff00_0066), Rgba::hex(0xff00_0066));
/// rgba(0, 0, 0, 0.03) と rgba(255, 255, 255, 0.01)。不透明度は 8 / 255 と 3 / 255。
const OVERVIEW_BACKGROUND: (Rgba, Rgba) = (Rgba::hex(0x0000_0008), Rgba::hex(0xffff_ff03));
const OVERVIEW_SLIDER: (Rgba, Rgba) = (Rgba::hex(0x6464_6466), Rgba::hex(0x7979_7966));
const OVERVIEW_SLIDER_HOVER: (Rgba, Rgba) = (Rgba::hex(0x6464_64b3), Rgba::hex(0x6464_64b3));
const OVERVIEW_SLIDER_ACTIVE: (Rgba, Rgba) = (Rgba::hex(0x0000_0099), Rgba::hex(0xbfbf_bf66));

/// overview ruler の色。外観に追従する。
#[derive(Debug)]
pub(crate) struct OverviewColors {
    pub(crate) inserted: Retained<NSColor>,
    pub(crate) removed: Retained<NSColor>,
    pub(crate) background: Retained<NSColor>,
    pub(crate) slider: Retained<NSColor>,
    pub(crate) slider_hover: Retained<NSColor>,
    pub(crate) slider_active: Retained<NSColor>,
}

impl OverviewColors {
    pub(crate) fn new() -> Self {
        let make = |(light, dark): (Rgba, Rgba)| ffi::color::dynamic_color(light, dark);
        Self {
            inserted: make(OVERVIEW_INSERTED),
            removed: make(OVERVIEW_REMOVED),
            background: make(OVERVIEW_BACKGROUND),
            slider: make(OVERVIEW_SLIDER),
            slider_hover: make(OVERVIEW_SLIDER_HOVER),
            slider_active: make(OVERVIEW_SLIDER_ACTIVE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> Rgba {
        Rgba {
            red,
            green,
            blue,
            alpha,
        }
    }

    #[test]
    fn 色の値は_monaco_の既定値と同じ() {
        // 出典: 設計書 5 章の表（Monaco 0.54 の vs / vs-dark）と editorColorRegistry.js・baseColors.js。
        let expected = [
            (
                ColorRole::InsertedLineBackground,
                rgba(155, 185, 85, 51),
                rgba(155, 185, 85, 51),
            ),
            (
                ColorRole::RemovedLineBackground,
                rgba(255, 0, 0, 51),
                rgba(255, 0, 0, 51),
            ),
            (
                ColorRole::InsertedTextBackground,
                rgba(0x9c, 0xcc, 0x2c, 0x40),
                rgba(0x9c, 0xcc, 0x2c, 0x33),
            ),
            (
                ColorRole::RemovedTextBackground,
                rgba(0xff, 0, 0, 0x33),
                rgba(0xff, 0, 0, 0x33),
            ),
            (
                ColorRole::DiagonalFill,
                rgba(0x22, 0x22, 0x22, 0x33),
                rgba(0xcc, 0xcc, 0xcc, 0x33),
            ),
            (
                ColorRole::Whitespace,
                rgba(0x33, 0x33, 0x33, 0x33),
                rgba(0xe3, 0xe4, 0xe2, 0x29),
            ),
            (
                ColorRole::LineNumber,
                rgba(0x23, 0x78, 0x93, 0xff),
                rgba(0x85, 0x85, 0x85, 0xff),
            ),
            (
                ColorRole::FoldBand,
                rgba(0x61, 0x61, 0x61, 0xff),
                rgba(0xcc, 0xcc, 0xcc, 0xff),
            ),
        ];
        for (role, light, dark) in expected {
            assert_eq!(palette(role), (light, dark), "{role:?} の色が違う");
        }
        // diffEditor.unchangedRegionShadow（registrations.contribution.js）。
        assert_eq!(
            FOLD_BAND_SHADOW,
            (rgba(0x73, 0x73, 0x73, 0xbf), rgba(0, 0, 0, 0xff))
        );
    }

    #[test]
    fn compact_の色は現行の_css_と同じ() {
        // 出典: 現行の app/renderer/features/diff/DiffEditor.css の .compact-diff-*（ライト・ダーク共通）。
        let expected = [
            (ColorRole::CompactInsertedText, rgba(0x3f, 0xb9, 0x50, 0x80)),
            (ColorRole::CompactRemovedText, rgba(0xf8, 0x51, 0x49, 0x80)),
            (
                ColorRole::CompactInsertedEmptyLine,
                rgba(0x3f, 0xb9, 0x50, 0x40),
            ),
            (
                ColorRole::CompactRemovedEmptyLine,
                rgba(0xf8, 0x51, 0x49, 0x40),
            ),
        ];
        for (role, color) in expected {
            assert_eq!(palette(role), (color, color), "{role:?} の色が違う");
        }
    }

    #[test]
    fn 統計の色は現行の_css_と同じ() {
        // 出典: 現行の app/renderer/styles/index.css の --diff-add-text と --diff-del-text。
        assert_eq!(
            STAT_ADDED,
            (rgba(0x11, 0x63, 0x29, 0xff), rgba(0x3f, 0xb9, 0x50, 0xff))
        );
        assert_eq!(
            STAT_REMOVED,
            (rgba(0x82, 0x07, 0x1e, 0xff), rgba(0xf8, 0x51, 0x49, 0xff))
        );
    }
}
