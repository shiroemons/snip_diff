//! Compact の文字範囲の試験。正解は tools/diff-oracle が版を固定した Monaco と jsdiff から、現行の Compact と
//! 同じ手順で作った tests/fixtures/compact の JSON（作り直しと確認の方法は tools/diff-oracle/oracle.mjs の冒頭を見る）。

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use super::{
    CancelAfter, SteppingClock, abbreviate, diff_lines, fixture_input, fixture_options, read_json,
    to_oracle_json,
};
use crate::diff::compact::split_range_to_single_line;
use crate::diff::{
    CompactLimits, CompactRange, CompactRangeKind, CompactRanges, CompactText,
    DetailedLineRangeMapping, InfiniteTimeout, LineRange, LinesDiff, Position, Range, RangeMapping,
    SystemClock, Timeout, compute_compact_ranges_with,
};
use crate::text::{LF, LineIndex};

/// 行を LF でつないだ全文と、その索引（Compact の入力）。
pub(super) struct Document {
    text: Vec<u16>,
    lines: LineIndex,
}

impl Document {
    pub(super) fn from_lines(lines: &[Vec<u16>]) -> Self {
        let text = lines.join(&[LF][..]);
        let lines = LineIndex::new(&text);
        Self { text, lines }
    }

    fn from_str(text: &str) -> Self {
        let text: Vec<u16> = text.encode_utf16().collect();
        let lines = LineIndex::new(&text);
        Self { text, lines }
    }

    pub(super) fn side(&self) -> CompactText<'_> {
        CompactText {
            text: &self.text,
            lines: &self.lines,
        }
    }
}

const fn class_name(kind: CompactRangeKind) -> &'static str {
    match kind {
        CompactRangeKind::Delete => "compact-diff-delete",
        CompactRangeKind::Insert => "compact-diff-insert",
        CompactRangeKind::EmptyLineDelete => "compact-diff-empty-line-delete",
        CompactRangeKind::EmptyLineInsert => "compact-diff-empty-line-insert",
    }
}

/// 範囲を tools/diff-oracle の装飾と同じ形（`[行, 開始列, 終了列, クラス名]`、列は 1 始まり）にする。
pub(super) fn decorations_json(ranges: &CompactRanges) -> Value {
    let side = |ranges: &[CompactRange]| -> Value {
        ranges
            .iter()
            .map(|r| serde_json::json!([r.line, r.start + 1, r.end + 1, class_name(r.kind)]))
            .collect()
    };
    serde_json::json!({ "original": side(&ranges.original), "modified": side(&ranges.modified) })
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/compact")
}

/// 製品の上限（作業量）に当たると分かっているフィクスチャ。500 文字を超える置換の文字の変更が 1 つにまとまり、
/// 比べ直すには上限を超える作業量が要る。jsdiff の移植の確認には使えるので、上限なしで照合する。
const OVER_DEFAULT_LIMITS: &[&str] = &["large-replace.json"];

