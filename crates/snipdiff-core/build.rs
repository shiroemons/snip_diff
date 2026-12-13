//! ハイライトの構文のダンプを作る（設計書 7 章）。
//!
//! two-face の構文（bat の構文を syntect のダンプにしたもの）の正規表現を 2 つ書き換え、`OUT_DIR/syntaxes.bin` に
//! 書き出す。ライブラリが `include_bytes!` で埋め込む。実行時に書き換えないのは、ダンプを作り直すために全構文を
//! 一度展開すると、一時的に約 36 MiB を使うため。
//!
//! - 識別子の名前の始まりの前に後読みを足す（`build/identifier_guard.rs`）。識別子に見える文字の長い並びで、
//!   検索の時間が長さの 2 乗で増えないようにする。
//! - Unicode の文字種を小さな文字クラスに置き換える（`build/unicode_classes.rs`）。後読みの文字種もここで
//!   置き換わるので、後読みを先に足す。

use std::env;
use std::error::Error;
use std::path::PathBuf;

use syntect::parsing::syntax_definition::Pattern;
use syntect::parsing::{Regex, SyntaxSetBuilder};

#[path = "build/identifier_guard.rs"]
mod identifier_guard;
#[path = "build/unicode_classes.rs"]
mod unicode_classes;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=build/identifier_guard.rs");
    println!("cargo::rerun-if-changed=build/unicode_classes.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR がない")?).join("syntaxes.bin");
    // 構文の順と、構文の中の文脈の順（build が名前で並べる）を変えないので、構文をまたぐ参照はそのまま使える。
    let original = two_face::syntax::extra_newlines().into_builder();
    let mut builder = SyntaxSetBuilder::new();
    for definition in original.syntaxes() {
        let mut definition = definition.clone();
        let guards_identifiers = identifier_guard::SYNTAXES.contains(&definition.name.as_str());
        for pattern in definition
            .contexts
            .values_mut()
            .flat_map(|context| &mut context.patterns)
        {
            if let Pattern::Match(matcher) = pattern
                && let Some(source) = rewrite(matcher.regex.regex_str(), guards_identifiers)
            {
                matcher.regex = Regex::new(source);
            }
        }
        builder.add(definition);
    }
    syntect::dumps::dump_to_uncompressed_file(&builder.build(), out)?;
    Ok(())
}

/// 正規表現を書き換える。書き換えるものがなければ `None`。
fn rewrite(source: &str, guards_identifiers: bool) -> Option<String> {
    let guarded = guards_identifiers
        .then(|| identifier_guard::guard(source))
        .flatten();
    unicode_classes::approximate(guarded.as_deref().unwrap_or(source)).or(guarded)
}
