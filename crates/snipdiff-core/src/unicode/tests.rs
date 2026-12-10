//! Unicode の検出と説明の試験。
//!
//! 強調範囲の正解は、tools/diff-oracle の unicode-oracle.mjs が版を固定した Monaco から作った
//! tests/fixtures/unicode/highlights.json（作り直しと確認の方法は unicode-oracle.mjs の冒頭を見る）。説明の正解は、
//! 現行の translations.json を凍結した写し（tests/fixtures/unicode/translations.json）。

use std::path::PathBuf;

use serde_json::{Value, json};

use super::detect::compute;
use super::lookup::{InvisibleTable, pairs};
use super::tables;
use super::translations::TRANSLATIONS;
use super::{
    Category, ControlGlyph, Description, HighlightKind, TokenKind, UnicodeHighlights,
    compute_highlights, control_glyph, describe, describe_highlight,
};
use crate::session::UnicodeHighlight;
use crate::text::LineIndex;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/unicode")
}

fn read_json(name: &str) -> Value {
    let path = fixtures_dir().join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{} を読めない: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{} が JSON でない: {e}", path.display()))
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// 文字列か、UTF-16 のコードユニットの配列（孤立したサロゲートを含むとき）。
fn decode_text(value: &Value) -> Vec<u16> {
    match value {
        Value::String(text) => utf16(text),
        Value::Array(units) => units
            .iter()
            .map(|unit| {
                u16::try_from(unit.as_u64().expect("コードユニットが数でない"))
                    .expect("コードユニットが 16 ビットを超える")
            })
            .collect(),
        other => panic!("テキストの形が違う: {other}"),
    }
}

fn case_text(case: &Value) -> Vec<u16> {
    if let Some(repeat) = case.get("repeat") {
        let unit = decode_text(&repeat["text"]);
        let times = usize::try_from(repeat["times"].as_u64().expect("times がない"))
            .expect("times が大きすぎる");
        unit.repeat(times)
    } else {
        decode_text(&case["text"])
    }
}

/// 既定の設定（不可視・紛らわしい文字がオン、nonBasicASCII がオフ、コメントと文字列も対象）。
const DEFAULT_OPTIONS: UnicodeHighlight = UnicodeHighlight {
    invisible_characters: true,
    ambiguous_characters: true,
    non_basic_ascii: false,
    include_comments: true,
    include_strings: true,
};

fn fixture_options(value: &Value) -> UnicodeHighlight {
    let flag = |name: &str| {
        value[name]
            .as_bool()
            .unwrap_or_else(|| panic!("{name} がない"))
    };
    UnicodeHighlight {
        invisible_characters: flag("invisibleCharacters"),
        ambiguous_characters: flag("ambiguousCharacters"),
        non_basic_ascii: flag("nonBasicASCII"),
        ..DEFAULT_OPTIONS
    }
}

const fn kind_name(kind: HighlightKind) -> &'static str {
    match kind {
        HighlightKind::Ambiguous => "ambiguous",
        HighlightKind::Invisible => "invisible",
        HighlightKind::NonBasicAscii => "nonBasicAscii",
    }
}

/// Rust の結果を、フィクスチャの形（Monaco のモデルの位置）にする。Monaco のモデルは先頭の BOM を除いたテキストなので、
/// テキストが BOM で始まるときは 1 行目の列を BOM の分だけ戻す。
fn as_fixture(result: &UnicodeHighlights, stripped_bom: bool) -> Value {
    let ranges: Vec<Value> = result
        .ranges
        .iter()
        .map(|range| {
            let shift = u32::from(stripped_bom && range.line == 1);
            json!([
                range.line,
                range.start_column - shift,
                range.end_column - shift,
                kind_name(range.kind)
            ])
        })
        .collect();
    json!({
        "hasMore": result.has_more,
        "ambiguousCharacterCount": result.ambiguous_count,
        "invisibleCharacterCount": result.invisible_count,
        "nonBasicAsciiCharacterCount": result.non_basic_ascii_count,
        "ranges": ranges,
    })
}