/// 差分（Rust の移植）から求めた Compact の範囲が、現行（Monaco と jsdiff）の装飾と完全に一致すること。
/// 現行の `diffChars` には上限がないので、上限なしで照合する。
///
/// 加えて、製品の上限（編集距離と作業量）でも同じ結果になることを確かめる。上限に当たるのは
/// `OVER_DEFAULT_LIMITS` のフィクスチャだけで、上限の値を下げてほかのフィクスチャが粗くなったら失敗する。
/// 壁時計の保険は外す（debug ビルドや混んだ CI で効くと、結果が時間で変わるため）。
#[test]
fn matches_compact_fixtures() {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .expect("tests/fixtures/compact を読めない")
        .map(|entry| entry.expect("ディレクトリの項目を読めない").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    assert!(
        paths.len() >= 20,
        "フィクスチャが足りない（{} 件）",
        paths.len()
    );

    let mut checked = 0;
    let mut failures = Vec::new();
    for path in &paths {
        let name = path.file_name().map_or_default(|n| n.to_string_lossy());
        let fixture = read_json(path);
        let (original, modified) = fixture_input(&fixture);
        let (original_doc, modified_doc) = (
            Document::from_lines(&original),
            Document::from_lines(&modified),
        );
        let over_default_limits = OVER_DEFAULT_LIMITS.contains(&name.as_ref());
        let mut hit_default_limits = false;
        for result in fixture["results"].as_array().expect("results がない") {
            let options = fixture_options(&result["options"]);
            let diff = diff_lines(&original, &modified, &options);
            let expected_diff = serde_json::json!({ "hitTimeout": result["hitTimeout"], "changes": result["changes"] });
            let actual_diff = to_oracle_json(&diff);
            if actual_diff != expected_diff {
                failures.push(format!(
                    "{name} {}: 差分が Monaco と違う\n  期待: {}\n  実際: {}",
                    result["options"],
                    abbreviate(&expected_diff),
                    abbreviate(&actual_diff),
                ));
                continue;
            }
            let ranges = compact(&diff, &original_doc, &modified_doc, &UNLIMITED);
            let actual = decorations_json(&ranges);
            if actual != result["decorations"] {
                failures.push(format!(
                    "{name} {}: Compact の範囲が違う\n  期待: {}\n  実際: {}",
                    result["options"],
                    abbreviate(&result["decorations"]),
                    abbreviate(&actual),
                ));
            }
            let limits = CompactLimits {
                max_computation_time_ms: 0,
                ..CompactLimits::DEFAULT
            };
            let limited = compact(&diff, &original_doc, &modified_doc, &limits);
            if limited.coarse_char_changes > 0 {
                hit_default_limits = true;
                if !over_default_limits {
                    failures.push(format!(
                        "{name} {}: 製品の上限に当たった（粗く塗った文字の変更 {} 個、作業量 {}）",
                        result["options"], limited.coarse_char_changes, limited.work,
                    ));
                }
            } else if (&limited.original, &limited.modified) != (&ranges.original, &ranges.modified)
            {
                failures.push(format!(
                    "{name} {}: 上限に当たらないのに、製品の上限で結果が変わった",
                    result["options"]
                ));
            }
            checked += 1;
        }
        if over_default_limits && !hit_default_limits {
            failures.push(format!(
                "{name}: 製品の上限に当たらなくなった（OVER_DEFAULT_LIMITS から外す）"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} 件が現行と違う（照合した {checked} 件）:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

const fn position(line: u32, column: u32) -> Position {
    Position { line, column }
}

const fn range(start: (u32, u32), end: (u32, u32)) -> Range {
    Range {
        start: position(start.0, start.1),
        end: position(end.0, end.1),
    }
}

/// 両側の同じ行の範囲の、同じ範囲どうしの文字の変更。
const fn char_change(start: (u32, u32), end: (u32, u32)) -> RangeMapping {
    RangeMapping {
        original: range(start, end),
        modified: range(start, end),
    }
}

fn diff_of(changes: Vec<DetailedLineRangeMapping>) -> LinesDiff {
    LinesDiff {
        changes,
        hit_timeout: false,
    }
}

/// 両側とも `lines` 行目だけの変更。
fn line_change(line: u32, inner_changes: Option<Vec<RangeMapping>>) -> DetailedLineRangeMapping {
    DetailedLineRangeMapping {
        original: LineRange::new(line, line + 1),
        modified: LineRange::new(line, line + 1),
        inner_changes,
    }
}

const fn text_range(line: u32, start: u32, end: u32, kind: CompactRangeKind) -> CompactRange {
    CompactRange {
        line,
        start,
        end,
        kind,
    }
}

/// 上限なし（jsdiff の `diffChars` を引数なしで呼ぶ現行と同じ）。
pub(super) const UNLIMITED: CompactLimits = CompactLimits {
    max_edit_length: usize::MAX,
    max_work: u64::MAX,
    max_computation_time_ms: 0,
};

fn compact(
    diff: &LinesDiff,
    original: &Document,
    modified: &Document,
    limits: &CompactLimits,
) -> CompactRanges {
    compute_compact_ranges_with(
        diff,
        original.side(),
        modified.side(),
        limits,
        &InfiniteTimeout,
        &SystemClock::new(),
    )
    .expect("取り消していないのに結果がない")
}

// ---- splitRangeToSingleLine（diffUtils.test.ts から移植） ----

fn split(text: &str, range: Range) -> Vec<(u32, u32, u32)> {
    let doc = Document::from_str(text);
    split_range_to_single_line(&doc.lines, range).collect()
}

/// 同じ位置の空の範囲は、塗る範囲にならない。
#[test]
fn split_drops_an_empty_range() {
    assert_eq!(split("0123456789", range((1, 5), (1, 5))), vec![]);
}

/// 1 行の中の範囲は、そのまま 1 つの範囲になる。
#[test]
fn split_keeps_a_single_line_range() {
    assert_eq!(
        split("0123456789", range((1, 5), (1, 10))),
        vec![(1, 5, 10)]
    );
}

/// 複数行の範囲は、行ごとの範囲に分かれる。途中の行は行末（行の長さ + 1 列）まで。
#[test]
fn split_divides_a_multi_line_range_by_line() {
    let text = format!("{}\n{}\n{}", "a".repeat(19), "b".repeat(29), "c".repeat(24));
    assert_eq!(
        split(&text, range((1, 5), (3, 10))),
        vec![(1, 5, 20), (2, 1, 30), (3, 1, 10)]
    );
}

/// 途中の空行は、範囲が空になるので除く。
#[test]
fn split_skips_an_empty_middle_line() {
    let text = format!("{}\n\n{}", "a".repeat(19), "c".repeat(19));
    assert_eq!(
        split(&text, range((1, 5), (3, 10))),
        vec![(1, 5, 20), (3, 1, 10)]
    );
}

/// 2 行にまたがる範囲は、1 行目を行末まで、2 行目を行頭からにする。
#[test]
fn split_handles_a_range_over_two_lines() {
    let line = "x".repeat(49);
    let text = format!("{line}\n{line}\n{line}");
    assert_eq!(
        split(&text, range((2, 10), (3, 15))),
        vec![(2, 10, 50), (3, 1, 15)]
    );
}

// ---- 文字の変更のない変更 ----

/// 文字の変更のない変更は、行全体を塗る。空行は行全体を薄く塗る印にする。片側の行の範囲が空の変更は、文字の変更が
/// あっても使わない（差分エディタの `getLineChanges` が付けない）。
#[test]
fn changes_without_char_changes_paint_whole_lines() {
    use CompactRangeKind::{Delete, EmptyLineDelete, EmptyLineInsert, Insert};
    let original = Document::from_str("keep\nab\n\nc\nkeep");
    let modified = Document::from_str("keep\nxyz\nkeep\nnew\n");
    let diff = diff_of(vec![
        DetailedLineRangeMapping {
            original: LineRange::new(2, 5),
            modified: LineRange::new(2, 3),
            inner_changes: Some(Vec::new()),
        },
        DetailedLineRangeMapping {
            original: LineRange::new(6, 6),
            modified: LineRange::new(4, 6),
            // 片側が空なので使わない。
            inner_changes: Some(vec![char_change((4, 1), (4, 2))]),
        },
    ]);
    let ranges = compact(&diff, &original, &modified, &CompactLimits::DEFAULT);
    assert_eq!(
        ranges.original,
        vec![
            text_range(2, 0, 2, Delete),
            text_range(3, 0, 0, EmptyLineDelete),
            text_range(4, 0, 1, Delete),
        ]
    );
    assert_eq!(
        ranges.modified,
        vec![
            text_range(2, 0, 3, Insert),
            text_range(4, 0, 3, Insert),
            text_range(5, 0, 0, EmptyLineInsert),
        ]
    );
    assert_eq!(ranges.coarse_char_changes, 0);
}

/// 変更のない差分（同じテキストどうし）では、どちらの側も何も塗らない。
#[test]
fn no_changes_paint_nothing() {
    let text = Document::from_str("same\ntext\n");
    let ranges = compact(&diff_of(Vec::new()), &text, &text, &CompactLimits::DEFAULT);
    assert!(ranges.original.is_empty(), "{:?}", ranges.original);
    assert!(ranges.modified.is_empty(), "{:?}", ranges.modified);
    assert_eq!(ranges.coarse_char_changes, 0);
}

/// テキストと食い違う差分（テキストより後ろの行）でも panic せず、範囲の外の行は塗らない。
#[test]
fn lines_outside_the_text_are_not_painted() {
    let original = Document::from_str("a");
    let modified = Document::from_str("b");
    let diff = diff_of(vec![
        DetailedLineRangeMapping {
            original: LineRange::new(1, 4),
            modified: LineRange::new(1, 4),
            inner_changes: None,
        },
        line_change(9, Some(vec![char_change((9, 1), (9, 5))])),
    ]);
    let ranges = compact(&diff, &original, &modified, &CompactLimits::DEFAULT);
    assert_eq!(
        ranges.original,
        vec![text_range(1, 0, 1, CompactRangeKind::Delete)]
    );
    assert_eq!(
        ranges.modified,
        vec![text_range(1, 0, 1, CompactRangeKind::Insert)]
    );
}

/// Monaco のモデルの癖: 比べる文字列はサロゲートペアの間の端を外へ広げて取り出すが、塗る位置の起点は広げる前の
/// 位置から数える。上位サロゲートが同じ絵文字の置換（Monaco の文字の変更は下位サロゲートだけ）では、塗る範囲が
/// 1 単位後ろへずれ、下位サロゲートと次の文字を塗る（現行の見た目のまま）。
#[test]
fn surrogate_pair_boundaries_shift_the_painted_range_like_monaco() {
    let original = Document::from_str("a\u{1F600}b");
    let modified = Document::from_str("a\u{1F601}b");
    let diff = diff_of(vec![line_change(
        1,
        Some(vec![char_change((1, 3), (1, 4))]),
    )]);
    let ranges = compact(&diff, &original, &modified, &CompactLimits::DEFAULT);
    assert_eq!(
        ranges.original,
        vec![text_range(1, 2, 4, CompactRangeKind::Delete)]
    );
    assert_eq!(
        ranges.modified,
        vec![text_range(1, 2, 4, CompactRangeKind::Insert)]
    );
}

// ---- 上限の経路 ----

/// "xabcx" と "xabdx" の行が `lines` 行ずつあり、各行に "abc" と "abd" の文字の変更が 1 つある入力。
/// diffChars は c を消して d を足す（編集距離 2）。文字の変更は行頭から始めない（次の行へ広げる整えに
/// 掛からないようにし、どの行も同じ作業量にするため）。
fn small_char_change_input(lines: u32) -> (Document, Document, LinesDiff) {
    let text = |line: &str| vec![line; lines as usize].join("\n");
    let original = Document::from_str(&text("xabcx"));
    let modified = Document::from_str(&text("xabdx"));
    let diff = diff_of(
        (1..=lines)
            .map(|line| line_change(line, Some(vec![char_change((line, 2), (line, 5))])))
            .collect(),
    );
    (original, modified, diff)
}

/// diffChars で比べ直した範囲（c と d だけ）。
fn exact_ranges(line: u32) -> (CompactRange, CompactRange) {
    (
        text_range(line, 3, 4, CompactRangeKind::Delete),
        text_range(line, 3, 4, CompactRangeKind::Insert),
    )
}

/// Monaco の文字範囲をそのまま塗った範囲（"abc" と "abd" の全体）。
fn coarse_ranges(line: u32) -> (CompactRange, CompactRange) {
    (
        text_range(line, 1, 4, CompactRangeKind::Delete),
        text_range(line, 1, 4, CompactRangeKind::Insert),
    )
}

fn assert_painted(ranges: &CompactRanges, expected: &[(CompactRange, CompactRange)]) {
    let (original, modified): (Vec<_>, Vec<_>) = expected.iter().copied().unzip();
    assert_eq!(ranges.original, original, "元の側");
    assert_eq!(ranges.modified, modified, "変更後の側");
}

/// 編集距離が `max_edit_length` を超えた文字の変更は、Monaco の文字範囲をそのまま塗り、粗く塗った数に入る。
/// ちょうどなら比べ直す（jsdiff の `maxEditLength` と同じく上限を含む）。
#[test]
fn edit_distance_over_the_limit_paints_the_monaco_range() {
    let (original, modified, diff) = small_char_change_input(1);
    let limits = |max_edit_length| CompactLimits {
        max_edit_length,
        ..UNLIMITED
    };
    let ranges = compact(&diff, &original, &modified, &limits(1));
    assert_painted(&ranges, &[coarse_ranges(1)]);
    assert_eq!(ranges.coarse_char_changes, 1);
    assert!(!ranges.hit_deadline);

    let ranges = compact(&diff, &original, &modified, &limits(2));
    assert_painted(&ranges, &[exact_ranges(1)]);
    assert_eq!(ranges.coarse_char_changes, 0);
}

/// 製品の上限は設計書 3 章の値（1 回の編集距離 4,096、保険の壁時計 500ms）。
#[test]
fn default_limits_follow_the_design() {
    assert_eq!(CompactLimits::DEFAULT.max_edit_length, 4096);
    assert_eq!(CompactLimits::DEFAULT.max_computation_time_ms, 500);
    assert_eq!(CompactLimits::default(), CompactLimits::DEFAULT);
}

/// 作業量の上限は再計算全体で共有する。尽きた後の文字の変更は、比べ直さずに Monaco の文字範囲を塗る。
/// 時計を見ないので、何度計算しても、どの機械でも同じ文字の変更が粗くなる。
#[test]
fn work_budget_is_shared_by_all_char_changes() {
    let (original, modified, diff) = small_char_change_input(1);
    let one = compact(&diff, &original, &modified, &UNLIMITED);
    assert!(one.work > 0, "作業量を数えていない");

    let (original, modified, diff) = small_char_change_input(3);
    let all = compact(&diff, &original, &modified, &UNLIMITED);
    assert_eq!(all.work, 3 * one.work, "作業量は文字の変更ごとに足される");

    // 1 つ目の分だけの作業量なら、1 つ目は比べ直し、残りは粗く塗る。
    let limits = CompactLimits {
        max_work: one.work,
        ..UNLIMITED
    };
    let ranges = compact(&diff, &original, &modified, &limits);
    assert_painted(
        &ranges,
        &[exact_ranges(1), coarse_ranges(2), coarse_ranges(3)],
    );
    assert_eq!(ranges.coarse_char_changes, 2);
    assert!(!ranges.hit_deadline, "作業量の上限を壁時計と取り違えた");
    // 時計が速くても結果は変わらない（作業量が先に尽きたら時計を見ない）。
    let clock = SteppingClock::new(Duration::from_secs(3600));
    let with_clock = compute_compact_ranges_with(
        &diff,
        original.side(),
        modified.side(),
        &CompactLimits {
            max_work: 0,
            max_computation_time_ms: 1,
            ..UNLIMITED
        },
        &InfiniteTimeout,
        &clock,
    )
    .expect("取り消していないのに結果がない");
    assert_painted(
        &with_clock,
        &[coarse_ranges(1), coarse_ranges(2), coarse_ranges(3)],
    );
    assert!(!with_clock.hit_deadline, "作業量が尽きた後に時計を見た");
}

/// 片側が空の文字の変更は、探索せずに jsdiff と同じ結果（部品 1 つ）を作る。作業量を使わず、作業量が尽きた後や
/// 編集距離の上限を超える長さでも、粗く塗った数に入らない。
#[test]
fn one_sided_char_changes_need_no_search() {
    let original = Document::from_str("ab\nab");
    let long = "y".repeat(5000);
    let modified = Document::from_str(&format!("aXb\na{long}b"));
    let diff = diff_of(vec![
        line_change(
            1,
            Some(vec![RangeMapping {
                original: range((1, 2), (1, 2)),
                modified: range((1, 2), (1, 3)),
            }]),
        ),
        line_change(
            2,
            Some(vec![RangeMapping {
                original: range((2, 2), (2, 2)),
                modified: range((2, 2), (2, 5002)),
            }]),
        ),
    ]);
    let limits = CompactLimits {
        max_work: 0,
        ..CompactLimits::DEFAULT
    };
    let ranges = compact(&diff, &original, &modified, &limits);
    assert_eq!(ranges.original, vec![]);
    assert_eq!(
        ranges.modified,
        vec![
            text_range(1, 1, 2, CompactRangeKind::Insert),
            text_range(2, 1, 5001, CompactRangeKind::Insert),
        ]
    );
    assert_eq!(ranges.coarse_char_changes, 0);
    assert_eq!(ranges.work, 0);
}

/// 壁時計の期限は保険。時計が進みすぎたら、残りの文字の変更を粗く塗り、`hit_deadline` を立てる。
#[test]
fn wall_clock_deadline_is_insurance() {
    let (original, modified, diff) = small_char_change_input(3);
    let limits = |max_computation_time_ms| CompactLimits {
        max_computation_time_ms,
        ..UNLIMITED
    };
    // 時計を読むたびに 1 秒進むので、最初の確認で 1ms の期限を超える。
    let clock = SteppingClock::new(Duration::from_secs(1));
    let ranges = compute_compact_ranges_with(
        &diff,
        original.side(),
        modified.side(),
        &limits(1),
        &InfiniteTimeout,
        &clock,
    )
    .expect("期限は取り消しではないので結果を返す");
    assert!(ranges.hit_deadline, "期限が効いたことを返していない");
    assert_painted(
        &ranges,
        &[coarse_ranges(1), coarse_ranges(2), coarse_ranges(3)],
    );
    assert_eq!(ranges.coarse_char_changes, 3);

    // 期限が 0 なら、時計がどれだけ進んでも打ち切らない。
    let clock = SteppingClock::new(Duration::from_secs(3600));
    let ranges = compute_compact_ranges_with(
        &diff,
        original.side(),
        modified.side(),
        &limits(0),
        &InfiniteTimeout,
        &clock,
    )
    .expect("取り消していないのに結果がない");
    assert!(!ranges.hit_deadline);
    assert_painted(
        &ranges,
        &[exact_ranges(1), exact_ranges(2), exact_ranges(3)],
    );
}

/// 期限は文字の変更ごとでなく、再計算全体で 1 つ。時計は 1 回読むごとに 1ms 進み、期限の起点で 1 回、
/// 文字の変更の前に 1 回、編集距離 1 と 2 の前に 1 回ずつ読む。
#[test]
fn wall_clock_deadline_is_shared_by_all_char_changes() {
    let (original, modified, diff) = small_char_change_input(3);
    let run = |max_computation_time_ms| {
        let clock = SteppingClock::new(Duration::from_millis(1));
        compute_compact_ranges_with(
            &diff,
            original.side(),
            modified.side(),
            &CompactLimits {
                max_computation_time_ms,
                ..UNLIMITED
            },
            &InfiniteTimeout,
            &clock,
        )
        .expect("期限は取り消しではないので結果を返す")
    };
    // 3ms では、1 つ目の文字の変更の途中（編集距離 2 の前）で尽き、それ以降がすべて粗くなる。
    let ranges = run(3);
    assert!(ranges.hit_deadline);
    assert_painted(
        &ranges,
        &[coarse_ranges(1), coarse_ranges(2), coarse_ranges(3)],
    );
    // 4ms では 1 つ目を比べ直せるが、2 つ目の前で尽きる（文字の変更ごとに期限を延ばさない）。
    let ranges = run(4);
    assert!(ranges.hit_deadline);
    assert_painted(
        &ranges,
        &[exact_ranges(1), coarse_ranges(2), coarse_ranges(3)],
    );
}

/// 取り消されたら（新しい世代が来たら）、途中の結果を返さずに `None` を返す。作業量が尽きた後の、粗く塗るだけの
/// 文字の変更の間も取り消しを見る。
#[test]
fn cancellation_returns_none() {
    let (original, modified, diff) = small_char_change_input(3);
    let run = |cancel: &dyn Timeout, limits: &CompactLimits| {
        compute_compact_ranges_with(
            &diff,
            original.side(),
            modified.side(),
            limits,
            cancel,
            &SystemClock::new(),
        )
    };
    let expected = compact(&diff, &original, &modified, &UNLIMITED);
    let mut calls_to_finish = None;
    for valid_calls in 0..64 {
        let cancel = CancelAfter {
            remaining: Cell::new(valid_calls),
        };
        match run(&cancel, &UNLIMITED) {
            None => {}
            Some(ranges) => {
                assert_eq!(ranges, expected, "取り消していないのに結果が違う");
                calls_to_finish = Some(valid_calls);
                break;
            }
        }
    }
    let calls_to_finish = calls_to_finish.expect("64 回の確認で終わらない");
    assert!(
        calls_to_finish >= 3,
        "文字の変更ごとに取り消しを見ていない（{calls_to_finish} 回で終わった）"
    );

    // 作業量が尽きた後でも、2 つ目の文字の変更の前に取り消しを見て止まる。
    let cancel = CancelAfter {
        remaining: Cell::new(1),
    };
    let exhausted = CompactLimits {
        max_work: 0,
        ..UNLIMITED
    };
    assert_eq!(run(&cancel, &exhausted), None);
}

/// 長い行どうしの文字の変更でも、再帰しないので小さいスタックで最後まで動く。上限に当たったら行全体を塗る。
#[test]
fn huge_char_change_runs_on_a_small_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            // xorshift32 の乱数で、3 種類の文字の行を 2 つ作る。
            let mut state = 3_u32;
            let mut line = || -> String {
                (0..200_000)
                    .map(|_| {
                        state ^= state << 13;
                        state ^= state >> 17;
                        state ^= state << 5;
                        char::from(b'a' + u8::try_from(state % 3).unwrap_or(0))
                    })
                    .collect()
            };
            let original = Document::from_str(&line());
            let modified = Document::from_str(&line());
            let diff = diff_of(vec![line_change(
                1,
                Some(vec![char_change((1, 1), (1, 200_001))]),
            )]);
            // 作業量の上限は、探索を十分に深く進めつつ、debug ビルドでも時間がかからない値にする。
            let limits = CompactLimits {
                max_work: 2_000_000,
                ..CompactLimits::DEFAULT
            };
            compact(&diff, &original, &modified, &limits)
        })
        .expect("スレッドを作れない");
    let ranges = handle.join().expect("Compact のスレッドが異常終了した");
    assert_eq!(ranges.coarse_char_changes, 1);
    assert_eq!(
        ranges.original,
        vec![text_range(1, 0, 200_000, CompactRangeKind::Delete)]
    );
    assert_eq!(
        ranges.modified,
        vec![text_range(1, 0, 200_000, CompactRangeKind::Insert)]
    );
}
