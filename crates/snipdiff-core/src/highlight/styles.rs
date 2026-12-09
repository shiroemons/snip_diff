//! 文字色の組（ライト, ダーク）に振る ID と、スコープの並びから ID を引く表（設計書 5 章「ハイライトの色」）。
//!
//! 解析の結果は、スコープの並びをライト・ダークの両テーマで解決した文字色の組を ID で持つ。
//! 決まった列挙にしないのは、ライトとダークの規則が 1 対 1 に対応しておらず、列挙に寄せると
//! 片方のテーマで色の区別が消えるため。組で持てば区別は消えず、ID の数も数十で済む。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syntect::highlighting::Highlighter;
use syntect::parsing::Scope;

use super::theme::{Rgb, ThemeRules};

/// 文字色の組の ID。`DEFAULT` は既定の文字色で、色の属性を付けない。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StyleId(pub u16);

impl StyleId {
    /// どの規則にも当たらない文字（両テーマとも既定の文字色）。
    pub const DEFAULT: Self = Self(0);

    #[must_use]
    pub const fn is_default(self) -> bool {
        self.0 == Self::DEFAULT.0
    }
}

/// ライトとダークの文字色の組。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StylePair {
    pub light: Rgb,
    pub dark: Rgb,
}

/// ID から文字色の組を引く表。ID は解析しながら振るので表は増えるだけで、振った ID の色は変わらない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleTable {
    /// 添字が ID。0 は既定の文字色の組。
    pairs: Vec<StylePair>,
}

impl StyleTable {
    /// ID の文字色の組。表にない ID なら `None`。
    #[must_use]
    pub fn pair(&self, id: StyleId) -> Option<StylePair> {
        self.pairs.get(usize::from(id.0)).copied()
    }

    /// 振った ID の数（`DEFAULT` を含む）。
    #[must_use]
    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    /// `DEFAULT` しかないか。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pairs.len() <= 1
    }
}

/// ライトとダークの両テーマで、スコープの並びの文字色を解決する。
#[derive(Debug)]
pub(super) struct Themes {
    light: syntect::highlighting::Theme,
    dark: syntect::highlighting::Theme,
    defaults: StylePair,
}

impl Themes {
    pub(super) fn new(light: &ThemeRules, dark: &ThemeRules) -> Self {
        Self {
            light: light.to_theme(),
            dark: dark.to_theme(),
            defaults: StylePair {
                light: light.default_foreground(),
                dark: dark.default_foreground(),
            },
        }
    }

    /// どの規則にも当たらない文字の色の組。
    pub(super) const fn defaults(&self) -> StylePair {
        self.defaults
    }

    pub(super) fn highlighters(&self) -> Highlighters<'_> {
        Highlighters {
            light: Highlighter::new(&self.light),
            dark: Highlighter::new(&self.dark),
            defaults: self.defaults,
        }
    }

    #[cfg(test)]
    pub(super) fn light_rules(&self) -> usize {
        self.light.scopes.len()
    }

    #[cfg(test)]
    pub(super) fn dark_rules(&self) -> usize {
        self.dark.scopes.len()
    }
}

/// 解析の 1 回分の間だけ作る、両テーマの色の解決器。
#[derive(Debug)]
pub(super) struct Highlighters<'a> {
    light: Highlighter<'a>,
    dark: Highlighter<'a>,
    defaults: StylePair,
}

/// 文字色の組に ID を振る。左右の解析で 1 つを共有し、同じ ID が左右で同じ組を指すようにする
/// （受け取る側は ID ごとの色を左右のペインで共有し、片側の結果をもう片側が借りることもあるため）。
///
/// 左右を並行して解析するときは 2 つのスレッドから使うので `Mutex` に入れる。使うのは
/// `StyleResolver` が初めて見たスコープの並びのときだけなので、取り合いはほとんどない。
#[derive(Debug)]
pub(super) struct StylePalette {
    inner: Mutex<Palette>,
}

#[derive(Debug)]
struct Palette {
    table: Arc<StyleTable>,
    by_pair: HashMap<StylePair, StyleId>,
}

impl StylePalette {
    pub(super) fn new(defaults: StylePair) -> Self {
        Self {
            inner: Mutex::new(Palette {
                table: Arc::new(StyleTable {
                    pairs: vec![defaults],
                }),
                by_pair: HashMap::from([(defaults, StyleId::DEFAULT)]),
            }),
        }
    }

    /// 今までに振った ID の表。解析の結果と一緒に渡す。
    pub(super) fn table(&self) -> Arc<StyleTable> {
        Arc::clone(&self.lock().table)
    }

    fn intern(&self, pair: StylePair) -> StyleId {
        let mut palette = self.lock();
        if let Some(&id) = palette.by_pair.get(&pair) {
            return id;
        }
        // ID が u16 に収まらないほど組が増えることは、テーマの規則の数（数十）からはない。
        // 万一あふれたら、色を付けずに既定の文字色にする。
        let Ok(id) = u16::try_from(palette.table.pairs.len()).map(StyleId) else {
            return StyleId::DEFAULT;
        };
        Arc::make_mut(&mut palette.table).pairs.push(pair);
        palette.by_pair.insert(pair, id);
        id
    }

    fn lock(&self) -> MutexGuard<'_, Palette> {
        // 中で panic する処理はないので毒は残らないが、残っていても表は振った分だけ正しい。
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// スコープの並びから ID を引く。解析する側（左右）ごとに持つ。
///
/// 同じ並びは何度も現れるので、並びごとに ID を覚えておき、テーマの規則との照合と、共有の
/// `StylePalette` での ID の振り付けは、初めての並びのときだけにする。
#[derive(Debug, Default)]
pub(super) struct StyleResolver {
    by_stack: HashMap<Box<[Scope]>, StyleId>,
}

impl StyleResolver {
    pub(super) fn resolve(
        &mut self,
        palette: &StylePalette,
        highlighters: &Highlighters<'_>,
        stack: &[Scope],
    ) -> StyleId {
        if let Some(&id) = self.by_stack.get(stack) {
            return id;
        }
        let pair = StylePair {
            light: Rgb::from_syntect(highlighters.light.style_for_stack(stack).foreground),
            dark: Rgb::from_syntect(highlighters.dark.style_for_stack(stack).foreground),
        };
        let id = if pair == highlighters.defaults {
            StyleId::DEFAULT
        } else {
            palette.intern(pair)
        };
        self.by_stack.insert(stack.into(), id);
        id
    }
}

#[cfg(test)]
impl StyleTable {
    /// ID を 1 つも振っていない表（結果を手で組み立てるテスト用）。
    pub(super) const fn empty() -> Self {
        Self { pairs: Vec::new() }
    }
}
