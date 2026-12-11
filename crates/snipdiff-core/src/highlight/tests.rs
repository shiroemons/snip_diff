use std::cell::Cell;
use std::fmt::Write as _;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::thread;

use syntect::parsing::syntax_definition::Pattern;
use syntect::parsing::{Regex, SyntaxReference, SyntaxSet};

use super::align::matching_runs;
use super::document::{Document, LineTokens, MAX_LINE_LEN, Peer, Shortcuts, Tokenizer};
use super::session::{MAX_LINES, MAX_TEXT_LEN, is_too_large, load_syntaxes};
use super::styles::{Highlighters, StylePalette, StyleResolver, Themes};
use super::theme::Rgb;
use super::{
    HighlightRequest, HighlightResult, Language, Parallel, ScopedThreads, Session, StyleTable,
    WORKER_STACK_SIZE, Work, theme_vs,
};
use crate::diff::{InfiniteTimeout, Timeout};
use crate::engine::Cancelled;
use crate::text::LineIndex;
use crate::view::Side;

struct Fixture {
    /// アプリと同じ、build.rs が文字種を置き換えた構文。
    syntaxes: SyntaxSet,
    /// 置き換える前の two-face の構文。
    original: SyntaxSet,
    themes: Themes,
}

static FIXTURE: LazyLock<Fixture> = LazyLock::new(|| Fixture {
    syntaxes: load_syntaxes(),
    original: two_face::syntax::extra_newlines(),
    themes: Themes::new(&theme_vs::LIGHT, &theme_vs::DARK),
});

fn javascript() -> &'static SyntaxReference {
    javascript_in(&FIXTURE.syntaxes)
}

fn javascript_in(syntaxes: &SyntaxSet) -> &SyntaxReference {
    syntaxes
        .find_syntax_by_name("JavaScript")
        .expect("two-face の構文に JavaScript がある")
}

/// 1 つのテストの中で ID を使い回すための、色の解決器の持ち主。
struct Harness {
    syntaxes: &'static SyntaxSet,
    highlighters: Highlighters<'static>,
    palette: StylePalette,
    resolver: StyleResolver,
    tokenized: usize,
}

impl Harness {
    fn new() -> Self {
        Self::using(&FIXTURE.syntaxes)
    }

    fn using(syntaxes: &'static SyntaxSet) -> Self {
        Self {
            syntaxes,
            highlighters: FIXTURE.themes.highlighters(),
            palette: StylePalette::new(FIXTURE.themes.defaults()),
            resolver: StyleResolver::default(),
            tokenized: 0,
        }
    }

    /// `work` に解析器を貸し、解析した行の数を `tokenized` に足す。
    fn with<R>(&mut self, work: impl FnOnce(&mut Tokenizer<'_>) -> R) -> R {
        let mut tokenizer = Tokenizer {
            syntaxes: self.syntaxes,
            highlighters: &self.highlighters,
            palette: &self.palette,
            resolver: &mut self.resolver,
            tokenized: 0,
        };
        let result = work(&mut tokenizer);
        self.tokenized += tokenizer.tokenized;
        result
    }

    fn advance_all(&mut self, document: &mut Document) {
        self.with(|tokenizer| {
            document
                .advance(tokenizer, u32::MAX, None, &InfiniteTimeout)
                .expect("取り消さない");
        });
    }

    /// `document` を、`source`（もう片側）の結果を借りながら最後まで解析する。`slot` は借りる側の添字。
    fn advance_borrowing(&mut self, document: &mut Document, source: &Document, slot: usize) {
        let (own, other) = (document.line_texts(), source.line_texts());
        let runs = if slot == 0 {
            matching_runs(&own, &other)
        } else {
            matching_runs(&other, &own)
        };
        let peer = Peer {
            document: source,
            runs: &runs,
            slot,
        };
        self.with(|tokenizer| {
            document
                .advance(tokenizer, u32::MAX, Some(peer), &InfiniteTimeout)
                .expect("取り消さない");
        });
    }

    /// `text` を最初から全部解析した結果。
    fn fresh(&mut self, text: &str) -> Vec<LineTokens> {
        let mut document = Document::new(utf16(text), javascript_in(self.syntaxes));
        self.advance_all(&mut document);
        document.lines().to_vec()
    }

    fn table(&self) -> Arc<StyleTable> {
        self.palette.table()
    }

    /// `text` を最初から全部解析した結果を、行ごとの（文字列, 色の組）の並びにする。
    fn fresh_spans(&mut self, text: &str) -> Vec<Spans> {
        let lines = self.fresh(text);
        colored(text, &lines, &self.table())
    }
}

type Spans = Vec<(String, Option<(u32, u32)>)>;

/// 結果を行ごとの（文字列, 色の組）の並びにする。ID の振り方が違う結果どうしを比べるため。
fn colored(text: &str, lines: &[LineTokens], table: &StyleTable) -> Vec<Spans> {
    text.split('\n')
        .zip(lines)
        .map(|(line, tokens)| spans(line, tokens, table))
        .collect()
}

fn utf16(text: &str) -> Arc<[u16]> {
    text.encode_utf16().collect()
}

/// 行を（文字列, 色の組）の並びにする。既定の文字色の範囲は `None`。
fn spans(text: &str, tokens: &LineTokens, table: &StyleTable) -> Vec<(String, Option<(u32, u32)>)> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut at = 0;
    let mut spans = Vec::new();
    for token in tokens.iter() {
        let end = token.end as usize;
        let pair = (!token.style.is_default()).then(|| {
            let pair = table.pair(token.style).expect("振った ID は表にある");
            (hex(pair.light), hex(pair.dark))
        });
        spans.push((String::from_utf16_lossy(&units[at..end]), pair));
        at = end;
    }
    spans
}

fn hex(color: Rgb) -> u32 {
    u32::from_be_bytes([0, color.red, color.green, color.blue])
}

