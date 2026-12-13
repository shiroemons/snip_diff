//! テーマの文字色の規則と、そこから作る syntect の `Theme`。

use std::str::FromStr as _;

use syntect::highlighting::{
    Color, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSettings,
};

/// sRGB の不透明な色。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Rgb {
    /// `0xrrggbb` の値から作る。
    #[must_use]
    pub const fn hex(value: u32) -> Self {
        let [_, red, green, blue] = value.to_be_bytes();
        Self { red, green, blue }
    }

    pub(super) const fn from_syntect(color: Color) -> Self {
        Self {
            red: color.r,
            green: color.g,
            blue: color.b,
        }
    }

    const fn to_syntect(self) -> Color {
        Color {
            r: self.red,
            g: self.green,
            b: self.blue,
            a: 0xff,
        }
    }
}

/// 文字色の規則 1 つ。`scopes` は TextMate のスコープのセレクタ（カンマ区切り）。
#[derive(Debug)]
pub(super) struct Rule {
    pub(super) scopes: &'static str,
    pub(super) foreground: u32,
}

/// テーマ 1 つ分の文字色の規則。
#[derive(Debug)]
pub(super) struct ThemeRules {
    /// どの規則にも当たらない文字の色（`editor.foreground`）。
    pub(super) default_foreground: u32,
    pub(super) rules: &'static [Rule],
}

impl ThemeRules {
    pub(super) const fn default_foreground(&self) -> Rgb {
        Rgb::hex(self.default_foreground)
    }

    /// syntect の `Theme` にする。セレクタを読めない規則は捨てる（生成した規則がすべて読めることは
    /// テストで確かめる）。
    pub(super) fn to_theme(&self) -> Theme {
        let scopes = self
            .rules
            .iter()
            .filter_map(|rule| {
                let scope = ScopeSelectors::from_str(rule.scopes).ok()?;
                Some(ThemeItem {
                    scope,
                    style: StyleModifier {
                        foreground: Some(Rgb::hex(rule.foreground).to_syntect()),
                        background: None,
                        font_style: None,
                    },
                })
            })
            .collect();
        Theme {
            settings: ThemeSettings {
                foreground: Some(self.default_foreground().to_syntect()),
                ..ThemeSettings::default()
            },
            scopes,
            ..Theme::default()
        }
    }
}
