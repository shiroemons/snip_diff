//! ハイライト（`highlight::Session`）の時間を測る（設計書 16 章のハイライトの行）。
//!
//! ```text
//! scripts/bench/gen-data.sh
//! cargo run --release -p snipdiff-core --example highlight_bench [左のファイル] [右のファイル]
//! LANGUAGE=typescript cargo run --release -p snipdiff-core --example highlight_bench 左.ts 右.ts
//! ```
//!
//! 左の既定は scripts/bench/data/real20k.js（react-dom の先頭 2 万行）、右の既定は左と同じ。
//! 1% の行を変えた右は real20k-edited.js、全面置換は other20k.js を右に渡す。言語は環境変数 `LANGUAGE` に
//! 設定ファイルと同じ ID（`typescript` など）で渡す。既定は `javascript`。測るもの:
//! - `visible-top` / `visible-end`: 言語を選んでから、表示範囲（先頭か末尾の 40 行）の結果が届くまで。
//! - `full`: 言語を選んでから、左右とも全行を先頭から解析し終えるまで。
//! - `edit-top`: 全行を解析した後、左の先頭近くに 1 行足してから、解析し終えるまで（収束の速さ）。
//!
//! 構文の読み込み（Session ごとに初回だけ）は `visible-*` と `full` に入る。読み込みの時間は `load` に別に出す。
//! 左右を並行して解析するとき（全面置換）は、アプリの GCD の代わりに `std::thread` で動かす。

use std::env;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use snipdiff_core::diff::InfiniteTimeout;
use snipdiff_core::highlight::{
    HighlightRequest, HighlightResult, Language, ScopedThreads, Session,
};
use snipdiff_core::text::LineIndex;
use snipdiff_core::view::Side;

const VISIBLE_LINES: u32 = 40;

struct Input {
    source: String,
    text: Arc<[u16]>,
    index: LineIndex,
}

impl Input {
    fn read(path: &Path) -> Self {
        let source = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("{} を読めない: {error}", path.display()));
        let text: Arc<[u16]> = source.encode_utf16().collect();
        let index = LineIndex::new(&text);
        Self {
            source,
            text,
            index,
        }
    }

    /// 先頭か末尾の `VISIBLE_LINES` 行の、0 始まりの行の範囲と UTF-16 の位置の範囲。
    fn visible(&self, at_end: bool) -> (Range<usize>, Range<usize>) {
        let count = self.index.line_count();
        let first = if at_end {
            count.saturating_sub(VISIBLE_LINES).max(1)
        } else {
            1
        };
        let last = (first + VISIBLE_LINES - 1).min(count);
        (
            (first - 1) as usize..last as usize,
            self.index.line_start(first)..self.index.line_end(last),
        )
    }
}

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn main() {
    let mut args = env::args().skip(1).map(PathBuf::from);
    let left_path = args.next().unwrap_or_else(default_input);
    let right_path = args.next().unwrap_or_else(|| left_path.clone());
    let id = env::var("LANGUAGE").unwrap_or_else(|_| Language::JavaScript.id().to_owned());
    let language =
        Language::from_id(&id).unwrap_or_else(|| panic!("LANGUAGE={id} は言語の ID ではない"));
    let inputs = [Input::read(&left_path), Input::read(&right_path)];
    println!(
        "language={id} left={} right={} lines={}/{}",
        left_path.display(),
        right_path.display(),
        inputs[0].index.line_count(),
        inputs[1].index.line_count()
    );

    // 構文の読み込みは Session ごとに 1 回。1 行だけの入力で、読み込みにかかる時間を見る。
    let tiny: Arc<[u16]> = "const a = 1;".encode_utf16().collect();
    let started = Instant::now();
    run(
        &mut Session::new(ScopedThreads),
        language,
        [&tiny, &tiny],
        [0..1, 0..1],
    );
    println!("load_ms={:.1}", ms(started.elapsed()));

    for (name, at_end) in [("visible-top", false), ("visible-end", true)] {
        let mut session = Session::new(ScopedThreads);
        let [(left_lines, left_chars), (right_lines, right_chars)] =
            inputs.each_ref().map(|input| input.visible(at_end));
        let started = Instant::now();
        let mut first = None;
        let request = HighlightRequest {
            language: Some(language),
            original: Arc::clone(&inputs[0].text),
            modified: Arc::clone(&inputs[1].text),
            visible: [vec![left_chars.clone()], vec![right_chars.clone()]],
        };
        let result = session.run(request, &InfiniteTimeout, &mut |result: HighlightResult| {
            let lines = match result.side {
                Side::Original => &left_lines,
                Side::Modified => &right_lines,
            };
            let painted = result
                .lines
                .get(lines.clone())
                .is_some_and(|lines| lines.iter().any(|tokens| !tokens.is_empty()));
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
        if !at_end {
            let edited: Arc<[u16]> = inputs[0]
                .source
                .replacen('\n', "\nconst edited = 1;\n", 1)
                .encode_utf16()
                .collect();
            let started = Instant::now();
            run(
                &mut session,
                language,
                [&edited, &inputs[1].text],
                [left_chars, right_chars],
            );
            println!("edit-top_ms={:.1}", ms(started.elapsed()));
        }
    }
}

fn run(
    session: &mut Session,
    language: Language,
    texts: [&Arc<[u16]>; 2],
    visible: [Range<usize>; 2],
) {
    let [original, modified] = texts.map(Arc::clone);
    let request = HighlightRequest {
        language: Some(language),
        original,
        modified,
        visible: visible.map(|chars| vec![chars]),
    };
    session
        .run(request, &InfiniteTimeout, &mut |_| {})
        .expect("取り消さない");
}

fn default_input() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bench/data/real20k.js")
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