/// 字下げのある関数が続く JS（`blocks` 個、1 個 9 行）。
fn sample(blocks: usize) -> String {
    (0..blocks).fold(String::new(), |mut text, i| {
        write!(
            text,
            "// ブロック {i}\nfunction f{i}(a, b) {{\n    const s = \"文字列 {i}\";\n    if (a > {i}) {{\n        return a + b * 2;\n    }}\n    return s.length;\n}}\n\n"
        )
        .expect("String への書き込みは失敗しない");
        text
    })
}

fn replace_line(text: &str, line: usize, with: &str) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    lines[line] = with;
    lines.join("\n")
}

/// 1 始まりの行 `line` の行頭の位置（UTF-16）。
fn line_start(text: &str, line: u32) -> usize {
    LineIndex::new(&utf16(text)).line_start(line)
}

#[test]
fn 言語の一覧は現行と同じ_id_と名前と順で_どの言語にも構文がある() {
    // 現行の言語の一覧（app/shared/constants.ts の SUPPORTED_LANGUAGES）から Plain Text を除いたもの。
    let current = [
        ("javascript", "JavaScript"),
        ("typescript", "TypeScript"),
        ("python", "Python"),
        ("java", "Java"),
        ("csharp", "C#"),
        ("cpp", "C++"),
        ("c", "C"),
        ("go", "Go"),
        ("rust", "Rust"),
        ("php", "PHP"),
        ("ruby", "Ruby"),
        ("swift", "Swift"),
        ("kotlin", "Kotlin"),
        ("html", "HTML"),
        ("css", "CSS"),
        ("scss", "SCSS"),
        ("json", "JSON"),
        ("xml", "XML"),
        ("yaml", "YAML"),
        ("markdown", "Markdown"),
        ("sql", "SQL"),
        ("shell", "Shell"),
    ];
    let languages: Vec<_> = Language::ALL
        .into_iter()
        .map(|language| (language.id(), language.display_name()))
        .collect();
    assert_eq!(languages, current, "現行と同じ ID・名前・順");
    for language in Language::ALL {
        assert!(
            FIXTURE
                .syntaxes
                .find_syntax_by_name(language.syntax_name())
                .is_some(),
            "{language:?} の構文がダンプにある"
        );
        assert_eq!(
            Language::from_id(language.id()),
            Some(language),
            "ID から引ける"
        );
    }
    assert_eq!(
        Language::from_id("plaintext"),
        None,
        "Plain Text は言語なし"
    );
}

#[test]
fn テーマの規則はすべて読める() {
    assert_eq!(
        FIXTURE.themes.light_rules(),
        theme_vs::LIGHT.rules.len(),
        "ライト"
    );
    assert_eq!(
        FIXTURE.themes.dark_rules(),
        theme_vs::DARK.rules.len(),
        "ダーク"
    );
}

#[test]
fn コメント_キーワード_文字列_数値をテーマの色の組で塗る() {
    let mut harness = Harness::new();
    let text = "// メモ\nconst n = 42;\nlet s = \"文字\";";
    let lines = harness.fresh(text);
    let table = harness.table();
    let rows: Vec<&str> = text.split('\n').collect();
    assert_eq!(
        spans(rows[0], &lines[0], &table),
        [("// メモ".to_owned(), Some((0x00_8000, 0x6a_9955)))],
        "コメント"
    );
    let constant = spans(rows[1], &lines[1], &table);
    assert_eq!(
        constant[0],
        ("const".to_owned(), Some((0x00_00ff, 0x56_9cd6))),
        "const"
    );
    assert!(
        constant.contains(&("42".to_owned(), Some((0x09_8658, 0xb5_cea8)))),
        "数値: {constant:?}"
    );
    let string = spans(rows[2], &lines[2], &table);
    assert!(
        string.contains(&("\"文字\"".to_owned(), Some((0xa3_1515, 0xce_9178)))),
        "文字列: {string:?}"
    );
}

#[test]
fn 文字種を置き換えた構文は_日本語の識別子を含む_js_を元の構文と同じ色で塗る() {
    let text = format!(
        "{}{}",
        sample(3),
        "const 名前 = \"値\"; // 日本語のコメント\n\
         class 部品 extends Base {\n\
         \x20 #件数 = 0;\n\
         \x20 get 長さ() { return this.#件数 + 名前.length; }\n\
         }\n\
         const 定数A = new 部品();\n\
         let $変数2 = /[\\p{L}_]+/u.test(`あ${名前}`);\n\
         export { 部品 as Ünicode, 定数A };\n"
    );
    assert_same_colors_as_original(&text);
}

#[test]
fn 識別子の始まりに後読みを足した構文は_識別子で始まる規則の文脈を元の構文と同じ色で塗る() {
    // 後読みを足した正規表現が使われる文脈（関数の代入・宣言、呼び出し、プロパティ、オブジェクトの
    // キー、分割代入、クラスのフィールド、ラベル、タグ付きテンプレート）と、数字や記号の直後の識別子。
    let text = "outer: for (const x of xs) { break outer; }\n\
         const f = function () {}, g = async (a) => a, h = function* named() {};\n\
         obj.method = async function () {}; obj.arrow = () => 1;\n\
         function declared({ key: renamed, other = 1 }, [first, ...rest]) { return first; }\n\
         const { a: { b: deep }, c } = source;\n\
         const literal = { get value() { return 1; }, set value(v) {}, async *gen() {}, key: 1, [computed]: 2, short };\n\
         class Widget extends Base { static count = 0; #secret = 1; get size() { return this.#secret; } constructor() { super(); } }\n\
         const html = tag`a${value}b`; const nested = obj.tag`x`; new Foo().bar(baz)(qux);\n\
         const escaped = \\u0061bc + a\\u0062c; const n = 1e3 + 0x1f + 10n; x = 1ab;\n\
         const 名前 = 名前2.値(引数); label名: 名前;\n\
         s = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n\
         t = \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\" + ccccccccccccccccccccccccccccc;\n";
    assert_same_colors_as_original(text);
}

/// アプリの構文（build.rs が書き換えたもの）と、書き換える前の two-face の構文で、`text` の各行を同じ色で塗る。
fn assert_same_colors_as_original(text: &str) {
    let mut rewritten = Harness::new();
    let mut original = Harness::using(&FIXTURE.original);
    let (after, before) = (rewritten.fresh(text), original.fresh(text));
    let (after_table, before_table) = (rewritten.table(), original.table());
    for (number, (line, (after, before))) in
        text.split('\n').zip(after.iter().zip(&before)).enumerate()
    {
        assert_eq!(
            spans(line, after, &after_table),
            spans(line, before, &before_table),
            "{number} 行目: {line}"
        );
    }
}