/// 範囲の `code_point` が、範囲のテキストの先頭の符号位置（孤立サロゲートならその単位）か。
fn assert_code_points(text: &[u16], index: &LineIndex, result: &UnicodeHighlights, name: &str) {
    for range in &result.ranges {
        let units = &text[range.offsets(index)];
        let expected = char::decode_utf16(units.iter().copied())
            .next()
            .map(|decoded| decoded.map_or_else(|e| u32::from(e.unpaired_surrogate()), u32::from));
        assert_eq!(Some(range.code_point), expected, "{name}: {range:?}");
    }
}

/// Monaco の強調範囲（フィクスチャ）と、移植の出力を比べる。
/// - Monaco の表だけで判定した出力は、Monaco そのまま（monaco）と一致する。
/// - 製品の出力（UCD の属性を足した表）は、Monaco の表に UCD の属性を足して Monaco で計算した出力（snipdiff。
///   monaco と同じときは省いてある）と一致する。
#[test]
fn highlights_match_monaco() {
    let fixture = read_json("highlights.json");
    let cases = fixture["cases"].as_array().expect("cases がない");
    assert!(!cases.is_empty(), "ケースがない");
    let mut compared = 0;
    for case in cases {
        let name = case["name"].as_str().expect("name がない");
        let text = case_text(case);
        let index = LineIndex::new(&text);
        let stripped_bom = match case["bom"].as_str() {
            Some("") => false,
            Some("\u{FEFF}") => true,
            other => panic!("{name}: bom の値が違う: {other:?}"),
        };
        assert_eq!(text.first() == Some(&super::BOM), stripped_bom, "{name}");
        for expected in case["results"].as_array().expect("results がない") {
            let options = fixture_options(&expected["options"]);
            let label = format!("{name} {}", expected["options"]);

            let monaco_only = compute(&text, &index, options, InvisibleTable::Monaco, |_, _| false);
            assert_eq!(
                as_fixture(&monaco_only, stripped_bom),
                expected["monaco"],
                "{label}: Monaco の表だけ"
            );
            assert_code_points(&text, &index, &monaco_only, &label);

            let product = compute_highlights(&text, &index, options, |_, _| false);
            let expected_product = expected
                .get("snipdiff")
                .unwrap_or_else(|| &expected["monaco"]);
            assert_eq!(
                as_fixture(&product, stripped_bom),
                *expected_product,
                "{label}: UCD の属性を足した表"
            );
            assert_code_points(&text, &index, &product, &label);
            for range in &product.ranges {
                assert_eq!(describe_highlight(range).code_point, range.code_point);
            }
            compared += 1;
        }
    }
    assert!(compared >= 50, "比べた結果が少ない: {compared}");
}

#[test]
fn bom_is_not_highlighted_and_columns_count_it() {
    let text = utf16("\u{FEFF}a\u{FEFF}b\n\u{FEFF}c");
    let index = LineIndex::new(&text);
    let result = compute_highlights(&text, &index, DEFAULT_OPTIONS, |_, _| false);
    let found: Vec<_> = result
        .ranges
        .iter()
        .map(|range| {
            (
                range.line,
                range.start_column,
                range.end_column,
                range.offsets(&index),
            )
        })
        .collect();
    // 先頭の BOM だけを除く。位置はテキスト（BOM を含む）の位置で返す。
    assert_eq!(found, [(1, 3, 4, 2..3), (2, 1, 2, 5..6)]);
}

