//! 差分の振る舞いの試験。正解は tools/diff-oracle が版を固定した Monaco から作った
//! tests/fixtures/diff の JSON（作り直しと確認の方法は tools/diff-oracle/oracle.mjs の冒頭を見る）。

mod compact;
mod oracle;

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use super::sequence::{OffsetRange, Sequence, SequenceDiff};
use super::timeout::{Clock, Deadline, SystemClock};
use super::{
    DetailedLineRangeMapping, DiffOptions, InfiniteTimeout, LineRange, LinesDiff, Timeout,
    compute_lines_diff, compute_lines_diff_with_clock, dynamic_programming, myers,
};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/diff")
}

fn read_json(path: &std::path::Path) -> Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{} を読めない: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{} が JSON でない: {e}", path.display()))
}

/// 行は文字列か、UTF-16 のコードユニットの配列（孤立したサロゲートを含む行）。
fn decode_line(line: &Value) -> Vec<u16> {
    match line {
        Value::String(text) => text.encode_utf16().collect(),
        Value::Array(units) => units
            .iter()
            .map(|unit| {
                u16::try_from(unit.as_u64().expect("コードユニットが数でない"))
                    .expect("コードユニットが 16 ビットを超える")
            })
            .collect(),
        other => panic!("行の形が違う: {other}"),
    }
}

/// tools/diff-oracle/cases.mjs の `generateLines` と同じ規則で行を作る。
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "{n} は Rust の書式ではなく、cases.mjs のテンプレートの行番号の置き場所"
)]
fn generate_lines(spec: &Value) -> Vec<Vec<u16>> {
    let count = spec["lines"].as_u64().expect("lines がない");
    let template = spec["template"].as_str().expect("template がない");
    let rules: Vec<(u64, u64, &str)> = spec["replace"].as_array().map_or_else(Vec::new, |rules| {
        rules
            .iter()
            .map(|rule| {
                (
                    rule["every"].as_u64().expect("every がない"),
                    rule["remainder"].as_u64().expect("remainder がない"),
                    rule["template"].as_str().expect("template がない"),
                )
            })
            .collect()
    });
    (1..=count)
        .map(|n| {
            let template = rules
                .iter()
                .find(|&&(every, remainder, _)| n % every == remainder)
                .map_or(template, |&(_, _, template)| template);
            template
                .replace("{n}", &n.to_string())
                .encode_utf16()
                .collect()
        })
        .collect()
}

fn fixture_input(fixture: &Value) -> (Vec<Vec<u16>>, Vec<Vec<u16>>) {
    let input = &fixture["input"];
    if let Some(generator) = input.get("generator") {
        return (
            generate_lines(&generator["original"]),
            generate_lines(&generator["modified"]),
        );
    }
    let lines = |side: &str| -> Vec<Vec<u16>> {
        input[side]
            .as_array()
            .expect("行の配列がない")
            .iter()
            .map(decode_line)
            .collect()
    };
    (lines("original"), lines("modified"))
}

fn fixture_options(options: &Value) -> DiffOptions {
    DiffOptions {
        ignore_trim_whitespace: options["ignoreTrimWhitespace"]
            .as_bool()
            .expect("ignoreTrimWhitespace がない"),
        max_computation_time_ms: 0,
        extend_to_subwords: options["extendToSubwords"].as_bool().unwrap_or(false),
    }
}

/// 結果を tools/diff-oracle と同じ JSON の形にする（違いを JSON のまま見比べられるように）。
fn to_oracle_json(diff: &LinesDiff) -> Value {
    let changes: Vec<Value> = diff
        .changes
        .iter()
        .map(|change| {
            let inner = change.inner_changes.as_ref().map_or(Value::Null, |inner| {
                inner
                    .iter()
                    .map(|m| {
                        serde_json::json!([
                            m.original.start.line,
                            m.original.start.column,
                            m.original.end.line,
                            m.original.end.column,
                            m.modified.start.line,
                            m.modified.start.column,
                            m.modified.end.line,
                            m.modified.end.column,
                        ])
                    })
                    .collect()
            });
            serde_json::json!({
                "original": [change.original.start, change.original.end_exclusive],
                "modified": [change.modified.start, change.modified.end_exclusive],
                "innerChanges": inner,
            })
        })
        .collect();
    serde_json::json!({ "hitTimeout": diff.hit_timeout, "changes": changes })
}