#[test]
fn 長さは_utf16_のコードユニットで数える() {
    let mut harness = Harness::new();
    let text = "x = \"😀日本\"; // 末尾";
    let lines = harness.fresh(text);
    let table = harness.table();
    let spans = spans(text, &lines[0], &table);
    assert!(
        spans.contains(&("\"😀日本\"".to_owned(), Some((0xa3_1515, 0xce_9178)))),
        "絵文字（サロゲートペア）を含む文字列: {spans:?}"
    );
    let total = lines[0].last().map_or(0, |token| token.end);
    assert_eq!(
        total as usize,
        text.encode_utf16().count(),
        "行末のコメントまで覆う"
    );
}

#[test]
fn 上限より長い行は塗らない() {
    let mut harness = Harness::new();
    let long = format!("const s = \"{}\";", "a".repeat(MAX_LINE_LEN));
    let lines = harness.fresh(&format!("{long}\nconst n = 1;"));
    assert!(lines[0].is_empty(), "長い行は既定の色");
    assert!(!lines[1].is_empty(), "次の行は塗る");
}

#[test]
fn 行の中身だけを変えたら_収束した後の行は解析し直さない() {
    let mut harness = Harness::new();
    let before = sample(40);
    let after = replace_line(&before, 200, "    const s = \"変えた\";");
    let mut document = Document::new(utf16(&before), javascript());
    harness.advance_all(&mut document);
    harness.tokenized = 0;

    document.set_text(utf16(&after));
    harness.advance_all(&mut document);

    let expected = harness.fresh(&after);
    assert_eq!(*document.lines(), expected, "最初から解析した結果と同じ");
    assert!(document.is_complete(), "最後まで解析済みに戻る");
    // 手前の保存点（最大 16 行前）から、編集の後の次の保存点まで。全 361 行は解析し直さない。
    assert!(
        harness.tokenized - expected.len() <= 70,
        "解析し直した行: {}",
        harness.tokenized - expected.len()
    );
}

#[test]
fn 行を足しても_ずれた保存点で収束して後ろの行は解析し直さない() {
    let mut harness = Harness::new();
    let before = sample(40);
    let after = before.replacen('\n', "\nconst added = 1;\n", 1);
    let mut document = Document::new(utf16(&before), javascript());
    harness.advance_all(&mut document);
    harness.tokenized = 0;

    document.set_text(utf16(&after));
    harness.advance_all(&mut document);

    let reparsed = harness.tokenized;
    assert_eq!(
        *document.lines(),
        harness.fresh(&after),
        "最初から解析した結果と同じ"
    );
    // 先頭の保存点から、1 行ずれた次の保存点（17 行目）まで。
    assert!(reparsed <= 40, "解析し直した行: {reparsed}");
}

#[test]
fn 閉じないコメントを足すと_後ろの行がすべてコメントになる() {
    let mut harness = Harness::new();
    let before = sample(10);
    let after = replace_line(&before, 3, "    /* 閉じない");
    let mut document = Document::new(utf16(&before), javascript());
    harness.advance_all(&mut document);

    document.set_text(utf16(&after));
    harness.advance_all(&mut document);

    assert_eq!(
        *document.lines(),
        harness.fresh(&after),
        "最初から解析した結果と同じ"
    );
    let table = harness.table();
    let last = after.split('\n').nth(80).expect("81 行目がある");
    let spans = spans(last, &document.lines()[80], &table);
    assert!(
        spans
            .iter()
            .all(|(_, pair)| *pair == Some((0x00_8000, 0x6a_9955))),
        "コメントの色: {spans:?}"
    );
}

#[test]
fn 行を足したり消したりしても_最初から解析した結果と同じになる() {
    let mut harness = Harness::new();
    let base = sample(20);
    let inserted = base.replacen(
        "    return s.length;\n",
        "    return s.length;\n    // 足した\n    let t = `テンプレート ${a}`;\n",
        3,
    );
    let removed = inserted.replacen("        return a + b * 2;\n", "", 5);
    let mut document = Document::new(utf16(&base), javascript());
    harness.advance_all(&mut document);
    for text in [&inserted, &removed, &base] {
        document.set_text(utf16(text));
        harness.advance_all(&mut document);
        assert_eq!(*document.lines(), harness.fresh(text), "版ごとに一致");
    }
}

#[test]
fn 収束する前に次の編集が来ても_最初から解析した結果と同じになる() {
    let mut harness = Harness::new();
    let before = sample(30);
    let first = replace_line(&before, 50, "    const s = \"一回目\";");
    let second = replace_line(&first, 200, "    let x = 1;");
    let mut document = Document::new(utf16(&before), javascript());
    harness.advance_all(&mut document);

    document.set_text(utf16(&first));
    harness.with(|tokenizer| {
        document
            .advance(tokenizer, 5, None, &InfiniteTimeout)
            .expect("取り消さない");
    });
    document.set_text(utf16(&second));
    harness.advance_all(&mut document);

    assert_eq!(*document.lines(), harness.fresh(&second));
}