#[test]
fn comments_and_strings_are_hidden_with_the_callers_answer() {
    // 1 行目はコメント、2 行目は文字列の中だとする。
    let text = utf16("// a\u{200B}b\n\"c\u{200B}d\"\ne\u{200B}f");
    let index = LineIndex::new(&text);
    let in_token = |range: &super::HighlightRange, kind| match kind {
        TokenKind::Comment => range.line == 1,
        TokenKind::String => range.line == 2,
    };
    let lines = |result: &UnicodeHighlights| {
        result
            .ranges
            .iter()
            .map(|range| range.line)
            .collect::<Vec<_>>()
    };

    let all = compute_highlights(&text, &index, DEFAULT_OPTIONS, |_, _| {
        panic!("コメントも文字列も対象なら尋ねない")
    });
    assert_eq!(lines(&all), [1, 2, 3]);

    let without_comments = UnicodeHighlight {
        include_comments: false,
        ..DEFAULT_OPTIONS
    };
    let result = compute_highlights(&text, &index, without_comments, in_token);
    assert_eq!(lines(&result), [2, 3]);
    // 隠した範囲も数える（Monaco と同じ）。
    assert_eq!(result.invisible_count, 3);

    let without_strings = UnicodeHighlight {
        include_strings: false,
        ..DEFAULT_OPTIONS
    };
    assert_eq!(
        lines(&compute_highlights(
            &text,
            &index,
            without_strings,
            in_token
        )),
        [1, 3]
    );
}

#[test]
fn nothing_is_detected_when_every_kind_is_off() {
    let text = utf16("x\u{200B}y \u{0430}bc");
    let index = LineIndex::new(&text);
    let options = UnicodeHighlight {
        invisible_characters: false,
        ambiguous_characters: false,
        non_basic_ascii: false,
        ..DEFAULT_OPTIONS
    };
    assert_eq!(
        compute_highlights(&text, &index, options, |_, _| false),
        UnicodeHighlights::default()
    );
}

/// 生成した表が、読む側の前提（偶数の長さ、昇順、重なりのない範囲）を満たす。
#[test]
fn generated_tables_are_sorted() {
    for (name, table) in [
        ("MONACO_INVISIBLE", tables::MONACO_INVISIBLE),
        ("UCD_INVISIBLE", tables::UCD_INVISIBLE),
    ] {
        assert_eq!(table.len() % 2, 0, "{name}");
        let ranges = pairs(table);
        assert!(ranges.iter().all(|&[first, last]| first <= last), "{name}");
        assert!(
            ranges.array_windows::<2>().all(|[a, b]| a[1] + 1 < b[0]),
            "{name} の範囲が昇順でないか、重なる・つながる"
        );
    }
    for (name, table) in [
        ("AMBIGUOUS", tables::AMBIGUOUS),
        ("NAME_ENDS", tables::NAME_ENDS),
    ] {
        assert_eq!(table.len() % 2, 0, "{name}");
        assert!(
            pairs(table).array_windows::<2>().all(|[a, b]| a[0] < b[0]),
            "{name} の文字が昇順でない"
        );
    }
    let ends = pairs(tables::NAME_ENDS);
    assert!(
        ends.array_windows::<2>().all(|[a, b]| a[1] < b[1]),
        "名前の終わりの位置が昇順でない"
    );
    assert_eq!(
        ends.last().map(|&[_, end]| end as usize),
        Some(tables::NAMES.len()),
        "名前の索引が NAMES の終わりで終わらない"
    );
    assert!(
        TRANSLATIONS
            .array_windows::<2>()
            .all(|[a, b]| a.code_point < b.code_point),
        "説明の表が昇順でない"
    );
}

/// UCD の不可視文字の表が、Monaco の計算に足した集合（ucd-invisible.json）と同じ版・同じ範囲。
#[test]
fn ucd_table_matches_the_fixture() {
    let fixture = read_json("ucd-invisible.json");
    assert_eq!(fixture["ucdVersion"].as_str(), Some(super::UCD_VERSION));
    let ranges: Vec<u32> = fixture["ranges"]
        .as_array()
        .expect("ranges がない")
        .iter()
        .flat_map(|range| {
            range
                .as_array()
                .expect("範囲が配列でない")
                .iter()
                .map(|bound| u32::try_from(bound.as_u64().expect("数でない")).expect("大きすぎる"))
        })
        .collect();
    assert_eq!(ranges, tables::UCD_INVISIBLE);
}

/// Trojan Source の双方向の書式制御文字は、すべて不可視文字として強調する（設計書 8 章）。
#[test]
fn trojan_source_characters_are_invisible() {
    for code_point in (0x202A..=0x202E).chain(0x2066..=0x2069) {
        let text: Vec<u16> = [0x61, u16::try_from(code_point).expect("BMP"), 0x62].into();
        let index = LineIndex::new(&text);
        let result = compute_highlights(&text, &index, DEFAULT_OPTIONS, |_, _| false);
        assert_eq!(result.ranges.len(), 1, "U+{code_point:04X}");
        assert_eq!(
            result.ranges[0].kind,
            HighlightKind::Invisible,
            "U+{code_point:04X}"
        );
    }
}

