//! 構文の定義の正規表現で、識別子の始まりの前に「直前が識別子の文字でない」後読みを足す（設計書 7 章）。
//!
//! JavaScript の構文には、識別子で始まる正規表現（識別子の後に `=` や `:` が続くかの先読みなど）が多い。
//! 正規表現の検索は開始位置を 1 文字ずつずらして試すので、識別子に見える文字（英字や U+0080 以上の文字）が
//! 長く続く行では、並びの途中の開始位置ごとに並びの最後まで読んでから失敗し、時間が長さの 2 乗で増える。
//! 閉じない 1 万文字の文字列の行で、1 行の解析に約 270ms かかった（research/long-lines.md）。
//!
//! 後読みを足すと、並びの途中の開始位置ですぐに失敗するので、時間が長さに比例する。正規表現の単体では、
//! 並びの途中（`1ab` の `a` など）から始まる一致がなくなる。構文の上では、並びの先頭から読んだ字句（数値など）が
//! 並びの最後まで取るので、途中から識別子を読むことはない。1,516 ファイル・26.8 万行の JS で、足す前と後の
//! 解析の結果（行ごとのスコープの操作）が一致することを確かめた。
//!
//! build.rs が構文のダンプを作るときに、文字種の置き換え（`unicode_classes`）より先に使う。ライブラリの
//! テストからも `#[path]` で取り込んで試す。

/// 書き換える構文。結果が変わらないことを確かめた構文だけを入れる。段階 3 で言語を足すときは、同じ形の
/// 識別子を使う構文（TypeScript など）を、足す前と後の解析の結果を比べてから加える。
#[cfg_attr(test, expect(dead_code, reason = "build.rs だけが使う"))]
pub(crate) const SYNTAXES: [&str; 1] = ["JavaScript"];

/// two-face の JavaScript の構文の、識別子の名前（`{{identifier_name}}`）の始まり。名前を包む `(?:` と、
/// `{{identifier_start}}` を展開した形。この後に `{{identifier_part}}*` と `{{identifier_break}}` が続く。
/// 名前を包む `(?:` まで含めるので、識別子の名前の先頭にだけ後読みを足す。
const IDENTIFIER_START: &str = r"(?:(?:[_$\p{L}\p{Nl}]|(?:\\u(?:\h{4}|\{\h+\})))";

/// 直前が識別子の続きの文字（`{{identifier_part}}` の文字クラス）でないこと。
const NOT_AFTER_IDENTIFIER: &str = r"(?<![_$\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}\x{200C}\x{200D}])";

/// `source` の中の識別子の名前の始まりの前に、後読みを足す。識別子の名前がなければ `None`。
pub(crate) fn guard(source: &str) -> Option<String> {
    source.contains(IDENTIFIER_START).then(|| {
        source.replace(
            IDENTIFIER_START,
            &format!("{NOT_AFTER_IDENTIFIER}{IDENTIFIER_START}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use syntect::parsing::Regex;

    use super::*;

    /// two-face の構文の `{{identifier_name}}` を展開した形（`{{identifier_break}}` は省く）。
    fn identifier_name() -> String {
        format!(
            r"{IDENTIFIER_START}[_$\p{{L}}\p{{Nl}}\p{{Mn}}\p{{Mc}}\p{{Nd}}\p{{Pc}}\x{{200C}}\x{{200D}}]*)"
        )
    }

    #[test]
    fn 識別子の名前の始まりの前に後読みを足す() {
        let name = identifier_name();
        let guarded = format!("{NOT_AFTER_IDENTIFIER}{name}");
        assert_eq!(
            guard(&format!(r"(?=\s*{name}\s*=)|{name}")),
            Some(format!(r"(?=\s*{guarded}\s*=)|{guarded}"))
        );
    }

    #[test]
    fn 識別子の名前がなければ_none() {
        assert_eq!(guard(r"(?:const|let)\s+"), None);
        // 名前を包む `(?:` のない始まりの文字クラスと、続きの文字クラス（識別子の終わりの判定）には足さない。
        assert_eq!(guard(r"[_$\p{L}\p{Nl}]"), None);
        assert_eq!(
            guard(r"(?![_$\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}\x{200C}\x{200D}])"),
            None
        );
    }

    #[test]
    fn 後読みを足すと_識別子の文字の並びの先頭にだけ一致する() {
        let source = format!(r"{}\s*:", identifier_name());
        let original = Regex::new(source.clone());
        let guarded = Regex::new(guard(&source).expect("識別子の名前を含む"));
        // 並びの先頭から始まる一致は、元と同じ。
        for text in [
            "label:",
            "  名前 :",
            "a.b:",
            "#x:",
            "x+y:",
            "\\u0061b:",
            "s='aaa",
            "",
        ] {
            assert_eq!(
                guarded.search(text, 0, text.len(), None),
                original.search(text, 0, text.len(), None),
                "{text:?}"
            );
        }
        // 並びの途中から始まる一致はなくなる。
        assert!(
            original.search("1ab:", 0, 4, None),
            "元は数字の後の ab: に一致する"
        );
        assert!(
            !guarded.search("1ab:", 0, 4, None),
            "並びの途中からは一致しない"
        );
    }
}