#[test]
fn 状態が一致しなかった収束の材料は保存点にせず_次の編集も正しい状態から解析し直す() {
    let mut harness = Harness::new();
    // 行は 0 始まりで数える。40 行目の `// */` は、コメントの外では行コメント、コメントの中では
    // ブロックコメントの終わり。保存点は 16 行ごと。
    let base = (0..80)
        .map(|i| match i {
            40 => "// */".to_owned(),
            _ => format!("let v{i} = {i};"),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let opened = replace_line(&base, 5, "/* 開く");
    let edited = replace_line(&opened, 35, "let w = 35;");
    let mut document = Document::new(utf16(&base), javascript());
    harness.advance_all(&mut document);

    // 6〜40 行目がコメントになる。16・32 行目の材料は状態が一致せず、48 行目で一致して収束する。
    document.set_text(utf16(&opened));
    harness.advance_all(&mut document);
    assert_eq!(*document.lines(), harness.fresh(&opened));

    // 32 行目の保存点から解析し直す。保存点がコメントの外の状態だと、32〜34 行目をコードとして塗る。
    document.set_text(utf16(&edited));
    harness.advance_all(&mut document);
    assert_eq!(*document.lines(), harness.fresh(&edited));
}

/// `remaining` 回だけ有効を返し、その後は取り消す。
struct CancelAfter {
    remaining: Cell<u32>,
}

impl Timeout for CancelAfter {
    fn is_valid(&self) -> bool {
        let remaining = self.remaining.get();
        self.remaining.set(remaining.saturating_sub(1));
        remaining > 0
    }
}

#[test]
fn 取り消されたら行の切れ目で止まり_次は続きから解析する() {
    let mut harness = Harness::new();
    let text = sample(20);
    let mut document = Document::new(utf16(&text), javascript());
    let cancel = CancelAfter {
        remaining: Cell::new(50),
    };
    let stopped = harness.with(|tokenizer| document.advance(tokenizer, u32::MAX, None, &cancel));
    assert_eq!(stopped, Err(Cancelled), "取り消しで止まる");
    assert!(!document.is_complete(), "途中で止まっている");
    assert_eq!(harness.tokenized, 50, "取り消されるまでの行だけを解析した");

    harness.advance_all(&mut document);
    let lines = document.lines().len();
    assert_eq!(
        harness.tokenized, lines,
        "続きは止まった行から（全行を 1 回ずつ解析した）"
    );
    assert_eq!(
        *document.lines(),
        harness.fresh(&text),
        "続きから解析して一致"
    );
}

#[test]
fn 表示範囲は字下げから推定した状態で先に塗り_後から正確な結果で置き換える() {
    let mut harness = Harness::new();
    let text = sample(40);
    let mut document = Document::new(utf16(&text), javascript());
    let visible = 300..320;
    harness.with(|tokenizer| {
        document
            .paint_provisional(tokenizer, visible.clone(), &InfiniteTimeout)
            .expect("取り消さない");
    });
    // 表示範囲より上の関係する行（字下げが浅くなる行）だけを解析し、先頭から全部は解析しない。
    let provisional_work = harness.tokenized;
    assert!(provisional_work < 40, "解析した行: {provisional_work}");
    let expected = harness.fresh(&text);
    let provisional = document.lines();
    for line in visible {
        assert_eq!(
            provisional[line as usize], expected[line as usize],
            "字下げのそろったコードなら推定で正しく塗れる（{line} 行目）"
        );
    }
    assert!(provisional[0].is_empty(), "表示範囲の外は塗らない");

    harness.advance_all(&mut document);
    assert_eq!(
        *document.lines(),
        expected,
        "先頭からの解析で正確な結果になる"
    );
}

#[test]
fn 範囲の結果は変わらなければ同じ_arc_を指す() {
    let mut harness = Harness::new();
    let before = sample(5);
    let after = replace_line(&before, 2, "    const s = \"変更\";");
    let mut document = Document::new(utf16(&before), javascript());
    harness.advance_all(&mut document);
    let old = document.lines();
    document.set_text(utf16(&after));
    harness.advance_all(&mut document);
    let new = document.lines();
    assert!(Arc::ptr_eq(&old[1], &new[1]), "変わっていない行は同じ Arc");
    assert!(
        Arc::ptr_eq(&old[30], &new[30]),
        "編集より後ろの行も同じ Arc"
    );
}

#[test]
fn 左と同じ内容の行は左の結果を借り_変えた行の前後だけを解析する() {
    let mut harness = Harness::new();
    let original = sample(40);
    let modified = replace_line(&original, 200, "    const s = \"右だけ\";");
    let mut left = Document::new(utf16(&original), javascript());
    harness.advance_all(&mut left);
    harness.tokenized = 0;

    let mut right = Document::new(utf16(&modified), javascript());
    harness.advance_borrowing(&mut right, &left, 1);

    let reparsed = harness.tokenized;
    assert_eq!(
        *right.lines(),
        harness.fresh(&modified),
        "最初から解析した結果と同じ"
    );
    assert!(right.is_complete(), "最後まで解析済み");
    // 変えた行の手前の保存点から、変えた行の後の左の次の保存点まで。全 361 行は解析しない。
    assert!(reparsed <= 40, "解析した行: {reparsed}");
    assert!(
        Arc::ptr_eq(&left.lines()[300], &right.lines()[300]),
        "借りた行は左の結果を共有する"
    );
}

#[test]
fn 行がずれても借り_借りた後の編集も前の結果へ収束する() {
    let mut harness = Harness::new();
    let modified = sample(40);
    let original = modified.replacen('\n', "\nconst added = 1;\nlet more = 2;\n", 3);
    let mut right = Document::new(utf16(&modified), javascript());
    harness.advance_all(&mut right);
    harness.tokenized = 0;

    // 左が後から入った（右の結果を左が借りる）。
    let mut left = Document::new(utf16(&original), javascript());
    harness.advance_borrowing(&mut left, &right, 0);
    let borrowed = harness.tokenized;
    assert_eq!(*left.lines(), harness.fresh(&original), "借りた結果");
    assert!(borrowed < 60, "解析した行: {borrowed}");

    // 借りて写した保存点から解析し直し、編集の後で前の結果へ収束する。
    harness.tokenized = 0;
    let edited = replace_line(&original, 250, "    let edited = 3;");
    left.set_text(utf16(&edited));
    harness.advance_all(&mut left);
    let reparsed = harness.tokenized;
    assert_eq!(*left.lines(), harness.fresh(&edited), "借りた後の編集");
    assert!(reparsed <= 70, "解析し直した行: {reparsed}");
}

#[test]
fn 状態が変わる編集の後は借りずに解析し_最初から解析した結果と同じになる() {
    let mut harness = Harness::new();
    let original = sample(10);
    let modified = replace_line(&original, 3, "    /* 閉じない");
    let mut left = Document::new(utf16(&original), javascript());
    harness.advance_all(&mut left);

    let mut right = Document::new(utf16(&modified), javascript());
    harness.advance_borrowing(&mut right, &left, 1);
    assert_eq!(*right.lines(), harness.fresh(&modified));
}

#[test]
fn 相手の解析が届いていない行は借りない() {
    let mut harness = Harness::new();
    let text = sample(40);
    let mut left = Document::new(utf16(&text), javascript());
    harness.with(|tokenizer| {
        left.advance(tokenizer, 100, None, &InfiniteTimeout)
            .expect("取り消さない");
    });
    harness.tokenized = 0;

    let mut right = Document::new(utf16(&text), javascript());
    harness.advance_borrowing(&mut right, &left, 1);
    let parsed = harness.tokenized;
    assert_eq!(*right.lines(), harness.fresh(&text));
    // 左が解析した 100 行は借り、残りは自分で解析する。
    let lines = right.lines().len();
    assert_eq!(parsed, lines - 100, "解析した行");
}

#[test]
fn セッションは左右が同じ行で片側の結果を共有する() {
    let text = sample(40);
    let mut session = Session::new(ScopedThreads);
    let head = 0..1;
    let mut last: [Option<HighlightResult>; 2] = [None, None];
    let request = |original: &str, modified: &str| HighlightRequest {
        language: Some(Language::JavaScript),
        original: utf16(original),
        modified: utf16(modified),
        visible: [vec![head.clone()], vec![head.clone()]],
    };
    let mut keep = |result: HighlightResult| {
        let slot = usize::from(result.side == Side::Modified);
        last[slot] = Some(result);
    };
    // 右を先に解析し終え、後から左に同じ内容を入れる。
    session
        .run(request("", &text), &InfiniteTimeout, &mut keep)
        .expect("取り消さない");
    session
        .run(request(&text, &text), &InfiniteTimeout, &mut keep)
        .expect("取り消さない");

    let [Some(left), Some(right)] = last else {
        panic!("左右とも結果を渡す");
    };
    assert!(left.complete && right.complete, "解析し終えている");
    let shared = left
        .lines
        .iter()
        .zip(right.lines.iter())
        .filter(|(left, right)| Arc::ptr_eq(left, right))
        .count();
    // 表示範囲を仮に塗った先頭の行と、右の保存点に届くまでの行だけは左で解析する。
    assert!(
        shared + 40 >= left.lines.len(),
        "共有した行: {shared} / {}",
        left.lines.len()
    );
}

#[test]
fn セッションは結果が変わるたびに左右の結果を渡し_最後は全行の正確な結果になる() {
    let mut harness = Harness::new();
    let original = sample(30);
    let modified = replace_line(&original, 100, "    let changed = true;");
    let mut session = Session::new(ScopedThreads);
    let mut results: Vec<HighlightResult> = Vec::new();
    // 左は先頭、右は途中を表示している。
    let top = 0..100;
    let middle = line_start(&modified, 200)..line_start(&modified, 230);
    let request = HighlightRequest {
        language: Some(Language::JavaScript),
        original: utf16(&original),
        modified: utf16(&modified),
        visible: [vec![top], vec![middle]],
    };
    session
        .run(request.clone(), &InfiniteTimeout, &mut |result| {
            results.push(result);
        })
        .expect("取り消さない");

    for (side, text) in [(Side::Original, &original), (Side::Modified, &modified)] {
        let last = results
            .iter()
            .rfind(|result| result.side == side)
            .expect("左右とも結果を渡す");
        assert!(last.complete, "{side:?} は解析し終えている");
        assert_eq!(*last.lines, harness.fresh(text), "{side:?} の結果");
        assert_eq!(*last.text, *utf16(text), "{side:?} の元のテキスト");
    }

    results.clear();
    session
        .run(request, &InfiniteTimeout, &mut |result| {
            results.push(result);
        })
        .expect("取り消さない");
    assert!(results.is_empty(), "同じ入力では何も渡さない");
}

#[test]
fn 仮の色が正確な色と同じでも_解析し終えたら完了の結果を渡す() {
    let text = sample(4);
    // 表示している先頭の行を、色の分かれ目が変わらない形で書き換える（打鍵でよくある）。仮に塗った色が
    // 正確な色と同じなので、解析し終えても行の結果は変わらない。
    let edited = replace_line(&text, 0, "// ブロック 9");
    let mut session = Session::new(ScopedThreads);
    let mut last: [Option<HighlightResult>; 2] = [None, None];
    let mut keep = |result: HighlightResult| {
        let slot = usize::from(result.side == Side::Modified);
        last[slot] = Some(result);
    };
    session
        .run(full_request(&text, &text), &InfiniteTimeout, &mut keep)
        .expect("取り消さない");
    session
        .run(full_request(&text, &edited), &InfiniteTimeout, &mut keep)
        .expect("取り消さない");

    let [_, Some(right)] = &last else {
        panic!("右の結果を渡す");
    };
    assert_eq!(*right.text, *utf16(&edited), "今の入力の結果");
    assert!(right.complete, "解析し終えたことを渡す");
}

#[test]
fn plain_text_を選ぶと解析状態を捨てる() {
    let mut session = Session::new(ScopedThreads);
    let head = 0..1;
    let request = HighlightRequest {
        language: None,
        original: utf16("const a = 1;"),
        modified: utf16("const a = 2;"),
        visible: [vec![head.clone()], vec![head]],
    };
    let mut emitted = 0;
    session
        .run(request, &InfiniteTimeout, &mut |_| emitted += 1)
        .expect("取り消さない");
    assert_eq!(emitted, 0, "Plain Text では結果を渡さない");
}

/// `ScopedThreads` で動かし、呼ばれた回数を数える。
#[derive(Debug, Default)]
struct Counted {
    calls: Arc<AtomicUsize>,
}

impl Parallel for Counted {
    fn join(&self, original: Work<'_>, modified: Work<'_>) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        ScopedThreads.join(original, modified);
    }
}

/// 同じスレッドで左、右の順に動かし、呼ばれた回数を数える。取り消しの位置がスレッドの順で変わらない
/// ので、乱択のテストが落ちた種をそのまま再現できる。
#[derive(Debug, Default)]
struct Sequential {
    calls: Arc<AtomicUsize>,
}

impl Parallel for Sequential {
    fn join(&self, original: Work<'_>, modified: Work<'_>) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        original();
        modified();
    }
}

