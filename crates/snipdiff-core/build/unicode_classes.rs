//! 構文の定義の正規表現で、Unicode の文字種（`\p{L}` など）を小さな文字クラスに置き換える（設計書 7 章）。
//!
//! fancy-regex（中の regex-automata）は Unicode の文字種を UTF-8 の大きなオートマトンにする。JavaScript の
//! 構文では、識別子の判定に文字種を使う 199 個の正規表現がコンパイル後に約 17 MiB を占めていた。字句の色分けには、
//! ASCII の範囲で正確で、ASCII 以外を大まかに扱えれば足りる。
//!
//! build.rs が構文のダンプを作るときに使う。ライブラリのテストからも `#[path]` で取り込んで試す。

/// 置き換える文字種と、置き換え先の文字クラス。
///
/// 文字・結合文字・文字としての数字（`L`・`M`・`Mc`・`Mn`・`Nl`）は、ASCII 以外の全文字を含める。日本語などの
/// 識別子を、元の定義と同じく識別子として扱うため。大文字・小文字・数字・連結の記号（`Lu`・`Ll`・`N`・`Nd`・
/// `Pc`）は ASCII の文字だけにする。ASCII 以外を含めると、日本語の識別子を定数・パッケージ名・数値として
/// 色分けしてしまうため（日本語の文字はどれでもない）。記号（`S`）は CSS が ASCII 以外の文字との共通部分だけで
/// 使うので、ASCII の記号と ASCII 以外の全文字にする。
/// 置き換え先は `[...]` で包むので、文字クラスの中に書かれていても入れ子の文字クラス（和集合）になる。
/// 表にない文字種は残す。言語を足すときに、使われ方を確かめてから足す。
const CLASSES: [(&str, &str); 11] = [
    ("L", r"[A-Za-z\x{80}-\x{10FFFF}]"),
    ("Ll", "[a-z]"),
    ("Lu", "[A-Z]"),
    ("M", r"[\x{80}-\x{10FFFF}]"),
    ("Mc", r"[\x{80}-\x{10FFFF}]"),
    ("Mn", r"[\x{80}-\x{10FFFF}]"),
    ("N", "[0-9]"),
    ("Nd", "[0-9]"),
    ("Nl", r"[\x{80}-\x{10FFFF}]"),
    ("Pc", "[_]"),
    ("S", r"[$+<=>^`|~\x{80}-\x{10FFFF}]"),
];

/// `source` の中の、表にある文字種を置き換える。置き換えるものがなければ `None`。
pub(crate) fn approximate(source: &str) -> Option<String> {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    let mut changed = false;
    while let Some(at) = rest.find('\\') {
        let (before, escape) = rest.split_at(at);
        out.push_str(before);
        if let Some((class, len)) = replacement(escape) {
            out.push_str(class);
            rest = &escape[len..];
            changed = true;
        } else {
            // `\` と次の 1 文字をそのまま写す。`\\p{L}`（`\` の文字と `p{L}`）を文字種と読まないため。
            let len = escape[1..]
                .chars()
                .next()
                .map_or(1, |next| 1 + next.len_utf8());
            out.push_str(&escape[..len]);
            rest = &escape[len..];
        }
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// `escape`（`\` で始まる）が表にある文字種なら、置き換え先と、置き換える長さ（バイト）。
fn replacement(escape: &str) -> Option<(&'static str, usize)> {
    let (name, _) = escape.strip_prefix(r"\p{")?.split_once('}')?;
    CLASSES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, class)| (*class, r"\p{}".len() + name.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 文字クラスの外の文字種は文字クラスに置き換える() {
        assert_eq!(
            approximate(r"\b\p{Lu}\p{L}*"),
            Some(r"\b[A-Z][A-Za-z\x{80}-\x{10FFFF}]*".to_owned())
        );
    }

    #[test]
    fn 文字クラスの中の文字種は入れ子の文字クラスにする() {
        assert_eq!(
            approximate(r"[^_$\p{L}\p{Nd}]"),
            Some(r"[^_$[A-Za-z\x{80}-\x{10FFFF}][0-9]]".to_owned())
        );
    }

    #[test]
    fn 置き換えるものがなければ_none() {
        for source in [
            r"(?:const|let)\s+",
            // `\` の文字の後の `p{L}` は文字種ではない。
            r"\\p{L}",
            // 表にない文字種と、否定の形は残す。
            r"\p{Han}+",
            r"\P{L}",
            r"\p{Lt}",
        ] {
            assert_eq!(approximate(source), None, "{source}");
        }
    }

    #[test]
    fn 置き換えない部分は多バイトの文字もそのまま写す() {
        assert_eq!(
            approximate(r"「\p{Nd}」\。"),
            Some(r"「[0-9]」\。".to_owned())
        );
    }

    #[test]
    fn 識別子の正規表現は_ascii_と日本語で元と同じものに一致する() {
        use syntect::parsing::Regex;

        // two-face の JavaScript の構文が識別子の判定に使う形。
        let source = r"^[_$\p{L}\p{Nl}][_$\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}\x{200C}\x{200D}]*$";
        let original = Regex::new(source.to_owned());
        let approximated = Regex::new(approximate(source).expect("文字種を含む"));
        for text in [
            "foo", "_bar1", "$x", "名前", "変数2", "1abc", "a-b", "", "x y",
        ] {
            assert_eq!(
                approximated.search(text, 0, text.len(), None),
                original.search(text, 0, text.len(), None),
                "{text:?}"
            );
        }
    }

    #[test]
    fn 表の文字種は_ascii_の文字すべてで元と同じものに一致する() {
        use syntect::parsing::Regex;

        for (name, _) in CLASSES {
            let source = format!(r"^\p{{{name}}}$");
            let original = Regex::new(source.clone());
            let approximated = Regex::new(approximate(&source).expect("表にある"));
            for byte in 0..=0x7F_u8 {
                let text = char::from(byte).to_string();
                assert_eq!(
                    approximated.search(&text, 0, text.len(), None),
                    original.search(&text, 0, text.len(), None),
                    "\\p{{{name}}} と {text:?}"
                );
            }
        }
    }
}
