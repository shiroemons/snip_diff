//! 不可視・紛らわしい文字の検出（`unicode::compute_highlights`）の時間を測る（設計書 8 章）。
//!
//! ```text
//! cargo run --release -p snipdiff-core --example unicode_bench [ファイル ...]
//! ```
//!
//! 入力:
//! - `ja20k`: 日本語の文（全角の記号・全角スペース・ゼロ幅スペース・キリル文字を含む）の 2 万行。ここで作る。
//! - 引数のファイル。省略時は scripts/bench/data の real20k.js（react-dom の 2 万行）・gaps-left.txt（日本語と
//!   韓国語の行を含む 2 万行）・long-cjk.js（1 行 1 万文字の日本語）。どれも scripts/bench/gen-data.sh が作る。
//!   ないファイルは飛ばす。改行は LF にそろえる。
//!
//! 測るもの: 既定の設定（不可視・紛らわしい文字）と nonBasicASCII で、文書の全体を 1 回調べる時間の p50 / p95。
//! 初回は表の準備（BMP のビットの表）を含むので、`first` に別に出す。

use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use snipdiff_core::session::UnicodeHighlight;
use snipdiff_core::text::{LineIndex, normalize_eol};
use snipdiff_core::unicode::{UnicodeHighlights, compute_highlights};

const LINES: usize = 20_000;
const RUNS: usize = 30;

const DEFAULT_OPTIONS: UnicodeHighlight = UnicodeHighlight {
    invisible_characters: true,
    ambiguous_characters: true,
    non_basic_ascii: false,
    include_comments: true,
    include_strings: true,
};

/// 強調の上限（1,000 件）に達すると探すのをやめるので、強調する行は 100 行に 1 行（1 行に 2 件、計 400 件）にする。
/// 全角の記号とゼロ幅スペースは、日本語の単語の中にあるので強調しない（単語の判定は走る）。全角スペースは単語の
/// 区切りなので、日本語の文中でも強調する（どれも Monaco と同じ）。
fn japanese_text() -> Vec<u16> {
    let plain = [
        "これは日本語の文です。全角の記号（！？：）を含みます。",
        "const message = \"こんにちは、世界\"; // 日本語のコメント",
        "数字は１２３、４５６。英字はＡＢＣ。",
    ];
    let highlighted =
        "キリル文字の \u{0430}pple と、全角スペース　とゼロ幅スペース\u{200B}の入った行。";
    let text: Vec<&str> = (0..LINES)
        .map(|n| {
            if n % 100 == 99 {
                highlighted
            } else {
                plain[n % plain.len()]
            }
        })
        .collect();
    text.join("\n").encode_utf16().collect()
}

fn read(path: &PathBuf) -> Option<Vec<u16>> {
    let source = fs::read_to_string(path).ok()?;
    let units: Vec<u16> = source.encode_utf16().collect();
    Some(normalize_eol(&units).into_owned())
}

fn percentile(sorted: &[Duration], p: usize) -> Duration {
    sorted[(sorted.len() - 1) * p / 100]
}

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn measure(name: &str, text: &[u16]) {
    let index = LineIndex::new(text);
    let non_basic_ascii = UnicodeHighlight {
        non_basic_ascii: true,
        ..DEFAULT_OPTIONS
    };
    for (label, options) in [
        ("default", DEFAULT_OPTIONS),
        ("nonBasicASCII", non_basic_ascii),
    ] {
        let run = || {
            let started = Instant::now();
            let result = compute_highlights(text, &index, options, |_, _| false);
            (started.elapsed(), result)
        };
        let (first, result) = run();
        let mut times: Vec<Duration> = (0..RUNS).map(|_| run().0).collect();
        times.sort_unstable();
        let UnicodeHighlights {
            ranges, has_more, ..
        } = result;
        println!(
            "{name}\t{label}\tlines={}\tunits={}\tranges={}\thas_more={has_more}\tfirst={first:?}\tp50={:?}\tp95={:?}",
            index.line_count(),
            text.len(),
            ranges.len(),
            percentile(&times, 50),
            percentile(&times, 95),
        );
    }
}

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn main() {
    measure("ja20k", &japanese_text());
    let args: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    let paths = if args.is_empty() {
        let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bench/data");
        ["real20k.js", "gaps-left.txt", "long-cjk.js"]
            .map(|name| data.join(name))
            .to_vec()
    } else {
        args
    };
    for path in paths {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        match read(&path) {
            Some(text) => measure(&name, &text),
            None => println!("{name}\t（読めないので飛ばす）"),
        }
    }
}