/// 並行のテストで使う、並行にする下限。既定の値に左右されずに、小さな入力で並行の道を通す。
const TEST_SPLIT_MIN: u32 = 64;

/// `remaining` 回だけ有効を返し、その後は取り消す（左右のスレッドから呼べる版）。
struct CancelAfterShared {
    remaining: AtomicU32,
}

impl Timeout for CancelAfterShared {
    fn is_valid(&self) -> bool {
        self.remaining
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .is_ok()
    }
}

/// sample と共通の行がない JS（`rows` 行）。
fn other_sample(rows: usize) -> String {
    (0..rows).fold(String::new(), |mut text, i| {
        writeln!(text, "let v{i} = [{i}, \"値 {i}\"]; // 行 {i}")
            .expect("String への書き込みは失敗しない");
        text
    })
}

fn full_request(original: &str, modified: &str) -> HighlightRequest {
    let head = 0..1;
    HighlightRequest {
        language: Some(Language::JavaScript),
        original: utf16(original),
        modified: utf16(modified),
        visible: [vec![head.clone()], vec![head]],
    }
}

/// 左右それぞれの最後の結果。
fn last_results(results: &[HighlightResult]) -> [&HighlightResult; 2] {
    [Side::Original, Side::Modified].map(|side| {
        results
            .iter()
            .rfind(|result| result.side == side)
            .expect("左右とも結果を渡す")
    })
}

