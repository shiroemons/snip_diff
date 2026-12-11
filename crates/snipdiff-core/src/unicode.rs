//! 不可視・紛らわしい文字の検出とその説明（設計書 8 章）、制御文字の表示用の記号（設計書 5 章の前景）。
//!
//! - 検出は Monaco 0.54 の `UnicodeTextModelHighlighter` の移植。表を引くだけでなく、文字を含む単語に ASCII が
//!   あるかで強調を取り消す判定も移す（日本語の文中の全角の記号を強調しないため）。正解は tools/diff-oracle の
//!   unicode-oracle.mjs が Monaco から作った tests/fixtures/unicode の JSON。
//! - 不可視文字の表は、Monaco の `InvisibleCharacters` に UCD の属性（`General_Category=Cf`・
//!   `Default_Ignorable_Code_Point`・`Bidi_Control`）を足したもの。ただし、画面に記号として描かれる書式制御文字
//!   （`Prepended_Concatenation_Mark` とエジプト象形文字の配置の制御）は足さない（現行と同じく強調しない）。
//!   紛らわしい文字の表は Monaco の
//!   `AmbiguousCharacters` で、ロケールは ja に固定する（現行は OS の言語に依存する）。
//! - 表は scripts/gen-unicode-tables.sh で、版を固定した monaco-editor と UCD から生成する（tables.rs・translations.rs）。
//!
//! 位置は Monaco と同じく（行, UTF-16 の列）で、行と列は 1 始まり。テキストは LF に正規化したもの。

mod control;
mod describe;
mod detect;
mod lookup;
mod marks;
mod tables;
mod translations;
mod word;

#[cfg(test)]
mod tests;

pub use control::{ControlGlyph, control_glyph};
pub use describe::{Category, Description, Section, describe, describe_highlight, describe_marked};
pub use detect::{
    BOM, HighlightKind, HighlightRange, MAX_HIGHLIGHTS, TokenKind, UnicodeHighlights,
    compute_highlights,
};
pub use marks::{Crowded, Mark, PaneMarks, UnicodeScan, describe_at};
pub use tables::{MONACO_VERSION, UCD_VERSION};