fn as_slices(lines: &[Vec<u16>]) -> Vec<&[u16]> {
    lines.iter().map(Vec::as_slice).collect()
}

fn diff_lines(original: &[Vec<u16>], modified: &[Vec<u16>], options: &DiffOptions) -> LinesDiff {
    compute_lines_diff(
        &as_slices(original),
        &as_slices(modified),
        options,
        &InfiniteTimeout,
    )
    .expect("取り消していないのに結果がない")
}

/// Monaco の出力と、行の範囲・文字の範囲・`hitTimeout` まで完全に一致すること。
#[test]
fn matches_monaco_fixtures() {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(fixtures_dir().join("lines"))
        .expect("tests/fixtures/diff/lines を読めない")
        .map(|entry| entry.expect("ディレクトリの項目を読めない").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    assert!(
        paths.len() >= 30,
        "フィクスチャが足りない（{} 件）",
        paths.len()
    );

    let mut checked = 0;
    let mut failures = Vec::new();
    for path in &paths {
        let fixture = read_json(path);
        let (original, modified) = fixture_input(&fixture);
        for result in fixture["results"].as_array().expect("results がない") {
            let options = fixture_options(&result["options"]);
            let actual = to_oracle_json(&diff_lines(&original, &modified, &options));
            let expected = serde_json::json!({ "hitTimeout": result["hitTimeout"], "changes": result["changes"] });
            if actual != expected {
                failures.push(format!(
                    "{} {}\n  期待: {}\n  実際: {}",
                    path.file_name().map_or_default(|n| n.to_string_lossy()),
                    result["options"],
                    abbreviate(&expected),
                    abbreviate(&actual),
                ));
            }
            checked += 1;
        }
    }
    assert!(
        failures.is_empty(),
        "{} / {checked} 件が Monaco と違う:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn abbreviate(value: &Value) -> String {
    let text = value.to_string();
    if text.len() <= 2000 {
        return text;
    }
    let cut = text.floor_char_boundary(2000);
    format!("{}…（{} バイト）", &text[..cut], text.len())
}

/// 試験用の数の列。アルゴリズムは要素の比較だけを使う。
pub(super) struct NumberSequence(Vec<u32>);

impl Sequence for NumberSequence {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn element(&self, offset: isize) -> Option<u32> {
        usize::try_from(offset)
            .ok()
            .and_then(|i| self.0.get(i).copied())
    }

    fn boundary_score(&self, _length: isize) -> i32 {
        0
    }

    fn is_strongly_equal(&self, offset1: isize, offset2: isize) -> bool {
        self.element(offset1) == self.element(offset2)
    }
}

/// tools/diff-oracle/oracle.mjs の `algorithmSequences` と同じ xorshift32 の列。
pub(super) fn algorithm_sequences(
    seed: u32,
    len1: usize,
    len2: usize,
    alphabet: u32,
) -> (NumberSequence, NumberSequence) {
    let mut state = seed;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state % alphabet
    };
    let seq1 = Vec::from_fn(len1, |_| next());
    let seq2 = Vec::from_fn(len2, |_| next());
    (NumberSequence(seq1), NumberSequence(seq2))
}

/// Myers と DP の生の出力が Monaco と一致すること（全体の出力では後段の結合で見えなくなる違いを見る）。
#[test]
fn algorithms_match_monaco() {
    let fixture = read_json(&fixtures_dir().join("algorithms.json"));
    let clock = SystemClock::new();
    for case in fixture["cases"].as_array().expect("cases がない") {
        let number = |key: &str| case[key].as_u64().unwrap_or_else(|| panic!("{key} がない"));
        let (seq1, seq2) = algorithm_sequences(
            u32::try_from(number("seed")).expect("seed が大きすぎる"),
            usize::try_from(number("len1")).expect("len1 が大きすぎる"),
            usize::try_from(number("len2")).expect("len2 が大きすぎる"),
            u32::try_from(number("alphabet")).expect("alphabet が大きすぎる"),
        );
        let deadline = Deadline::new(0, &InfiniteTimeout, &clock);
        let result = match case["algorithm"].as_str() {
            Some("myers") => myers::compute(&seq1, &seq2, &deadline),
            Some("dp") => dynamic_programming::compute(&seq1, &seq2, &deadline, |_, _| 1.0),
            other => panic!("知らないアルゴリズム: {other:?}"),
        };
        let actual: Vec<Value> = result
            .diffs
            .iter()
            .map(|d| {
                serde_json::json!([
                    d.seq1.start,
                    d.seq1.end_exclusive,
                    d.seq2.start,
                    d.seq2.end_exclusive
                ])
            })
            .collect();
        assert_eq!(
            Value::Array(actual),
            case["diffs"],
            "{} seed={}",
            case["algorithm"],
            case["seed"]
        );
        assert_eq!(
            Value::Bool(result.hit_timeout),
            case["hitTimeout"],
            "{} seed={}",
            case["algorithm"],
            case["seed"]
        );
    }
}

/// 呼ぶたびに `step` ずつ進む時計。時間切れを決定的に起こす。
struct SteppingClock {
    now: Cell<Duration>,
    step: Duration,
}

impl SteppingClock {
    const fn new(step: Duration) -> Self {
        Self {
            now: Cell::new(Duration::ZERO),
            step,
        }
    }
}

impl Clock for SteppingClock {
    fn now(&self) -> Duration {
        let now = self.now.get();
        self.now.set(now + self.step);
        now
    }
}

/// `is_valid` が `valid_calls` 回だけ `true` を返し、その後は `false` を返す取り消し。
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

fn utf16_lines(text: &str) -> Vec<Vec<u16>> {
    text.split('\n')
        .map(|line| line.encode_utf16().collect())
        .collect()
}

fn options(max_computation_time_ms: u64) -> DiffOptions {
    DiffOptions {
        ignore_trim_whitespace: false,
        max_computation_time_ms,
        extend_to_subwords: false,
    }
}

/// 時間の上限に当たると、Monaco と同じく全体を 1 つの変更にした粗い結果を `hit_timeout = true` で返す。
#[test]
fn time_limit_returns_coarse_result() {
    let original = utf16_lines("alpha\nbeta\ngamma\ndelta");
    let modified = utf16_lines("alpha\nBETA\ngamma\ndelta\nepsilon");
    // 時計を読むたびに 1 秒進むので、最初の確認で 1ms の上限を超える。
    let clock = SteppingClock::new(Duration::from_secs(1));
    let result = compute_lines_diff_with_clock(
        &as_slices(&original),
        &as_slices(&modified),
        &options(1),
        &InfiniteTimeout,
        &clock,
    )
    .expect("時間切れは取り消しではないので結果を返す");
    assert!(result.hit_timeout, "時間切れを返していない");
    assert_eq!(
        result.changes,
        vec![DetailedLineRangeMapping {
            original: LineRange::new(1, 5),
            modified: LineRange::new(1, 6),
            inner_changes: result.changes.first().and_then(|c| c.inner_changes.clone()),
        }],
        "全体を 1 つの変更にしていない"
    );
    let inner = result.changes[0]
        .inner_changes
        .as_deref()
        .unwrap_or_default();
    assert_eq!(inner.len(), 1, "文字の変更も 1 つにまとまる");
}

/// 上限が 0 なら、時計がどれだけ進んでも打ち切らない（Monaco の `InfiniteTimeout`）。
#[test]
fn zero_time_limit_never_times_out() {
    let original = utf16_lines("alpha\nbeta\ngamma");
    let modified = utf16_lines("alpha\nBETA\ngamma");
    let clock = SteppingClock::new(Duration::from_secs(3600));
    let result = compute_lines_diff_with_clock(
        &as_slices(&original),
        &as_slices(&modified),
        &options(0),
        &InfiniteTimeout,
        &clock,
    )
    .expect("取り消していないのに結果がない");
    assert!(!result.hit_timeout, "上限なしで時間切れになった");
    assert_eq!(
        result,
        diff_lines(&original, &modified, &options(0)),
        "時計で結果が変わった"
    );
}

/// 取り消されたら、途中の結果を返さずに `None` を返す（時間の上限より取り消しを優先する）。
#[test]
fn cancellation_returns_none() {
    let original = utf16_lines("alpha\nbeta\ngamma");
    let modified = utf16_lines("alpha\nBETA\ngamma");
    for valid_calls in 0..3 {
        let cancel = CancelAfter {
            remaining: Cell::new(valid_calls),
        };
        let result = compute_lines_diff(
            &as_slices(&original),
            &as_slices(&modified),
            &options(0),
            &cancel,
        );
        assert_eq!(
            result, None,
            "{valid_calls} 回目の確認で取り消したのに結果を返した"
        );
    }
    // 時間の上限と取り消しが同じ確認で起きたら、取り消しとして扱う（結果を捨てる）。
    let cancel = CancelAfter {
        remaining: Cell::new(0),
    };
    let clock = SteppingClock::new(Duration::from_secs(1));
    let result = compute_lines_diff_with_clock(
        &as_slices(&original),
        &as_slices(&modified),
        &options(1),
        &cancel,
        &clock,
    );
    assert_eq!(result, None, "時間切れと同時の取り消しで結果を返した");
    // 確認の回数より後で取り消しても、結果は変わらず返る。
    let cancel = CancelAfter {
        remaining: Cell::new(u32::MAX),
    };
    let result = compute_lines_diff(
        &as_slices(&original),
        &as_slices(&modified),
        &options(0),
        &cancel,
    );
    assert_eq!(
        result,
        Some(diff_lines(&original, &modified, &options(0))),
        "取り消していないのに結果が違う"
    );
}

/// 空の配列は空の行が 1 つの文書として扱う（Monaco の `[""]`）。
#[test]
fn empty_slice_is_one_empty_line() {
    let empty: Vec<Vec<u16>> = Vec::new();
    let one_empty_line = vec![Vec::new()];
    let text = utf16_lines("a\nb");
    for (original, modified) in [(&empty, &text), (&text, &empty), (&empty, &empty)] {
        let options = options(0);
        let with_empty = compute_lines_diff(
            &as_slices(original),
            &as_slices(modified),
            &options,
            &InfiniteTimeout,
        );
        let normalize = |lines: &Vec<Vec<u16>>| {
            if lines.is_empty() {
                one_empty_line.clone()
            } else {
                lines.clone()
            }
        };
        assert_eq!(
            with_empty,
            Some(diff_lines(
                &normalize(original),
                &normalize(modified),
                &options
            )),
            "空の配列と [\"\"] で結果が違う"
        );
    }
}

/// `SequenceDiff::invert` は差分の間の等しい部分を、先頭と末尾も含めて返す。
#[test]
fn invert_lists_equal_parts_between_diffs() {
    let diffs = [
        SequenceDiff::new(OffsetRange::new(1, 2), OffsetRange::new(1, 3)),
        SequenceDiff::new(OffsetRange::new(4, 4), OffsetRange::new(5, 6)),
    ];
    let inverted = SequenceDiff::invert(&diffs, 6);
    assert_eq!(
        inverted,
        vec![
            SequenceDiff::new(OffsetRange::new(0, 1), OffsetRange::new(0, 1)),
            SequenceDiff::new(OffsetRange::new(2, 4), OffsetRange::new(3, 5)),
            SequenceDiff::new(OffsetRange::new(4, 6), OffsetRange::new(6, 8)),
        ],
        "等しい部分の並びが違う"
    );
}
