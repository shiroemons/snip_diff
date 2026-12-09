//! 色の役割と色の対応表（設計書 5 章）。
//!
//! 描画命令は色の役割だけを持ち、色の値はこの 1 か所で決める。値は Monaco 0.54 の vs / vs-dark の
//! 既定値（`diffEditor.*` と `editorWhitespace.foreground`）。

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
        // 出典: 設計書 5 章の表（Monaco 0.54 の vs / vs-dark）と editorColorRegistry.js。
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
        ];
        for (role, light, dark) in expected {
            assert_eq!(palette(role), (light, dark), "{role:?} の色が違う");
        }
    }
}
