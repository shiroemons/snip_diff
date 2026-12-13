//! シンタックスハイライト（設計書 7 章）。
//!
//! - 構文は syntect + two-face（純 Rust の fancy-regex）。build.rs が正規表現の Unicode の文字種を小さな
//!   文字クラスに置き換えたダンプを埋め込み、言語を初めて選んだときに読む。
//! - 解析の結果は行ごとの（長さ, 文字色の組の ID）の列。ID はスコープの並びをライト・ダーク両方の
//!   テーマで解決した文字色の組に振る（`StyleTable`）。色は VS Code の `light_vs`・`dark_vs`（Monaco の
//!   `vs`・`vs-dark` に当たる TextMate のテーマ）の規則から取る。太字・斜体は使わない。
//! - 左右の入力ごとに 1 回だけ解析し、差分ビューは入力の結果を行の対応で写す（解析し直さない）。
//! - ワーカーは `Session::run` をジョブとして動かす。入力が変わると変わった行から解析し直し、
//!   表示範囲を先に仮に塗ってから、先頭から正確な結果で置き換えていく。

mod align;
mod document;
mod paint;
mod parallel;
mod session;
mod styles;
mod theme;
mod theme_vs;

#[cfg(test)]
mod tests;

// build.rs が使う正規表現の書き換え。中身を試すために、テストでだけ取り込む。
#[cfg(test)]
#[path = "../build/identifier_guard.rs"]
mod identifier_guard;
#[cfg(test)]
#[path = "../build/unicode_classes.rs"]
mod unicode_classes;

pub use document::{Document, LineTokens, MAX_LINE_LEN, Token};
pub use paint::{EditWindow, PaneStyles, ProjectedSources};
pub use parallel::{Parallel, ScopedThreads, WORKER_STACK_SIZE, Work};
pub use session::{HighlightRequest, HighlightResult, Session};
pub use styles::{StyleId, StylePair, StyleTable};
pub use theme::Rgb;

/// ハイライトできる言語。Plain Text は `Option<Language>` の `None` で表す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    JavaScript,
    TypeScript,
    Python,
    Java,
    CSharp,
    Cpp,
    C,
    Go,
    Rust,
    Php,
    Ruby,
    Swift,
    Kotlin,
    Html,
    Css,
    Scss,
    Json,
    Xml,
    Yaml,
    Markdown,
    Sql,
    Shell,
}

impl Language {
    /// すべての言語。並びは現行の言語の一覧（Plain Text を除く）と同じで、メニューとステータスバーに
    /// この順で並べる。
    pub const ALL: [Self; 22] = [
        Self::JavaScript,
        Self::TypeScript,
        Self::Python,
        Self::Java,
        Self::CSharp,
        Self::Cpp,
        Self::C,
        Self::Go,
        Self::Rust,
        Self::Php,
        Self::Ruby,
        Self::Swift,
        Self::Kotlin,
        Self::Html,
        Self::Css,
        Self::Scss,
        Self::Json,
        Self::Xml,
        Self::Yaml,
        Self::Markdown,
        Self::Sql,
        Self::Shell,
    ];

    /// 画面に出す名前（現行と同じ）。
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        self.names().display
    }

    /// 設定ファイルの `defaultLanguage` に書く ID（Monaco の言語 ID。現行と同じ）。
    #[must_use]
    pub const fn id(self) -> &'static str {
        self.names().id
    }

    /// ID から言語を引く。`plaintext` と知らない ID は `None`。
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.id() == id)
    }

    /// two-face の構文の名前。
    const fn syntax_name(self) -> &'static str {
        self.names().syntax
    }

    const fn names(self) -> Names {
        let (id, display, syntax) = match self {
            Self::JavaScript => ("javascript", "JavaScript", "JavaScript"),
            Self::TypeScript => ("typescript", "TypeScript", "TypeScript"),
            Self::Python => ("python", "Python", "Python"),
            Self::Java => ("java", "Java", "Java"),
            Self::CSharp => ("csharp", "C#", "C#"),
            Self::Cpp => ("cpp", "C++", "C++"),
            Self::C => ("c", "C", "C"),
            Self::Go => ("go", "Go", "Go"),
            Self::Rust => ("rust", "Rust", "Rust"),
            // `PHP` の構文は HTML の中の `<?php … ?>` を PHP として読む。Monaco の php と同じ読み方。
            Self::Php => ("php", "PHP", "PHP"),
            Self::Ruby => ("ruby", "Ruby", "Ruby"),
            Self::Swift => ("swift", "Swift", "Swift"),
            Self::Kotlin => ("kotlin", "Kotlin", "Kotlin"),
            Self::Html => ("html", "HTML", "HTML"),
            Self::Css => ("css", "CSS", "CSS"),
            Self::Scss => ("scss", "SCSS", "SCSS"),
            Self::Json => ("json", "JSON", "JSON"),
            Self::Xml => ("xml", "XML", "XML"),
            Self::Yaml => ("yaml", "YAML", "YAML"),
            Self::Markdown => ("markdown", "Markdown", "Markdown"),
            Self::Sql => ("sql", "SQL", "SQL"),
            Self::Shell => ("shell", "Shell", "Bourne Again Shell (bash)"),
        };
        Names {
            id,
            display,
            syntax,
        }
    }
}

/// 言語の ID・画面に出す名前・two-face の構文の名前。
struct Names {
    id: &'static str,
    display: &'static str,
    syntax: &'static str,
}