// ---- 現行の説明（translations.json の 74 文字） ----

/// Monaco の表（ja）になく、現行でも枠を描かない文字。説明は現行と同じく返す（設計書 8 章の想定と違う。
/// Monaco の紛らわしい文字の表は 1 文字の ASCII に似た文字だけで、β・κ・τ と合字は入っていない）。
const NOT_HIGHLIGHTED: [u32; 9] = [
    0x03B2, 0x03BA, 0x03C4, 0xFB00, 0xFB01, 0xFB02, 0xFB03, 0xFB04, 0xFB06,
];

/// 枠ではなく、制御文字の記号（renderControlCharacters）で示す文字。
const SHOWN_AS_CONTROL_PICTURES: [u32; 4] = [0x0000, 0x0007, 0x0008, 0x001B];

fn translations_json() -> Value {
    read_json("translations.json")
}

fn optional_text(entry: &Value, key: &str) -> Option<String> {
    entry
        .get(key)
        .map(|value| value.as_str().expect("文字列でない").to_owned())
}

/// 1 文字について、説明が現行（translations.json）と同じことと、現行と同じ方法で示されることを確かめる。
fn check_translated_character(code_point: u32) {
    let json = translations_json();
    let entry = &json[format!("0x{code_point:04x}")];
    assert!(
        entry.is_object(),
        "U+{code_point:04X} が translations.json にない"
    );
    let character = char::from_u32(code_point).expect("文字でない");
    assert_eq!(entry["char"].as_str(), Some(character.to_string().as_str()));

    // 説明は現行と同じ。
    let category = match entry["category"].as_str() {
        Some("ambiguous") => Category::Ambiguous,
        Some("invisible") => Category::Invisible,
        Some("control") => Category::Control,
        other => panic!("category が想定外: {other:?}"),
    };
    let description = describe(code_point).expect("説明がない");
    let expected = Description {
        code_point,
        category,
        name: optional_text(entry, "name").expect("name がない").into(),
        similar: entry.get("similar").map_or_default(|similar| {
            similar
                .as_array()
                .expect("similar が配列でない")
                .iter()
                .map(|text| text.as_str().expect("文字列でない").to_owned().into())
                .collect()
        }),
        description: optional_text(entry, "description")
            .expect("description がない")
            .into(),
        risk: None,
        example: None,
        note: None,
        action: None,
        translated: true,
    };
    let optional = |text: Option<&str>| text.map(str::to_owned);
    assert_eq!(
        Description {
            risk: None,
            example: None,
            note: None,
            action: None,
            ..description.clone()
        },
        expected
    );
    assert_eq!(optional(description.risk), optional_text(entry, "risk"));
    assert_eq!(
        optional(description.example),
        optional_text(entry, "example")
    );
    assert_eq!(optional(description.note), optional_text(entry, "note"));
    assert_eq!(optional(description.action), optional_text(entry, "action"));

    // ASCII の間に置いて、現行と同じ方法で示されるか。
    let text: Vec<u16> = utf16(&format!("x{character}x"));
    let index = LineIndex::new(&text);
    let result = compute_highlights(&text, &index, DEFAULT_OPTIONS, |_, _| false);
    if NOT_HIGHLIGHTED.contains(&code_point) {
        assert_eq!(result.ranges, [], "現行も枠を描かない");
        assert_eq!(control_glyph(text[1], true), None);
    } else if SHOWN_AS_CONTROL_PICTURES.contains(&code_point) {
        assert_eq!(result.ranges, [], "制御文字は枠ではなく記号で示す");
        assert_eq!(
            control_glyph(text[1], true),
            char::from_u32(0x2400 + code_point).map(ControlGlyph::Picture)
        );
    } else {
        let kind = match category {
            Category::Ambiguous => HighlightKind::Ambiguous,
            // 双方向の書式制御文字（現行の分類は control）も、不可視文字として枠を描く。
            Category::Invisible | Category::Control => HighlightKind::Invisible,
            Category::NonBasicAscii => unreachable!("現行の説明にない分類"),
        };
        assert_eq!(result.ranges.len(), 1, "{:?}", result.ranges);
        let range = result.ranges[0];
        assert_eq!(
            (range.line, range.start_column, range.end_column, range.kind),
            (1, 2, 3, kind)
        );
        assert_eq!(describe_highlight(&range), description);
    }
}