#[test]
fn 全面置換では左右を並行して解析し_最初から解析した結果と同じ色になる() {
    let mut harness = Harness::new();
    let (original, modified) = (sample(40), other_sample(400));
    let counted = Counted::default();
    let calls = Arc::clone(&counted.calls);
    let mut session = Session::new(counted).with_split_min_backlog(TEST_SPLIT_MIN);
    let mut results = Vec::new();
    session
        .run(
            full_request(&original, &modified),
            &InfiniteTimeout,
            &mut |result| results.push(result),
        )
        .expect("取り消さない");

    assert_eq!(calls.load(Ordering::Relaxed), 1, "並行して解析した");
    for (last, text) in last_results(&results)
        .into_iter()
        .zip([&original, &modified])
    {
        assert!(last.complete, "{:?} は解析し終えている", last.side);
        // 左右のスレッドが ID を振る順は決まらないので、ID でなく色の組で比べる。
        assert_eq!(
            colored(text, &last.lines, &last.styles),
            harness.fresh_spans(text),
            "{:?} の結果",
            last.side
        );
    }
}

#[test]
fn 左右がほとんど同じなら並行にせず借りる() {
    let original = sample(40);
    let modified = replace_line(&original, 100, "    let changed = true;");
    let counted = Counted::default();
    let calls = Arc::clone(&counted.calls);
    let mut session = Session::new(counted).with_split_min_backlog(TEST_SPLIT_MIN);
    session
        .run(
            full_request(&original, &modified),
            &InfiniteTimeout,
            &mut |_| {},
        )
        .expect("取り消さない");
    assert_eq!(calls.load(Ordering::Relaxed), 0, "並行にしない");
}

#[test]
fn 既定では短い側の解析の残りが_1_万行を超えたときだけ並行にする() {
    let text = |name: &str, lines: usize| {
        (0..lines)
            .map(|i| format!("let {name}{i} = {i};"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    for (lines, expected) in [(10_000, 0), (10_001, 1)] {
        let counted = Counted::default();
        let calls = Arc::clone(&counted.calls);
        let mut session = Session::new(counted);
        // 並行にするかを決めたら、すぐに取り消す（全行は解析しない）。
        let cancel = CancelAfterShared {
            remaining: AtomicU32::new(16),
        };
        let _outcome = session.run(
            full_request(&text("a", lines), &text("b", lines)),
            &cancel,
            &mut |_| {},
        );
        assert_eq!(calls.load(Ordering::Relaxed), expected, "{lines} 行");
    }
}

#[test]
fn 並行して解析している途中で取り消されても_次は続きから最後まで解析する() {
    let mut harness = Harness::new();
    let (original, modified) = (sample(40), other_sample(400));
    let mut session = Session::new(ScopedThreads).with_split_min_backlog(TEST_SPLIT_MIN);
    let cancel = CancelAfterShared {
        remaining: AtomicU32::new(400),
    };
    let stopped = session.run(full_request(&original, &modified), &cancel, &mut |_| {});
    assert_eq!(stopped, Err(Cancelled), "取り消しで止まる");

    let mut results = Vec::new();
    session
        .run(
            full_request(&original, &modified),
            &InfiniteTimeout,
            &mut |result| results.push(result),
        )
        .expect("取り消さない");
    for (last, text) in last_results(&results)
        .into_iter()
        .zip([&original, &modified])
    {
        assert!(last.complete, "{:?} は解析し終えている", last.side);
        assert_eq!(
            colored(text, &last.lines, &last.styles),
            harness.fresh_spans(text),
            "{:?} の結果",
            last.side
        );
    }
}

#[test]
fn 並行の片側が_panic_したら_もう片側は最後まで進み_元の_panic_をジョブのスレッドで投げ直す() {
    let (original, modified) = (sample(40), other_sample(400));
    let mut session = Session::new(ScopedThreads).with_split_min_backlog(TEST_SPLIT_MIN);
    let mut modified_sent = 0;
    let mut original_results = Vec::new();
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        session.run(
            full_request(&original, &modified),
            &InfiniteTimeout,
            &mut |result: HighlightResult| match result.side {
                Side::Original => original_results.push(result),
                Side::Modified => {
                    modified_sent += 1;
                    // 1 回目は並行にする前（表示範囲の仮の塗り）に渡す。2 回目は並行の解析のスレッドから渡る。
                    assert!(modified_sent < 2, "右の結果で止める");
                }
            },
        )
    }));

    let payload = outcome.expect_err("片側の panic を投げ直す");
    // 書式の引数がない panic の payload は &'static str。
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("右の結果で止める"),
        "元の panic のまま"
    );
    assert!(
        original_results
            .last()
            .is_some_and(|result| result.complete),
        "左は最後まで解析した"
    );
}

