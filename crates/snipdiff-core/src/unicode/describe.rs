//! 文字の説明（マウスを置いたときの浮き窓と、カーソル位置の文字の説明。設計書 8 章）。
//!
//! 現行の説明（app/renderer/features/diff/unicode/translations.json の 74 文字）にある文字は、その日本語の説明を返す。
//! ない文字は、種類ごとの定型文（名前・コードポイント・注意点）を作る。

use std::borrow::Cow;

use super::control::is_monaco_control_character;
use super::detect::{HighlightKind, HighlightRange};
use super::lookup::{InvisibleTable, confusable_with, is_ambiguous, name};
use super::translations::TRANSLATIONS;

/// 説明の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Ambiguous,
    Invisible,
    Control,
    /// ASCII 以外の文字（設定の `nonBasicASCII` で強調した文字だけに使う）。
    NonBasicAscii,
}

impl Category {
    /// 見出し。現行のツールチップ（unicodeHoverProvider.ts の `formatTooltip`）と同じ文言。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ambiguous => "紛らわしい文字",
            Self::Invisible => "不可視文字",
            Self::Control => "制御文字",
            Self::NonBasicAscii => "ASCII 以外の文字",
        }
    }
}

/// 現行の説明（translations.json）の 1 文字分。生成した translations.rs が持つ。
#[derive(Debug)]
pub(super) struct Translation {
    pub(super) code_point: u32,
    pub(super) name: &'static str,
    pub(super) category: Category,
    pub(super) similar: &'static [&'static str],
    pub(super) description: &'static str,
    pub(super) risk: Option<&'static str>,
    pub(super) example: Option<&'static str>,
    pub(super) note: Option<&'static str>,
    pub(super) action: Option<&'static str>,
}

/// 文字の説明。項目は現行の translations.json と同じ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Description {
    pub code_point: u32,
    pub category: Category,
    /// 名前とコードポイント（例: 「ゼロ幅スペース (U+200B)」）。
    pub name: Cow<'static, str>,
    /// 見た目の似た文字（例: 「o (U+006F)」）。
    pub similar: Vec<Cow<'static, str>>,
    pub description: Cow<'static, str>,
    /// セキュリティのリスクや影響。
    pub risk: Option<&'static str>,
    /// 悪用の例や使用例。
    pub example: Option<&'static str>,
    /// 補足。
    pub note: Option<&'static str>,
    /// 推奨する対処。
    pub action: Option<&'static str>,
    /// 現行の説明にある文字か。偽なら種類ごとの定型文。
    pub translated: bool,
}

/// 説明の見出しの付いた節。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section<'a> {
    pub heading: &'static str,
    pub body: Cow<'a, str>,
}

impl Description {
    /// 名前と説明の後ろに並べる節。現行のツールチップと同じ見出しと順序（類似文字、セキュリティリスク/影響、例、
    /// 推奨アクション、補足）で、値のない節は省く。
    #[must_use]
    pub fn sections(&self) -> Vec<Section<'_>> {
        let similar = (!self.similar.is_empty()).then(|| Cow::Owned(self.similar.join(", ")));
        [
            ("類似文字", similar),
            ("セキュリティリスク/影響", self.risk.map(Cow::Borrowed)),
            ("例", self.example.map(Cow::Borrowed)),
            ("推奨アクション", self.action.map(Cow::Borrowed)),
            ("補足", self.note.map(Cow::Borrowed)),
        ]
        .into_iter()
        .filter_map(|(heading, body)| {
            Some(Section {
                heading,
                body: body?,
            })
        })
        .collect()
    }
}

/// 文字の説明。現行の説明にある文字はその説明、ない文字は制御文字・不可視文字・紛らわしい文字の定型文。
/// どれでもない文字（ASCII の文字、日本語の文字など）は `None`。
///
/// 現行と同じく、強調したかどうかによらず説明を返す（β や合字 ﬁ のように Monaco の表になく強調しない文字にも、
/// 現行の説明がある）。
#[must_use]
pub fn describe(code_point: u32) -> Option<Description> {
    if let Some(translation) = translation(code_point) {
        return Some(Description {
            code_point,
            category: translation.category,
            name: Cow::Borrowed(translation.name),
            similar: translation
                .similar
                .iter()
                .copied()
                .map(Cow::Borrowed)
                .collect(),
            description: Cow::Borrowed(translation.description),
            risk: translation.risk,
            example: translation.example,
            note: translation.note,
            action: translation.action,
            translated: true,
        });
    }
    // 改行は行の区切りで、行の中に現れない。
    if code_point == 0x0A {
        return None;
    }
    if is_monaco_control_character(code_point) {
        return Some(control(code_point));
    }
    if InvisibleTable::MonacoAndUcd.contains(code_point) {
        return Some(invisible(code_point));
    }
    if is_ambiguous(code_point) {
        return ambiguous(code_point);
    }
    None
}

/// 強調した範囲の文字の説明。ASCII 以外の文字（設定の `nonBasicASCII`）で強調しただけの文字にも、定型文を返す。
#[must_use]
pub fn describe_highlight(range: &HighlightRange) -> Description {
    describe_marked(range.kind, range.code_point)
}

/// `kind` として強調した文字 `code_point` の説明。
#[must_use]
pub fn describe_marked(kind: HighlightKind, code_point: u32) -> Description {
    // 不可視・紛らわしい文字として強調した文字は、必ず describe が説明を返す。返さないのは nonBasicASCII だけ。
    debug_assert!(
        kind == HighlightKind::NonBasicAscii || describe(code_point).is_some(),
        "強調した U+{code_point:04X} に説明がない"
    );
    describe(code_point).unwrap_or_else(|| non_basic_ascii(code_point))
}