/// 74 文字を 1 文字ずつのテストにする（旧テストの 1 文字ずつのテストに対応させる）。
mod each_translated_character {
    use super::check_translated_character;

    macro_rules! translated_characters {
        ($($name:ident => $code_point:literal,)*) => {
            $(
                #[test]
                fn $name() {
                    check_translated_character($code_point);
                }
            )*

            /// テストにした文字の一覧。translations.json の文字と過不足がないことを確かめる。
            pub(super) const ALL: &[u32] = &[$($code_point),*];
        };
    }

    translated_characters! {
        u0000 => 0x0000,
        u0007 => 0x0007,
        u0008 => 0x0008,
        u001b => 0x001B,
        u00a0 => 0x00A0,
        u00ad => 0x00AD,
        u00d7 => 0x00D7,
        u034f => 0x034F,
        u0391 => 0x0391,
        u0392 => 0x0392,
        u0395 => 0x0395,
        u0396 => 0x0396,
        u0399 => 0x0399,
        u039a => 0x039A,
        u039c => 0x039C,
        u039d => 0x039D,
        u039f => 0x039F,
        u03a1 => 0x03A1,
        u03a4 => 0x03A4,
        u03a5 => 0x03A5,
        u03a7 => 0x03A7,
        u03b1 => 0x03B1,
        u03b2 => 0x03B2,
        u03b9 => 0x03B9,
        u03ba => 0x03BA,
        u03bd => 0x03BD,
        u03bf => 0x03BF,
        u03c1 => 0x03C1,
        u03c4 => 0x03C4,
        u0410 => 0x0410,
        u0412 => 0x0412,
        u0415 => 0x0415,
        u041e => 0x041E,
        u0420 => 0x0420,
        u0421 => 0x0421,
        u0425 => 0x0425,
        u0430 => 0x0430,
        u0435 => 0x0435,
        u043e => 0x043E,
        u0440 => 0x0440,
        u0441 => 0x0441,
        u0445 => 0x0445,
        u0455 => 0x0455,
        u0456 => 0x0456,
        u0458 => 0x0458,
        u115f => 0x115F,
        u1160 => 0x1160,
        u17b4 => 0x17B4,
        u17b5 => 0x17B5,
        u180e => 0x180E,
        u2000 => 0x2000,
        u2001 => 0x2001,
        u2002 => 0x2002,
        u200b => 0x200B,
        u200c => 0x200C,
        u200d => 0x200D,
        u200e => 0x200E,
        u200f => 0x200F,
        u202a => 0x202A,
        u202b => 0x202B,
        u202c => 0x202C,
        u202d => 0x202D,
        u202e => 0x202E,
        u202f => 0x202F,
        u205f => 0x205F,
        u2060 => 0x2060,
        u2212 => 0x2212,
        ufb00 => 0xFB00,
        ufb01 => 0xFB01,
        ufb02 => 0xFB02,
        ufb03 => 0xFB03,
        ufb04 => 0xFB04,
        ufb06 => 0xFB06,
        ufeff => 0xFEFF,
    }
}

#[test]
fn every_translated_character_has_a_test() {
    let json = translations_json();
    let mut keys: Vec<u32> = json
        .as_object()
        .expect("translations.json がオブジェクトでない")
        .keys()
        .map(|key| u32::from_str_radix(key.trim_start_matches("0x"), 16).expect("16 進でない"))
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, each_translated_character::ALL);
    assert_eq!(
        TRANSLATIONS
            .iter()
            .map(|translation| translation.code_point)
            .collect::<Vec<_>>(),
        keys,
        "生成した説明の表が translations.json と違う。scripts/gen-unicode-tables.sh で作り直す"
    );
}