/// 左の仕事だけを動かす、契約を守らない並行の口。
#[derive(Debug)]
struct OriginalOnly;

impl Parallel for OriginalOnly {
    fn join(&self, original: Work<'_>, _modified: Work<'_>) {
        original();
    }
}

#[test]
#[should_panic(expected = "動かさなかった")]
fn 並行の口が片側を動かさなかったら_panic_する() {
    let mut session = Session::new(OriginalOnly).with_split_min_backlog(TEST_SPLIT_MIN);
    let _outcome = session.run(
        full_request(&sample(40), &other_sample(400)),
        &InfiniteTimeout,
        &mut |_| {},
    );
}

/// 再現できる乱数（xorshift64*）。性質テストの入力を作る。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// `0..n` の中の 1 つ。
    fn below(&mut self, n: usize) -> usize {
        let n = u64::try_from(n).expect("usize は u64 に収まる");
        usize::try_from(self.next() % n).expect("n より小さい")
    }
}

/// 解析の状態を変える行（閉じないコメント・テンプレート文字列・ブロック）を多めに混ぜた、編集で入れる行。
const EDIT_LINES: [&str; 12] = [
    "/* 閉じないコメント",
    "*/",
    "let t = `テンプレート ${a}",
    "}`;",
    "// コメント",
    "let x = 1;",
    "    return a + b;",
    "const s = \"文字列",
    "",
    "function g(a) {",
    "}",
    "    if (a) {",
];

/// 行を 1 つ置き換えるか、足すか、消す。
fn edit_randomly(text: &str, rng: &mut Rng) -> String {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let at = rng.below(lines.len());
    let line = EDIT_LINES[rng.below(EDIT_LINES.len())];
    match rng.below(3) {
        0 => lines[at] = line,
        1 => lines.insert(at, line),
        _ if lines.len() > 1 => {
            lines.remove(at);
        }
        _ => {}
    }
    lines.join("\n")
}

/// 種 `seed` で決まる編集と取り消しを `session` で 12 回続け、解析し終えるたびに、左右の色が
/// 最初から解析した色と同じかを確かめる。
fn check_random_edits(session: &mut Session, seed: u64, kind: &str, harness: &mut Harness) {
    let mut rng = Rng(seed);
    let mut texts = [sample(4), sample(4)];
    // 左右それぞれの最後の結果。変わらなかった側は渡されないので、前の回の結果を持ち越す。
    let mut latest: [Option<HighlightResult>; 2] = [None, None];
    for step in 0..12 {
        if rng.below(6) == 0 {
            // 片側を別の内容に置き換え、借りられない（並行の）道を通す。
            let rows = 10 + rng.below(40);
            texts[rng.below(2)] = other_sample(rows);
        } else {
            let side = rng.below(2);
            texts[side] = edit_randomly(&texts[side], &mut rng);
        }
        let budget = if rng.below(3) == 0 {
            u32::MAX
        } else {
            u32::try_from(rng.below(80)).expect("80 未満")
        };
        let cancel = CancelAfterShared {
            remaining: AtomicU32::new(budget),
        };
        let outcome = session.run(
            full_request(&texts[0], &texts[1]),
            &cancel,
            &mut |result: HighlightResult| {
                let slot = usize::from(result.side == Side::Modified);
                latest[slot] = Some(result);
            },
        );
        if outcome.is_err() {
            continue;
        }
        for (result, text) in latest.iter().zip(&texts) {
            let result = result.as_ref().expect("左右とも結果を渡した");
            let at = format!("seed {seed}（{kind}）の {step} 回目の {:?}", result.side);
            assert!(result.complete, "{at}");
            assert_eq!(*result.text, *utf16(text), "{at} は今の入力の結果");
            assert_eq!(
                colored(text, &result.lines, &result.styles),
                harness.fresh_spans(text),
                "{at}"
            );
        }
    }
}

/// 乱択テストのセッション。入力は数十行なので、1 回に進める行数と並行の下限を小さくし、左右を
/// 交互に少しずつ進めて途中まで進んだ相手から借りる道と、並行の道を通す。
fn small_session(parallel: impl Parallel + 'static) -> Session {
    Session::new(parallel)
        .with_advance_lines(8)
        .with_split_min_backlog(8)
}

