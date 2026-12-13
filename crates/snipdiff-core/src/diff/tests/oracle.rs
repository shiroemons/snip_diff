//! 小さいランダムな入力で、Monaco（tools/diff-oracle）と結果を突き合わせる。差分の結果に加えて、Compact の
//! 文字範囲（Monaco の差分と jsdiff の `diffChars` から、現行と同じ手順で作る装飾）も突き合わせる。
//!
//! Node が要るので、通常の `cargo test` では動かさない（`#[ignore]`）。実行方法:
//!
//! ```text
//! (cd tools/diff-oracle && npm ci)
//! cargo test -p snipdiff-core --release --lib diff::tests::oracle -- --ignored --nocapture
//! ```
//!
//! 環境変数:
//! - `SNIPDIFF_NODE`: node のパス（既定は `node`）
//! - `SNIPDIFF_ORACLE_SEED`: 乱数の種（既定は 1）。失敗したときは種と入力を表示する
//! - `SNIPDIFF_ORACLE_CASES`: 入力の組の数（既定は 2000）
//!
//! 正解の `Math.log` は Node を動かす環境で最後のビットが違う（diff/fdlibm.rs）。移植は arm64 の Node に
//! 合わせてあるので、x86-64 の Node と比べると、DP の同点の判定でまれに違いが出うる。

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

use super::compact::{Document, UNLIMITED, decorations_json};
use super::{as_slices, decode_line, to_oracle_json};
use crate::diff::{
    DiffOptions, InfiniteTimeout, SystemClock, compute_compact_ranges, compute_compact_ranges_with,
    compute_lines_diff,
};

/// xorshift64*。外部の crate に頼らず、種から同じ入力を作り直せるようにする。
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// `0..n` の一様でない（剰余の偏りは試験には関係ない）乱数。
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).unwrap_or(1)).unwrap_or(0)
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// 行の部品。単語・空白・区切り・日本語・絵文字（上位サロゲートが同じもの）・結合文字・
/// JS と Rust で空白の扱いが違う文字・孤立したサロゲートを混ぜる。
const PIECES: &[&[u16]] = &[
    &[0x61],
    &[0x62],
    &[0x66, 0x6F, 0x6F],
    &[0x42, 0x61, 0x72],
    &[0x62, 0x61, 0x7A, 0x51, 0x75, 0x78],
    &[0x31, 0x32],
    &[0x20],
    &[0x20, 0x20],
    &[0x09],
    &[0x2C],
    &[0x3B],
    &[0x28, 0x29],
    &[0x7B],
    &[0x7D],
    &[0x3D],
    &[0x3042],
    &[0x6F22, 0x5B57],
    &[0xD83D, 0xDE00],
    &[0xD83D, 0xDE01],
    &[0x65, 0x0301],
    &[0x2028],
    &[0x0085],
    &[0xFEFF],
    &[0x3000],
    &[0x00A0],
    &[0xD800],
];

fn random_line(random: &mut Random, max_pieces: usize) -> Vec<u16> {
    let count = random.below(max_pieces + 1);
    let mut line = Vec::new();
    for _ in 0..count {
        line.extend_from_slice(random.pick(PIECES));
    }
    line
}

/// 行の一部を書き換える（挿入・削除・置換、前後の空白の変更）。
fn mutate_line(random: &mut Random, line: &[u16]) -> Vec<u16> {
    let mut line = line.to_vec();
    match random.below(5) {
        0 => {
            let at = random.below(line.len() + 1);
            let piece = random.pick(PIECES);
            line.splice(at..at, piece.iter().copied());
        }
        1 if !line.is_empty() => {
            let start = random.below(line.len());
            let end = (start + 1 + random.below(4)).min(line.len());
            line.drain(start..end);
        }
        2 => {
            line.insert(0, *random.pick(&[0x20, 0x09, 0x3000, 0xFEFF]));
        }
        3 => {
            line.push(*random.pick(&[0x20, 0x09, 0x2029]));
        }
        _ => {
            line = random_line(random, 8);
        }
    }
    line
}

/// 文書は 1 行以上にする。エディタは空の文書も `[""]` で渡し、`[]` は Monaco が想定しない入力のため
/// （`compute_lines_diff` は `[]` を `[""]` として扱う）。
fn random_document(random: &mut Random) -> Vec<Vec<u16>> {
    // 文字の精緻化が Myers になる長い行（500 文字以上）も、ときどき混ぜる。
    let max_pieces = if random.chance(5) { 200 } else { 8 };
    // まれに、左右の合計が行の DP と Myers の境目（1,700 行）をまたぐ大きさにする。
    let count = if random.chance(1) {
        845 + random.below(16)
    } else {
        random.below(12) + 1
    };
    // 同じ行が繰り返すと、対応づけの候補が増えて境界の判定を多く通る。
    let pool: Vec<Vec<u16>> = (0..4).map(|_| random_line(random, max_pieces)).collect();
    (0..count)
        .map(|_| {
            if random.chance(40) {
                random.pick(&pool).clone()
            } else {
                random_line(random, max_pieces)
            }
        })
        .collect()
}

