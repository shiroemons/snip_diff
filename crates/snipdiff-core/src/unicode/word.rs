//! 位置を含む単語を探す。Monaco 0.54 の `getWordAtText`（vs/editor/common/core/wordHelper.js）を、既定の単語の定義
//! （`DEFAULT_WORD_REGEXP`）に限って移植したもの。
//!
//! 既定の単語の定義は `/(-?\d*\.\d\w*)|([^区切りの記号\s]+)/g` で、u フラグがないので UTF-16 の単位ごとに照合する
//! （サロゲートは単語の文字になる）。正規表現は使わず、同じ照合を手で書く。
//!
//! Monaco は 1 回の探索に 150ms の時間の上限（`timeBudget`）を持つが、移さない。上限に当たるのは極端に遅い環境だけで、
//! 当たると結果が時間で変わってしまうため。

use std::ops::Range;

use crate::text::is_js_whitespace;

/// 単語の区切りの記号（`USUAL_WORD_SEPARATORS`）。ほかに空白（JS の `\s`）でも区切る。
const SEPARATORS: &[u8] = b"`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";
/// これより長い行は、位置の前後の半分ずつを切り出して探す（`maxLen`）。
const MAX_LEN: usize = 1000;
/// 位置から前へ、この単位ずつ探し始める位置を戻す（`windowSize`）。
const WINDOW_SIZE: usize = 15;

/// `-`。
const HYPHEN: u16 = 0x002D;
/// `.`。
const DOT: u16 = 0x002E;

/// 列 `column`（1 始まりの UTF-16 の列）を含む単語の範囲（行頭からの UTF-16 のオフセット）。
///
/// Monaco と同じく、単語の終わりが列の直前（`column - 1`）でも「含む」とする。呼び出し側で除く。
pub(super) fn word_at(text: &[u16], column: usize) -> Option<Range<usize>> {
    debug_assert!(column >= 1, "列は 1 始まり");
    let (window, offset) = if text.len() > MAX_LEN {
        let start = column.saturating_sub(MAX_LEN / 2);
        let end = (column + MAX_LEN / 2).min(text.len());
        (&text[start..end], start)
    } else {
        (text, 0)
    };
    let position = column - 1 - offset;

    // 位置の手前 WINDOW_SIZE 単位から探し、見つからなければ探し始める位置をさらに戻す。長い単語は、途中から
    // 探すと後ろの部分だけが一致するので、前の窓で見つけ直した単語（より前から始まる単語）に置き換える。
    // 戻した窓で見つからなくなったら、その前に見つけた単語を返す。
    let mut previous_start = None;
    let mut found = None;
    for round in 1.. {
        let start = position.checked_sub(WINDOW_SIZE * round);
        let this = enclosing_word(window, start.unwrap_or(0), position, previous_start);
        if this.is_none() && found.is_some() {
            break;
        }
        found = this;
        let Some(start) = start.filter(|&start| start > 0) else {
            break;
        };
        previous_start = Some(start);
    }
    found.map(|word| word.start + offset..word.end + offset)
}

/// `from` から順に単語を探し、`position` を含む（終わりが `position` ちょうどのものも含む）最初の単語を返す。
/// `stop` より後ろから始まる単語に達したら、探すのをやめる（前の窓で調べ済みのため）。
fn enclosing_word(
    text: &[u16],
    from: usize,
    position: usize,
    stop: Option<usize>,
) -> Option<Range<usize>> {
    let mut at = from;
    while let Some(word) = next_word(text, at) {
        if word.start <= position && word.end >= position {
            return Some(word);
        }
        if stop.is_some_and(|stop| word.start > stop) {
            return None;
        }
        at = word.end;
    }
    None
}

/// `from` 以降で最初に一致する単語（正規表現の `exec`）。各位置では数の形を先に試す。
fn next_word(text: &[u16], from: usize) -> Option<Range<usize>> {
    (from..text.len()).find_map(|start| {
        let end = number_end(text, start).or_else(|| {
            is_word_unit(text[start]).then(|| {
                start
                    + 1
                    + text[start + 1..]
                        .iter()
                        .take_while(|&&unit| is_word_unit(unit))
                        .count()
            })
        })?;
        Some(start..end)
    })
}

/// `-?\d*\.\d\w*` が `start` から一致すれば、その終わり。`-` を付けて一致しなければ、付けなくても
/// 一致しない（`-` の位置で `\d*` が空に一致し、`\.` が `-` に一致しない）ので、試し直さない。
fn number_end(text: &[u16], start: usize) -> Option<usize> {
    let at = |i: usize| text.get(i).copied();
    let mut i = start;
    if at(i) == Some(HYPHEN) {
        i += 1;
    }
    while at(i).is_some_and(is_ascii_digit) {
        i += 1;
    }
    if at(i) != Some(DOT) {
        return None;
    }
    i += 1;
    if !at(i).is_some_and(is_ascii_digit) {
        return None;
    }
    i += 1;
    while at(i).is_some_and(is_ascii_word) {
        i += 1;
    }
    Some(i)
}

/// 単語の文字か（区切りの記号でも空白でもない）。
fn is_word_unit(unit: u16) -> bool {
    !is_js_whitespace(unit) && !u8::try_from(unit).is_ok_and(|byte| SEPARATORS.contains(&byte))
}

/// 正規表現の `\d`。
fn is_ascii_digit(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_digit())
}

/// 正規表現の `\w`。
fn is_ascii_word(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn word(text: &str, column: usize) -> Option<String> {
        let units = utf16(text);
        word_at(&units, column).map(|range| String::from_utf16_lossy(&units[range]))
    }

    #[test]
    fn finds_the_word_around_a_column() {
        assert_eq!(word("foo bar", 5).as_deref(), Some("bar"));
        assert_eq!(word("foo bar", 1).as_deref(), Some("foo"));
        // 区切りの記号の位置では、直前で終わる単語を返す（呼び出し側で除く）。
        assert_eq!(word("foo.bar", 4).as_deref(), Some("foo"));
        assert_eq!(word(" ", 1), None);
    }

    #[test]
    fn numbers_take_precedence_over_words() {
        // 数の形は `.` を含められる。
        assert_eq!(word("x -1.5e3 y", 4).as_deref(), Some("-1.5e3"));
        assert_eq!(word("1.x", 1).as_deref(), Some("1"));
    }

    #[test]
    fn long_words_are_found_from_their_start() {
        // 位置から 15 単位より前で始まる単語も、窓を戻して先頭から見つける。
        let text = "abcdefghijklmnopqrstuvwxyz0123456789";
        assert_eq!(word(text, 36).as_deref(), Some(text));
    }

    #[test]
    fn long_lines_are_searched_in_a_window() {
        // 1,000 単位を超える行は、位置の前後 500 単位だけを見る。窓の外へ続く単語は窓の端で切れる。
        let text = "a".repeat(1200);
        let units = utf16(&text);
        assert_eq!(word_at(&units, 700), Some(200..1200));
    }
}