#[test]
fn 左右の編集_取り消し_交互と並行をどう組み合わせても_最後は最初から解析した結果と同じ色になる() {
    // 種の数は SNIPDIFF_HIGHLIGHT_SEEDS で増やせる（ときどき多めに回すため）。
    let seeds = std::env::var("SNIPDIFF_HIGHLIGHT_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(32);
    let mut harness = Harness::new();
    let splits = Arc::new(AtomicUsize::new(0));
    let mut shortcuts = Shortcuts::default();
    // seed 26 は、状態が一致しなかった収束の材料が保存点に入る不具合を見つけた並び。
    for seed in 1..=seeds {
        // 同じスレッドで順に動かす口では、通る道が種だけで決まり、落ちた種がそのまま再現する。
        let mut in_order = small_session(Sequential {
            calls: Arc::clone(&splits),
        });
        check_random_edits(&mut in_order, seed, "順に", &mut harness);
        shortcuts = shortcuts + in_order.shortcuts();
        // スレッドで動かす口では、並行の回の取り消しの位置がスレッドの順で変わり、同じ種でも通る道が
        // ぶれる。アプリに近い動きとして、色が合うことだけを確かめる。
        let mut threaded = small_session(ScopedThreads);
        check_random_edits(&mut threaded, seed, "スレッド", &mut harness);
    }
    // 通る道が種だけで決まる「順に」の口で数える。入力の作り方や進め方を変えて、どれかの道を
    // 通らなくなったら気づけるように。
    assert!(splits.load(Ordering::Relaxed) > 0, "並行の道を通った");
    assert!(shortcuts.converged > 0, "収束の道を通った: {shortcuts:?}");
    assert!(
        shortcuts.borrowed_to_frontier > 0,
        "途中まで進んだ相手から借りる道を通った: {shortcuts:?}"
    );
    assert!(
        shortcuts.borrowed_to_checkpoint > 0,
        "相手の保存点まで借りる道を通った: {shortcuts:?}"
    );
}

#[test]
fn ハイライトのスレッドのスタックで_構文の読み込みと正規表現のコンパイルと解析ができる() {
    // アプリは構文の読み込み・正規表現のコンパイル・解析を、どれも 512 KiB のスタックの GCD の
    // スレッドで行う。正規表現のコンパイルは入れ子の深さだけ再帰するので、構文の正規表現をすべて
    // コンパイルして確かめる。あふれたらテストのプロセスごと落ちる。
    // 言語の構文は、Markdown のコードブロックや HTML の script のように、ほかの構文を埋め込む。
    // どの構文の正規表現もコンパイルしうるので、ダンプの全構文の正規表現（約 2.2 万個）を対象にする。1 本のスレッドでは
    // 6 秒ほどかかるので、同じ大きさのスタックのスレッドに分ける。
    let sources: Vec<String> = on_worker_stack(|| {
        let builder = load_syntaxes().into_builder();
        builder
            .syntaxes()
            .iter()
            .flat_map(|definition| definition.contexts.values())
            .flat_map(|context| &context.patterns)
            .filter_map(|pattern| match pattern {
                Pattern::Match(pattern) => Some(pattern.regex.regex_str().to_owned()),
                Pattern::Include(_) => None,
            })
            .collect()
    });
    let threads = thread::available_parallelism().map_or(4, usize::from);
    let failed: Vec<String> = thread::scope(|scope| {
        // 重い正規表現は同じ構文に固まっているので、連続した区間ではなく、飛び飛びに分ける。
        let sources = &sources;
        #[expect(
            clippy::needless_collect,
            reason = "全部のスレッドを起動してから待つ。集めずにつなぐと、1 本ずつ起動して待つことになる"
        )]
        let workers: Vec<_> = (0..threads)
            .map(|first| {
                thread::Builder::new()
                    .stack_size(WORKER_STACK_SIZE)
                    .spawn_scoped(scope, move || {
                        sources
                            .iter()
                            .skip(first)
                            .step_by(threads)
                            .filter(|regex| Regex::try_compile(regex).is_some())
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .expect("スレッドを作れる")
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("コンパイルのスレッドが panic しない"))
            .collect()
    });
    // 後方参照（`\1` など）を含む終わりの正規表現は、解析のときに始まりの一致で置き換えてから
    // コンパイルするので、ここでは失敗してよい。
    let unexpected: Vec<&String> = failed
        .iter()
        .filter(|regex| !(1..=9).any(|n| regex.contains(&format!("\\{n}"))))
        .collect();
    assert!(
        sources.len() > 10_000 && unexpected.is_empty(),
        "{} 個のうち、後方参照なしで失敗した正規表現: {unexpected:?}",
        sources.len()
    );

    on_worker_stack(|| {
        // 言語ごとに、構文を選んで数行を解析する。
        let text = "fn main() { let x = \"a\"; } // c\n<div class=\"a\">b</div>\n# h\n- a: 1\n";
        for language in Language::ALL {
            let mut session = Session::new(ScopedThreads);
            session
                .run(
                    HighlightRequest {
                        language: Some(language),
                        ..full_request(text, text)
                    },
                    &InfiniteTimeout,
                    &mut |_| {},
                )
                .expect("取り消さない");
        }
        // 並行の右側のスレッドも同じ大きさで作られ、構文の複製の正規表現をそこでコンパイルする。
        let mut session = Session::new(ScopedThreads).with_split_min_backlog(TEST_SPLIT_MIN);
        session
            .run(
                full_request(&sample(40), &other_sample(400)),
                &InfiniteTimeout,
                &mut |_| {},
            )
            .expect("取り消さない");
    });
}

/// `work` を、ハイライトのスレッドと同じ大きさのスタックのスレッドで動かす。
fn on_worker_stack<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    thread::scope(|scope| {
        thread::Builder::new()
            .stack_size(WORKER_STACK_SIZE)
            .spawn_scoped(scope, work)
            .expect("スレッドを作れる")
            .join()
            .expect("解析のスレッドが panic しない")
    })
}

#[test]
fn 行数か長さが_monaco_の上限を超えたら大きすぎる() {
    assert!(
        !is_too_large(&utf16(&"\n".repeat(MAX_LINES - 1))),
        "上限ちょうどの行数"
    );
    assert!(is_too_large(&utf16(&"\n".repeat(MAX_LINES))), "上限 + 1 行");
    assert!(
        !is_too_large(&vec![u16::from(b'a'); MAX_TEXT_LEN]),
        "上限ちょうどの長さ"
    );
    assert!(
        is_too_large(&vec![u16::from(b'a'); MAX_TEXT_LEN + 1]),
        "上限 + 1 文字"
    );
}

#[test]
fn 片側が大きすぎたら_両側とも色のない結果を渡し_次の小さな入力では解析し直す() {
    let mut harness = Harness::new();
    let small = sample(2);
    let huge = "\n".repeat(MAX_LINES);
    let mut session = Session::new(ScopedThreads);
    let mut results = Vec::new();
    session
        .run(
            full_request(&small, &huge),
            &InfiniteTimeout,
            &mut |result| results.push(result),
        )
        .expect("取り消さない");
    let [original, modified] = last_results(&results);
    for result in [original, modified] {
        assert!(
            result.complete && result.lines.is_empty(),
            "{:?} は色を付けない",
            result.side
        );
    }
    assert_eq!(*original.text, *utf16(&small), "今の入力の結果として渡す");

    let mut results = Vec::new();
    session
        .run(
            full_request(&small, &small),
            &InfiniteTimeout,
            &mut |result| results.push(result),
        )
        .expect("取り消さない");
    let [original, _] = last_results(&results);
    assert_eq!(
        colored(&small, &original.lines, &original.styles),
        harness.fresh_spans(&small)
    );
}
