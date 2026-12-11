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
///
/// 大文字小文字を区別しない範囲（`(?i)` の後や `(?i:...)` の中）の文字種は置き換えない。regex-syntax は
/// 大文字小文字の対応を、文字クラスの範囲の文字を 1 つずつたどって集める。置き換え先の
/// `\x{80}-\x{10FFFF}` は約 110 万文字あり、1 回たどるごとに約 6ms かかる。PHP のクラス名などの正規表現は、
/// 元の `\p{L}` なら 0.75ms でコンパイルできるが、置き換えると 24ms かかり、表示範囲に色が付くまでが
/// 100ms を超えた（設計書 7 章）。
///
/// 範囲は、グループの括弧とインラインの印を文字クラスと `(?x)` の注釈の外で数えて追う。読み違えても、
/// 文字種を置き換えるか残すかが変わるだけで、どちらも正しい正規表現になる。
pub(crate) fn approximate(source: &str) -> Option<String> {
    let mut out = String::with_capacity(source.len());
    let mut flags = Flags::default();
    // 開いているグループの、外側の印。閉じたら戻す。
    let mut groups = Vec::new();
    let mut class_depth = 0_usize;
    let mut changed = false;
    let mut rest = source;
    while let Some(next) = rest.chars().next() {
        let len = match next {
            '\\' => {
                if let Some((class, len)) = replacement(rest).filter(|_| !flags.case_insensitive) {
                    out.push_str(class);
                    rest = &rest[len..];
                    changed = true;
                    continue;
                }
                // `\` と次の 1 文字をそのまま写す。`\\p{L}`（`\` の文字と `p{L}`）を文字種と読まないため。
                1 + rest[1..].chars().next().map_or(0, char::len_utf8)
            }
            '[' => {
                class_depth += 1;
                1 + leading_literals(&rest[1..])
            }
            ']' if class_depth > 0 => {
                class_depth -= 1;
                1
            }
            _ if class_depth > 0 => next.len_utf8(),
            '#' if flags.extended => rest.find('\n').unwrap_or(rest.len()),
            '(' => match inline_flags(&rest[1..], flags) {
                // `(?i)` は、今のグループの終わりまで印を変える。
                Some((len, changed_flags, false)) => {
                    flags = changed_flags;
                    1 + len
                }
                // `(?i:` は、そのグループの中だけ印を変える。
                Some((len, changed_flags, true)) => {
                    groups.push(flags);
                    flags = changed_flags;
                    1 + len
                }
                None => {
                    groups.push(flags);
                    1
                }
            },
            ')' => {
                if let Some(outer) = groups.pop() {
                    flags = outer;
                }
                1
            }
            _ => next.len_utf8(),
        };
        out.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    changed.then_some(out)
}

/// インラインの印のうち、置き換えに関わるもの。
#[derive(Clone, Copy, Default)]
struct Flags {
    /// 大文字小文字を区別しない（`i`）。
    case_insensitive: bool,
    /// 空白を無視し、`#` から行末までを注釈にする（`x`）。
    extended: bool,
}

/// `(` の直後の `rest` がインラインの印（`?i)`・`?x-i:` など）なら、印の長さ、変えた後の印、グループを
/// 開くか（`:` で終わるか）。`(?:`・`(?=`・`(?<name>` などの印でないものは `None`。
fn inline_flags(rest: &str, mut flags: Flags) -> Option<(usize, Flags, bool)> {
    let body = rest.strip_prefix('?')?;
    let end = body.find([')', ':'])?;
    let (letters, terminator) = (&body[..end], &body[end..=end]);
    if letters.is_empty() || !letters.chars().all(|c| c.is_ascii_alphabetic() || c == '-') {
        return None;
    }
    let mut on = true;
    for letter in letters.chars() {
        match letter {
            '-' => on = false,
            'i' => flags.case_insensitive = on,
            'x' => flags.extended = on,
            _ => {}
        }
    }
    Some(("?".len() + letters.len() + 1, flags, terminator == ":"))
}

/// 文字クラスの `[` の直後の `rest` で、否定の `^` と、文字として読む先頭の `]` の長さ。
fn leading_literals(rest: &str) -> usize {
    let negation = usize::from(rest.starts_with('^'));
    negation + usize::from(rest[negation..].starts_with(']'))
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
    fn 大文字小文字を区別しない範囲の文字種は残す() {
        for source in [
            // two-face の PHP の構文の形。
            r"(?i)^\s*(trait)\s+(\b[\p{L}_][\p{L}\p{N}_]*\b)\s*",
            r"(?xi)\b[\p{L}_]+",
            r"(?i:a|\p{Nd})",
            r"(?:(?i)a|\p{Nd})",
        ] {
            assert_eq!(approximate(source), None, "{source}");
        }
    }

    #[test]
    fn 大文字小文字を区別しない範囲の外の文字種は置き換える() {
        for (source, expected) in [
            // two-face の CSS の構文の形（`@counter-style` の名前）。
            (
                r"(?:(?i:\b(decimal|none)\b)|([\p{N}&&[[:^ascii:]]]+))",
                r"(?:(?i:\b(decimal|none)\b)|([[0-9]&&[[:^ascii:]]]+))",
            ),
            (r"((?i)a)\p{Nd}", "((?i)a)[0-9]"),
            (r"(?i)a(?-i:\p{Nd})", "(?i)a(?-i:[0-9])"),
            (r"(?i)a(?x-i)\p{Nd}", "(?i)a(?x-i)[0-9]"),
            (r"(?i:a\))\p{Nd}", r"(?i:a\))[0-9]"),
            (
                r"(?P<id>\p{Nd})(?<n>\p{Nd})(?=\p{Nd})",
                "(?P<id>[0-9])(?<n>[0-9])(?=[0-9])",
            ),
            // 文字クラスの中の括弧と、先頭の `]` は文字。
            (r"[(?i)]\p{Nd}", "[(?i)][0-9]"),
            (r"[^](?i)]\p{Nd}", "[^](?i)][0-9]"),
            // `(?x)` の注釈の中の括弧は数えない。
            ("(?x)a # (?i)\n\\p{Nd}", "(?x)a # (?i)\n[0-9]"),
        ] {
            assert_eq!(approximate(source).as_deref(), Some(expected), "{source}");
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
