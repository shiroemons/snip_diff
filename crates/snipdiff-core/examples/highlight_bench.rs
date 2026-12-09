//! ハイライト（`highlight::Session`）の時間を測る（設計書 16 章のハイライトの行）。
//!
//! ```text
//! scripts/bench/gen-data.sh
//! cargo run --release -p snipdiff-core --example highlight_bench [JS のファイル]
//! ```
//!
//! 入力は左右とも同じ JS（既定は scripts/bench/data/real20k.js、react-dom の先頭 2 万行）。測るもの:
//! - `visible-top` / `visible-end`: 言語を選んでから、表示範囲（先頭か末尾の 40 行）の結果が届くまで。
//! - `full`: 言語を選んでから、左右とも全行を先頭から解析し終えるまで。
//! - `edit-top`: 全行を解析した後、先頭近くの 1 行を書き換えてから、解析し終えるまで（収束の速さ）。
//!
//! 構文の読み込み（Session ごとに初回だけ）は `visible-*` と `full` に入る。読み込みの時間は `load` に別に出す。

use std::env;
use std::fs;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use snipdiff_core::diff::InfiniteTimeout;
use snipdiff_core::highlight::{HighlightRequest, HighlightResult, Language, Session};
use snipdiff_core::text::LineIndex;

const VISIBLE_LINES: u32 = 40;

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn main() {
    let path = env::args().nth(1).map_or_else(default_input, PathBuf::from);
    let source = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} を読めない: {error}", path.display()));
    let text: Arc<[u16]> = source.encode_utf16().collect();
    let index = LineIndex::new(&text);
    let lines = index.line_count();
    println!("input={} lines={lines}", path.display());

    // 構文の読み込みは Session ごとに 1 回。1 行だけの入力で、読み込みにかかる時間を見る。
    let tiny: Arc<[u16]> = "const a = 1;".encode_utf16().collect();
    let started = Instant::now();
    run(&mut Session::new(), &tiny, &tiny, 0..1);
    println!("load_ms={:.1}", ms(started.elapsed()));

    let top = 1..1 + VISIBLE_LINES;
    let end = lines - VISIBLE_LINES..lines + 1;
    for (name, visible) in [("visible-top", top.clone()), ("visible-end", end)] {
        let mut session = Session::new();
        let started = Instant::now();
        let mut first = None;
        let chars = chars_of(&index, &visible);
        let request = request(&text, &text, chars);
        let visible_slots = (visible.start - 1) as usize..(visible.end - 1).min(lines) as usize;
        let result = session.run(request, &InfiniteTimeout, &mut |result: HighlightResult| {
            let painted = result.lines[visible_slots.clone()]
                .iter()
                .any(|tokens| !tokens.is_empty());
            if first.is_none() && painted {
                first = Some(started.elapsed());
            }
        });
        result.expect("取り消さない");
        let full = started.elapsed();
        println!(
            "{name}_ms={:.1} full_ms={:.1}",
            first.map_or(f64::NAN, ms),
            ms(full)
        );
        if name == "visible-top" {
            let edited: Arc<[u16]> = source
                .replacen('\n', "\nconst edited = 1;\n", 1)
                .encode_utf16()
                .collect();
            let started = Instant::now();
            run(&mut session, &edited, &text, chars_of(&index, &top));
            println!("edit-top_ms={:.1}", ms(started.elapsed()));
        }
    }
}

/// 1 始まりの行の範囲（終わりを含まない）の UTF-16 の位置の範囲。
fn chars_of(index: &LineIndex, lines: &Range<u32>) -> Range<usize> {
    let last = lines
        .end
        .saturating_sub(1)
        .clamp(lines.start, index.line_count());
    index.line_start(lines.start)..index.line_end(last)
}

fn request(
    original: &Arc<[u16]>,
    modified: &Arc<[u16]>,
    visible: Range<usize>,
) -> HighlightRequest {
    HighlightRequest {
        language: Some(Language::JavaScript),
        original: Arc::clone(original),
        modified: Arc::clone(modified),
        visible: [vec![visible.clone()], vec![visible]],
    }
}

fn run(session: &mut Session, original: &Arc<[u16]>, modified: &Arc<[u16]>, visible: Range<usize>) {
    session
        .run(
            request(original, modified, visible),
            &InfiniteTimeout,
            &mut |_| {},
        )
        .expect("取り消さない");
}

fn default_input() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bench/data/real20k.js")
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