fn derive_document(random: &mut Random, original: &[Vec<u16>]) -> Vec<Vec<u16>> {
    let mut lines = original.to_vec();
    let edits = random.below(4);
    for _ in 0..edits {
        match random.below(4) {
            0 => {
                let at = random.below(lines.len() + 1);
                lines.insert(at, random_line(random, 8));
            }
            1 if !lines.is_empty() => {
                let at = random.below(lines.len());
                lines.remove(at);
            }
            _ if !lines.is_empty() => {
                let at = random.below(lines.len());
                lines[at] = mutate_line(random, &lines[at]);
            }
            _ => lines.push(random_line(random, 8)),
        }
    }
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    lines
}

/// 行を oracle に渡す形にする（孤立したサロゲートを含む行は数の配列）。
fn encode_line(line: &[u16]) -> Value {
    String::from_utf16(line).map_or_else(
        |_| Value::Array(line.iter().map(|&unit| Value::from(unit)).collect()),
        Value::String,
    )
}

fn env_number(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// `node oracle.mjs <command>` に `input` を渡し、出力を返す。
fn run_oracle(command: &str, input: &Value) -> Value {
    let oracle_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/diff-oracle");
    let node = std::env::var("SNIPDIFF_NODE").unwrap_or_else(|_| "node".to_owned());
    let mut child = Command::new(node)
        .arg("oracle.mjs")
        .arg(command)
        .current_dir(&oracle_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("node を起動できない（SNIPDIFF_NODE で場所を指定できる）");
    child
        .stdin
        .take()
        .expect("標準入力がない")
        .write_all(input.to_string().as_bytes())
        .expect("oracle へ書けない");
    let output = child.wait_with_output().expect("oracle の終了を待てない");
    assert!(
        output.status.success(),
        "oracle が失敗した（tools/diff-oracle で npm ci したか）: {}",
        output.status
    );
    serde_json::from_slice(&output.stdout).expect("oracle の出力が JSON でない")
}

#[test]
#[ignore = "Node と tools/diff-oracle の npm ci が要る。実行方法はこのファイルの冒頭を見る"]
fn random_inputs_match_monaco() {
    let seed = env_number("SNIPDIFF_ORACLE_SEED", 1);
    let count = env_number("SNIPDIFF_ORACLE_CASES", 2000);
    // 種 0 は xorshift が 0 のまま進まないので避ける。
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);

    let mut cases = Vec::new();
    for _ in 0..count {
        let original = random_document(&mut random);
        let modified = derive_document(&mut random, &original);
        let options = serde_json::json!({
            "ignoreTrimWhitespace": random.chance(50),
            "extendToSubwords": random.chance(20),
        });
        cases.push(serde_json::json!({
            "original": original.iter().map(|l| encode_line(l)).collect::<Vec<_>>(),
            "modified": modified.iter().map(|l| encode_line(l)).collect::<Vec<_>>(),
            "options": options,
        }));
    }

    let expected = run_oracle("diff", &serde_json::json!({ "cases": cases }));
    let expected = expected["results"].as_array().expect("results がない");
    assert_eq!(expected.len(), cases.len(), "oracle の結果の数が違う");

    let mut failures = Vec::new();
    // Monaco の内部の検査（assertFn）が失敗した組。Monaco は結果をそのまま返すので、その結果と比べる。
    let mut monaco_assertion_failures = 0;
    for (case, expected) in cases.iter().zip(expected) {
        if expected.get("monacoAssertionFailed").is_some() {
            monaco_assertion_failures += 1;
        }
        let expected = expected.get("error").map_or_else(
            || serde_json::json!({ "hitTimeout": expected["hitTimeout"], "changes": expected["changes"] }),
            |error| serde_json::json!({ "error": error }),
        );
        let decode = |side: &str| -> Vec<Vec<u16>> {
            case[side]
                .as_array()
                .expect("行がない")
                .iter()
                .map(decode_line)
                .collect()
        };
        let (original, modified) = (decode("original"), decode("modified"));
        let options = DiffOptions {
            ignore_trim_whitespace: case["options"]["ignoreTrimWhitespace"]
                .as_bool()
                .unwrap_or(false),
            max_computation_time_ms: 0,
            extend_to_subwords: case["options"]["extendToSubwords"]
                .as_bool()
                .unwrap_or(false),
        };
        let actual = compute_lines_diff(
            &as_slices(&original),
            &as_slices(&modified),
            &options,
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない");
        let actual = to_oracle_json(&actual);
        if actual != expected {
            failures.push(format!(
                "入力: {case}\n  期待: {expected}\n  実際: {actual}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "種 {seed} の {} / {count} 件が Monaco と違う（最初の 5 件）:\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
    );
    println!(
        "種 {seed} の {count} 件が Monaco と一致した（うち Monaco の内部の検査が失敗した組: {monaco_assertion_failures} 件）"
    );
}

/// Monaco のモデル（`PieceTreeTextBufferBuilder`）に入れると行が変わる文書を、変わらない文書に直す。行が入力と
/// 変わると、oracle が装飾を作れない（tools/diff-oracle/oracle.mjs の `createModel`）。
/// - 1 行目の先頭の U+FEFF は、先頭の 1 つを BOM として外して持つ。
/// - 全文が上位サロゲート 1 つだけの文書は、2 つに増える（`acceptChunk` が末尾の上位サロゲートを持ち越し、
///   `_finish` が空の塊を作るときと、最後の塊に足すときの 2 回足す）。Monaco の不具合で、移植の対象外。
fn fit_monaco_model(document: &mut [Vec<u16>]) {
    if let Some(first) = document.first_mut() {
        let bom = first.iter().take_while(|&&unit| unit == 0xFEFF).count();
        first.drain(..bom);
    }
    if let [line] = document
        && let [unit] = line.as_slice()
        && (0xD800..=0xDBFF).contains(unit)
    {
        line.push(0x61);
    }
}

#[test]
#[ignore = "Node と tools/diff-oracle の npm ci が要る。実行方法はこのファイルの冒頭を見る"]
fn random_inputs_match_compact() {
    let seed = env_number("SNIPDIFF_ORACLE_SEED", 1);
    let count = env_number("SNIPDIFF_ORACLE_CASES", 2000);
    // 種 0 は xorshift が 0 のまま進まないので避ける。
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);

    let mut cases = Vec::new();
    for _ in 0..count {
        let mut original = random_document(&mut random);
        let mut modified = derive_document(&mut random, &original);
        fit_monaco_model(&mut original);
        fit_monaco_model(&mut modified);
        cases.push(serde_json::json!({
            "original": original.iter().map(|l| encode_line(l)).collect::<Vec<_>>(),
            "modified": modified.iter().map(|l| encode_line(l)).collect::<Vec<_>>(),
            "options": { "ignoreTrimWhitespace": random.chance(50) },
        }));
    }

    let expected = run_oracle("compact", &serde_json::json!({ "cases": cases }));
    let expected = expected["results"].as_array().expect("results がない");
    assert_eq!(expected.len(), cases.len(), "oracle の結果の数が違う");

    let mut failures = Vec::new();
    // 製品の上限で粗く塗る文字の変更がある組。jsdiff との一致は上限なしで確かめ、こちらは数だけ出す。
    let mut coarse_cases = 0;
    for (case, expected) in cases.iter().zip(expected) {
        let expected = expected.get("error").map_or_else(
            || {
                serde_json::json!({
                    "hitTimeout": expected["hitTimeout"],
                    "changes": expected["changes"],
                    "decorations": expected["decorations"],
                })
            },
            |error| serde_json::json!({ "error": error }),
        );
        let decode = |side: &str| -> Vec<Vec<u16>> {
            case[side]
                .as_array()
                .expect("行がない")
                .iter()
                .map(decode_line)
                .collect()
        };
        let (original, modified) = (decode("original"), decode("modified"));
        let options = DiffOptions {
            ignore_trim_whitespace: case["options"]["ignoreTrimWhitespace"]
                .as_bool()
                .unwrap_or(false),
            max_computation_time_ms: 0,
            extend_to_subwords: false,
        };
        let diff = compute_lines_diff(
            &as_slices(&original),
            &as_slices(&modified),
            &options,
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない");
        let (original, modified) = (
            Document::from_lines(&original),
            Document::from_lines(&modified),
        );
        let ranges = compute_compact_ranges_with(
            &diff,
            original.side(),
            modified.side(),
            &UNLIMITED,
            &InfiniteTimeout,
            &SystemClock::new(),
        )
        .expect("取り消していないのに結果がない");
        let mut actual = to_oracle_json(&diff);
        actual["decorations"] = decorations_json(&ranges);
        if actual != expected {
            failures.push(format!(
                "入力: {case}\n  期待: {expected}\n  実際: {actual}"
            ));
        }
        let production =
            compute_compact_ranges(&diff, original.side(), modified.side(), &InfiniteTimeout)
                .expect("取り消していないのに結果がない");
        if production.coarse_char_changes > 0 {
            coarse_cases += 1;
        }
    }
    assert!(
        failures.is_empty(),
        "種 {seed} の {} / {count} 件が現行の Compact と違う（最初の 5 件）:\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
    );
    println!(
        "種 {seed} の {count} 件が現行の Compact と一致した（製品の上限で粗く塗る文字の変更がある組: {coarse_cases} 件）"
    );
}