#[test]
fn plain_ascii_is_neither_detected_nor_described() {
    let text = utf16("Hello World");
    let index = LineIndex::new(&text);
    assert_eq!(
        compute_highlights(&text, &index, DEFAULT_OPTIONS, |_, _| false),
        UnicodeHighlights::default()
    );
    for code_point in (0x20..=0x7E).chain([0x09, 0x0A]) {
        assert_eq!(describe(code_point), None, "U+{code_point:04X}");
    }
}

#[test]
fn japanese_text_is_neither_detected_nor_described() {
    let text = utf16("こんにちは、世界。日本語の文です");
    let index = LineIndex::new(&text);
    assert_eq!(
        compute_highlights(&text, &index, DEFAULT_OPTIONS, |_, _| false),
        UnicodeHighlights::default()
    );
    for unit in &text {
        assert_eq!(describe(u32::from(*unit)), None, "U+{unit:04X}");
    }
}

/// 現行のツールチップの見出し（分類、説明、セキュリティリスク、例）が、説明に入る。
#[test]
fn the_cyrillic_o_description_matches_the_current_tooltip() {
    let description = describe(0x043E).expect("説明がない");
    assert_eq!(description.category.label(), "紛らわしい文字");
    assert_eq!(description.name, "キリル文字の小文字オー (U+043E)");
    assert!(description.description.starts_with("この文字はキリル文字"));
    let sections = description.sections();
    let headings: Vec<_> = sections.iter().map(|section| section.heading).collect();
    assert_eq!(headings, ["類似文字", "セキュリティリスク/影響", "例"]);
    assert_eq!(sections[0].body, "o (U+006F)");
    assert!(sections[2].body.contains("google.com"));
}

#[test]
fn characters_without_a_translation_get_a_generic_description() {
    let ideographic_space = describe(0x3000).expect("説明がない");
    assert_eq!(ideographic_space.category, Category::Invisible);
    assert_eq!(ideographic_space.name, "IDEOGRAPHIC SPACE (U+3000)");
    assert!(!ideographic_space.translated);
    assert!(ideographic_space.risk.is_some());

    let em_space = describe(0x2003).expect("説明がない");
    assert_eq!(em_space.category, Category::Invisible);
    assert_eq!(em_space.similar, ["  (U+0020)"]);

    let isolate = describe(0x2066).expect("説明がない");
    assert_eq!(isolate.category, Category::Control);
    assert_eq!(isolate.name, "LEFT-TO-RIGHT ISOLATE (U+2066)");
    assert!(isolate.description.contains("書字方向"));

    let start_of_heading = describe(0x0001).expect("説明がない");
    assert_eq!(start_of_heading.category, Category::Control);
    assert_eq!(start_of_heading.name, "START OF HEADING (U+0001)");

    let fullwidth_a = describe(0xFF41).expect("説明がない");
    assert_eq!(fullwidth_a.category, Category::Ambiguous);
    assert_eq!(fullwidth_a.name, "FULLWIDTH LATIN SMALL LETTER A (U+FF41)");
    assert_eq!(fullwidth_a.similar, ["a (U+0061)"]);
    assert!(fullwidth_a.description.contains("'a' (U+0061)"));

    // 未割り当ての Default_Ignorable_Code_Point は名前がない。
    let reserved = describe(0xE0080).expect("説明がない");
    assert_eq!(reserved.category, Category::Invisible);
    assert_eq!(reserved.name, "U+E0080");

    // ASCII 以外の文字として強調しただけの文字。
    let text = utf16("こ");
    let index = LineIndex::new(&text);
    let options = UnicodeHighlight {
        non_basic_ascii: true,
        ..DEFAULT_OPTIONS
    };
    let result = compute_highlights(&text, &index, options, |_, _| false);
    let description = describe_highlight(&result.ranges[0]);
    assert_eq!(description.category, Category::NonBasicAscii);
    assert_eq!(description.name, "U+3053");
}
