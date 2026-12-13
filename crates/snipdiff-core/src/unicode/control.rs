//! 制御文字の表示用の記号（設計書 5 章の前景）。Monaco 0.54 の renderControlCharacters と同じ対象と記号にする
//! （vs/editor/common/viewLayout/viewLineRenderer.js の `renderLine` の文字ごとの置き換えと `isControlCharacter`）。
//!
//! Monaco はこの記号の部分を別のトークン（`mtkcontrol`）にし、白い文字・暗い赤（rgb(150, 0, 0)）の背景で描く
//! （viewLines.css）。

/// 制御文字の代わりに描くもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlGlyph {
    /// Control Pictures の 1 文字（NUL は U+2400 の ␀、U+0001〜U+001F は U+2401〜U+241F、DEL は U+2421 の ␡）。
    Picture(char),
    /// 双方向の書式制御文字の「[U+202E]」の形の名札。Monaco はこれを 8 文字分の幅で描く。
    CodeLabel(u16),
    /// U+FFFD（REPLACEMENT CHARACTER）。
    Replacement,
}

impl ControlGlyph {
    /// 描く文字列。
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::Picture(picture) => picture.to_string(),
            Self::CodeLabel(unit) => format!("[U+{unit:04X}]"),
            Self::Replacement => '\u{FFFD}'.to_string(),
        }
    }

    /// 占める列の数（Monaco の `charWidth`）。
    #[must_use]
    pub const fn columns(self) -> u32 {
        match self {
            Self::CodeLabel(_) => 8,
            Self::Picture(_) | Self::Replacement => 1,
        }
    }
}

/// UTF-16 の単位の代わりに描くもの。描き換えない単位は `None`。
///
/// `render_control_characters` は設定の `renderControlCharacters`。U+FEFF・U+2028・U+2029・U+0085 は、Monaco が
/// 設定によらず U+FFFD にする（改行させずに記号で描く。設計書 2.1 節）。ただしテキストの先頭の U+FEFF は BOM で、
/// Monaco はモデルを作るときに取り除くので描かない（呼び出し側で除く。[`super::BOM`]）。
///
/// タブは空白の表示（`view::line_whitespace`）で描き、LF は行の区切りで行の中に現れないので、ここでは扱わない。
#[must_use]
pub fn control_glyph(unit: u16, render_control_characters: bool) -> Option<ControlGlyph> {
    match unit {
        0x0009 | 0x000A => None,
        // 設定がオフのときの NUL は、Monaco が HTML の「&#00;」として書き、ブラウザーが U+FFFD に置き換える。
        0x0000 if !render_control_characters => Some(ControlGlyph::Replacement),
        0xFEFF | 0x2028 | 0x2029 | 0x0085 => Some(ControlGlyph::Replacement),
        _ if !render_control_characters => None,
        0x0000..=0x001F => char::from_u32(0x2400 + u32::from(unit)).map(ControlGlyph::Picture),
        0x007F => Some(ControlGlyph::Picture('\u{2421}')),
        _ if is_monaco_control_character(u32::from(unit)) => Some(ControlGlyph::CodeLabel(unit)),
        _ => None,
    }
}

/// Monaco の `isControlCharacter`: タブ以外の C0 制御文字、DEL、双方向の書式制御文字（U+202A〜202E・
/// U+2066〜2069・U+200E・U+200F・U+061C）。
pub(super) fn is_monaco_control_character(code_point: u32) -> bool {
    matches!(
        code_point,
        0x0000..=0x0008 | 0x000A..=0x001F | 0x007F | 0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c0_controls_become_control_pictures() {
        assert_eq!(
            control_glyph(0x0000, true),
            Some(ControlGlyph::Picture('\u{2400}'))
        );
        assert_eq!(
            control_glyph(0x0007, true),
            Some(ControlGlyph::Picture('\u{2407}'))
        );
        assert_eq!(
            control_glyph(0x001B, true),
            Some(ControlGlyph::Picture('\u{241B}'))
        );
        assert_eq!(
            control_glyph(0x001F, true),
            Some(ControlGlyph::Picture('\u{241F}'))
        );
        assert_eq!(
            control_glyph(0x007F, true),
            Some(ControlGlyph::Picture('\u{2421}'))
        );
        for unit in (0x0000..=0x001F).chain([0x007F]) {
            let glyph = control_glyph(unit, true);
            if unit == 0x09 || unit == 0x0A {
                assert_eq!(glyph, None, "U+{unit:04X}");
            } else {
                assert!(
                    matches!(glyph, Some(ControlGlyph::Picture(_))),
                    "U+{unit:04X}"
                );
                assert_eq!(glyph.map(ControlGlyph::columns), Some(1), "U+{unit:04X}");
            }
        }
    }

    #[test]
    fn bidi_controls_become_code_labels() {
        for unit in [0x202A, 0x202E, 0x2066, 0x2069, 0x200E, 0x200F, 0x061C] {
            let glyph = control_glyph(unit, true).expect("記号がない");
            assert_eq!(glyph, ControlGlyph::CodeLabel(unit));
            assert_eq!(glyph.columns(), 8);
        }
        assert_eq!(
            control_glyph(0x202E, true)
                .map(ControlGlyph::text)
                .as_deref(),
            Some("[U+202E]")
        );
        assert_eq!(
            control_glyph(0x061C, true)
                .map(ControlGlyph::text)
                .as_deref(),
            Some("[U+061C]")
        );
    }

    #[test]
    fn line_breaking_characters_become_replacements_regardless_of_the_setting() {
        for unit in [0xFEFF, 0x2028, 0x2029, 0x0085] {
            assert_eq!(control_glyph(unit, true), Some(ControlGlyph::Replacement));
            assert_eq!(control_glyph(unit, false), Some(ControlGlyph::Replacement));
        }
        assert_eq!(ControlGlyph::Replacement.text(), "\u{FFFD}");
    }

    #[test]
    fn other_characters_stay_when_the_setting_is_off() {
        assert_eq!(
            control_glyph(0x0000, false),
            Some(ControlGlyph::Replacement)
        );
        for unit in [0x0001, 0x001B, 0x007F, 0x202E, 0x200B, 0x0041, 0x3042] {
            assert_eq!(control_glyph(unit, false), None, "U+{unit:04X}");
        }
        // 制御文字でない文字は、設定がオンでも描き換えない。
        for unit in [0x0020, 0x0041, 0x0080, 0x200B, 0x3000] {
            assert_eq!(control_glyph(unit, true), None, "U+{unit:04X}");
        }
    }
}