impl Description {
    /// 読み上げる文。浮き窓と同じ順に、種類・名前・説明・節（見出しと本文）を行に並べる。本文の
    /// Markdown のコードの記号（バッククォート）は、読み上げで記号の名前が挟まらないよう外す。
    #[must_use]
    pub fn plain_text(&self) -> String {
        let mut lines = vec![
            Cow::Borrowed(self.category.label()),
            Cow::Borrowed(self.name.as_ref()),
            Cow::Borrowed(self.description.as_ref()),
        ];
        for section in self.sections() {
            lines.push(Cow::Borrowed(section.heading));
            lines.push(section.body);
        }
        lines.join("\n").replace('`', "")
    }
}

fn translation(code_point: u32) -> Option<&'static Translation> {
    TRANSLATIONS
        .binary_search_by_key(&code_point, |translation| translation.code_point)
        .ok()
        .map(|i| &TRANSLATIONS[i])
}

/// 「U+200B」の形。現行の説明と同じく、16 進は大文字で 4 桁以上。
fn code_point_label(code_point: u32) -> String {
    format!("U+{code_point:04X}")
}

/// 「ZERO WIDTH SPACE (U+200B)」の形。名前の表にない文字は「U+E0080」だけ。
fn name_label(code_point: u32) -> String {
    let label = code_point_label(code_point);
    name(code_point).map_or_else(|| label.clone(), |name| format!("{name} ({label})"))
}

/// 「（ZERO WIDTH SPACE）」の形。名前の表にない文字は空。
fn parenthesized_name(code_point: u32) -> String {
    name(code_point).map_or_else(String::new, |name| format!("（{name}）"))
}

/// 双方向の書式制御文字（Trojan Source に使われる）。
fn is_bidi_control(code_point: u32) -> bool {
    matches!(code_point, 0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069)
}

fn control(code_point: u32) -> Description {
    let name = parenthesized_name(code_point);
    let (description, risk, action) = if is_bidi_control(code_point) {
        (
            format!(
                "この位置に書字方向の制御文字{name}が含まれています。\nテキストを表示する順序を変えます。"
            ),
            "- 表示される順序と、実際の文字の順序が食い違います\n- ソースコードの見た目と実際の処理を食い違わせる攻撃（Trojan Source）に悪用されることがあります\n- コピー&ペーストで意図せず混入することがあります",
            "右から左に書く言語の文書でなければ、削除を推奨します。",
        )
    } else {
        (
            format!(
                "この位置に制御文字{name}が含まれています。\n画面には文字として表示されず、記号で示しています。"
            ),
            "- 通常のテキストデータには不要です\n- 端末やプログラムで予期しない動作の原因になることがあります\n- コピー&ペーストで意図せず混入することがあります",
            "通常のテキストデータに含まれるべきではありません。削除を推奨します。",
        )
    };
    generic(
        code_point,
        Category::Control,
        description,
        risk,
        Some(action),
    )
}

fn invisible(code_point: u32) -> Description {
    let name = parenthesized_name(code_point);
    let mut description = generic(
        code_point,
        Category::Invisible,
        format!(
            "この位置に不可視の文字{name}が含まれています。\n画面にはほとんど表示されませんが、文字として存在します。"
        ),
        "- 見えない差分の原因になります\n- 文字列の比較や検索が期待どおりに動作しない可能性があります\n- コピー&ペーストで意図せず混入することがあります\n- セキュリティフィルターを回避する目的で悪用されることがあります",
        Some("意図して入れた文字でなければ、削除を推奨します。"),
    );
    // 空白に似た文字（U+2000 など）は、紛らわしい文字の表にも入っている。似た文字を添える。
    description.similar.extend(confusable_label(code_point));
    description
}

fn ambiguous(code_point: u32) -> Option<Description> {
    let character = char::from_u32(code_point)?;
    let confusable = confusable_with(code_point)?;
    let confusable_char = char::from_u32(confusable)?;
    let mut description = generic(
        code_point,
        Category::Ambiguous,
        format!(
            "この文字は '{character}'{} です。\n'{confusable_char}' ({}) と見た目が似ていますが、異なる文字です。",
            parenthesized_name(code_point),
            code_point_label(confusable),
        ),
        "フィッシング攻撃（ホモグラフ攻撃）や、ソースコードの取り違えに悪用される可能性があります。",
        None,
    );
    description.similar.extend(confusable_label(code_point));
    Some(description)
}

fn non_basic_ascii(code_point: u32) -> Description {
    generic(
        code_point,
        Category::NonBasicAscii,
        "この文字は ASCII 以外の文字です。".to_owned(),
        "ASCII の文字だけを想定したプログラムやデータでは、予期しない動作の原因になることがあります。",
        None,
    )
}

/// 似た文字の「o (U+006F)」の形。
fn confusable_label(code_point: u32) -> Option<Cow<'static, str>> {
    let confusable = confusable_with(code_point)?;
    let character = char::from_u32(confusable)?;
    Some(Cow::Owned(format!(
        "{character} ({})",
        code_point_label(confusable)
    )))
}

fn generic(
    code_point: u32,
    category: Category,
    description: String,
    risk: &'static str,
    action: Option<&'static str>,
) -> Description {
    Description {
        code_point,
        category,
        name: Cow::Owned(name_label(code_point)),
        similar: Vec::new(),
        description: Cow::Owned(description),
        risk: Some(risk),
        example: None,
        note: None,
        action,
        translated: false,
    }
}
