//! ハイライトの構文のダンプを作る（設計書 7 章）。
//!
//! two-face の構文（bat の構文を syntect のダンプにしたもの）の正規表現で、Unicode の文字種を小さな文字クラスに
//! 置き換え（`build/unicode_classes.rs`）、`OUT_DIR/syntaxes.bin` に書き出す。ライブラリが `include_bytes!` で
//! 埋め込む。実行時に置き換えないのは、ダンプを作り直すために全構文を一度展開すると、一時的に約 36 MiB を使うため。

use std::env;
use std::error::Error;
use std::path::PathBuf;

use syntect::parsing::syntax_definition::Pattern;
use syntect::parsing::{Regex, SyntaxSetBuilder};

#[path = "build/unicode_classes.rs"]
mod unicode_classes;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=build/unicode_classes.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR がない")?).join("syntaxes.bin");
    // 構文の順と、構文の中の文脈の順（build が名前で並べる）を変えないので、構文をまたぐ参照はそのまま使える。
    let original = two_face::syntax::extra_newlines().into_builder();
    let mut builder = SyntaxSetBuilder::new();
    for definition in original.syntaxes() {
        let mut definition = definition.clone();
        for pattern in definition
            .contexts
            .values_mut()
            .flat_map(|context| &mut context.patterns)
        {
            if let Pattern::Match(matcher) = pattern
                && let Some(source) = unicode_classes::approximate(matcher.regex.regex_str())
            {
                matcher.regex = Regex::new(source);
            }
        }
        builder.add(definition);
    }
    syntect::dumps::dump_to_uncompressed_file(&builder.build(), out)?;
    Ok(())
}
