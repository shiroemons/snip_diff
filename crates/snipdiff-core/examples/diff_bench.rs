//! 差分の計算の 3 段（`compute_diff`: 行の索引・差分・射影）の時間と、
//! ピークのメモリを測る。アプリのワーカーと同じ関数を呼ぶので、測る範囲はアプリの core の部分と同じ。
//!
//! ```text
//! cargo run --release -p snipdiff-core --example diff_bench
//! ```
//!
//! 入力（左右とも 2 万行。アプリのワーカーと同じく、改行を含む 1 本の UTF-16 を渡す）:
//! - `change-1pct`: scripts/bench/gen-data.sh の left20k.txt と right20k.txt と同じ（末尾に改行なし）。
//!   "Line N: Original content for testing large file handling"（N = 1〜20000）の、N % 100 == 1 の行だけ
//!   "Original" を "Modified" にする。
//! - `replace-all`: 左は同じで、右はすべての行が違う文（"Row N: Replaced text for the full replacement benchmark case"）。
//! - `replace-js`: 実際の JS どうしの全面置換。scripts/bench/data の real20k.js（react-dom）と other20k.js
//!   （typescript.js）で、どちらも scripts/bench/gen-data.sh が作る。合成の行と違い、行の長さも中身もばらつく。
//!   アプリの入力と同じく、改行は LF にそろえる。データがなければ、このケースは飛ばす。
//!
//! 全面置換は時間の上限に当たって粗い結果になる（Monaco も同じ）ので、時間はほぼ上限の 5 秒になる。
//! 見るのは、上限で止まること、その間のピークのメモリ、取り消してから戻るまでの遅れ（設計書 6 章の 2）。
//!
//! 設定は現行の差分エディタと同じ（時間の上限 5,000ms、移動の検出なし、部分語への拡張なし）。
//! 空白の無視は、現行の既定（無視しない）と無視するの両方を測る。
//!
//! ピークのメモリは、ケースごとに自分を子プロセスとして `/usr/bin/time` の下で起動して、最大常駐セットサイズ
//! （macOS では peak memory footprint も）を読む。入力を作るだけの子プロセスとの差を、3 段の計算が使った分の
//! 見込みとする（アロケーターを数えるには unsafe が要り、core では使わないため）。

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use snipdiff_core::compute::{DiffResult, StageTimings, ViewSpec, compute_diff};
use snipdiff_core::diff::{DiffOptions, InfiniteTimeout, Timeout};
use snipdiff_core::engine::Cancelled;
use snipdiff_core::text::normalize_eol;

const LINES: usize = 20_000;
/// 現行の差分エディタの `maxComputationTime`。
const MAX_COMPUTATION_TIME_MS: u64 = 5000;

/// 改行を含む 1 本の UTF-16（アプリのワーカーに渡す形）。
type Text = Arc<[u16]>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    ChangeOnePercent,
    ReplaceAll,
    ReplaceAllJs,
}

impl Case {
    const ALL: [Self; 3] = [Self::ChangeOnePercent, Self::ReplaceAll, Self::ReplaceAllJs];

    const fn name(self) -> &'static str {
        match self {
            Self::ChangeOnePercent => "change-1pct",
            Self::ReplaceAll => "replace-all",
            Self::ReplaceAllJs => "replace-js",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|case| case.name() == name)
    }

    /// 時間を測る回数。全面置換は 1 回が長いので少なくする。
    const fn runs(self) -> usize {
        match self {
            Self::ChangeOnePercent => 50,
            Self::ReplaceAll | Self::ReplaceAllJs => 3,
        }
    }

    /// 左右の入力。`replace-js` のデータがなければ `None`。
    fn input(self) -> Option<(Text, Text)> {
        let modified_line: fn(usize) -> String = match self {
            Self::ChangeOnePercent => |n| {
                if n % 100 == 1 {
                    format!("Line {n}: Modified content for testing large file handling")
                } else {
                    original_line(n)
                }
            },
            Self::ReplaceAll => {
                |n| format!("Row {n}: Replaced text for the full replacement benchmark case")
            }
            Self::ReplaceAllJs => {
                return Some((read_text("real20k.js")?, read_text("other20k.js")?));
            }
        };
        let text = |line: fn(usize) -> String| {
            let lines: Vec<String> = (1..=LINES).map(line).collect();
            lines.join("\n").encode_utf16().collect()
        };
        Some((text(original_line), text(modified_line)))
    }

    /// 入力を作る。データがなければ飛ばすことを表示して `None` を返す。
    #[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
    fn input_or_skip(self) -> Option<(Text, Text)> {
        let input = self.input();
        if input.is_none() {
            println!(
                "{:<12} データがないので飛ばす（scripts/bench/gen-data.sh で作る）",
                self.name()
            );
        }
        input
    }
}

fn original_line(n: usize) -> String {
    format!("Line {n}: Original content for testing large file handling")
}

/// scripts/bench/data のファイルを読み、アプリの入力と同じく改行を LF にそろえた UTF-16 にする。
fn read_text(name: &str) -> Option<Text> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/bench/data")
        .join(name);
    let text: Vec<u16> = std::fs::read_to_string(path).ok()?.encode_utf16().collect();
    Some(normalize_eol(&text).into())
}

const fn options(ignore_trim_whitespace: bool) -> DiffOptions {
    DiffOptions {
        ignore_trim_whitespace,
        max_computation_time_ms: MAX_COMPUTATION_TIME_MS,
        extend_to_subwords: false,
    }
}

fn run(
    original: &Text,
    modified: &Text,
    options: &DiffOptions,
    cancel: &dyn Timeout,
) -> Result<DiffResult, Cancelled> {
    // 段階 1 の計測と同じく、折りたたまない Side by Side で射影する。
    compute_diff(
        Arc::clone(original),
        Arc::clone(modified),
        options,
        &ViewSpec::default(),
        cancel,
    )
}

/// 別のスレッドが立てた印で取り消す（engine が新しい世代で古い計算を止めるのと同じ形）。
struct CancelFlag(Arc<AtomicBool>);

impl Timeout for CancelFlag {
    fn is_valid(&self) -> bool {
        !self.0.load(Ordering::Relaxed)
    }
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn bench_time(case: Case, ignore_trim_whitespace: bool) {
    let Some((original, modified)) = case.input_or_skip() else {
        return;
    };
    let options = options(ignore_trim_whitespace);
    // 1 回目は捨てる（ページフォールトとキャッシュを温める）。
    let warmup = run(&original, &modified, &options, &InfiniteTimeout)
        .expect("取り消していないのに結果がない");
    let timings: Vec<StageTimings> = (0..case.runs())
        .map(|_| {
            let result = run(&original, &modified, &options, &InfiniteTimeout)
                .expect("取り消していないのに結果がない");
            assert_eq!(
                (&result.projection.modified.model, result.hit_timeout),
                (&warmup.projection.modified.model, warmup.hit_timeout),
                "同じ入力で結果が変わった"
            );
            result.timings
        })
        .collect();
    let median = |stage: fn(&StageTimings) -> Duration| {
        let mut times: Vec<Duration> = timings.iter().map(stage).collect();
        times.sort();
        times[times.len() / 2]
    };
    let mut totals: Vec<Duration> = timings.iter().map(StageTimings::total).collect();
    totals.sort();
    println!(
        "{:<12} 空白を無視={:<5} 最小 {:>9.3}ms  中央値 {:>9.3}ms  最大 {:>9.3}ms（{} 回）  中央値の内訳: 索引 {:.3}ms・差分 {:.3}ms・射影 {:.3}ms  段数 {}  時間切れ={}",
        case.name(),
        ignore_trim_whitespace,
        milliseconds(totals[0]),
        milliseconds(totals[totals.len() / 2]),
        milliseconds(totals[totals.len() - 1]),
        totals.len(),
        milliseconds(median(|t| t.index)),
        milliseconds(median(|t| t.diff)),
        milliseconds(median(|t| t.project)),
        warmup.projection.modified.model.total_rows(),
        warmup.hit_timeout,
    );
}

/// 計算の途中で取り消してから戻るまでの遅れ（engine の世代の取り消しの効き目）。
#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn bench_cancel(case: Case, after: Duration) {
    let Some((original, modified)) = case.input_or_skip() else {
        return;
    };
    let options = options(false);
    let flag = Arc::new(AtomicBool::new(false));
    let setter = {
        let flag = Arc::clone(&flag);
        // 待って印を立てるだけなので、小さいスタックで足りる。
        std::thread::Builder::new()
            .name("cancel".to_owned())
            .stack_size(64 * 1024)
            .spawn(move || {
                std::thread::sleep(after);
                flag.store(true, Ordering::Relaxed);
                Instant::now()
            })
            .expect("取り消しのスレッドを作れない")
    };
    let result = run(
        &original,
        &modified,
        &options,
        &CancelFlag(Arc::clone(&flag)),
    );
    let returned = Instant::now();
    let cancelled_at = setter.join().expect("取り消しのスレッドが異常終了した");
    let latency = returned.saturating_duration_since(cancelled_at);
    println!(
        "{:<12} {}ms 後に取り消し: 結果={}  取り消してから戻るまで {:.3}ms",
        case.name(),
        after.as_millis(),
        if result.is_err() {
            "Cancelled（捨てた）"
        } else {
            "あり（取り消す前に終わった）"
        },
        milliseconds(latency),
    );
}

/// 子プロセスとして 1 回だけ計算する（`/usr/bin/time` でピークのメモリを測るため）。
fn child(case: Case, compute: bool, ignore_trim_whitespace: bool) {
    let (original, modified) = case
        .input()
        .expect("親プロセスはデータがあるときだけ起動する");
    if compute {
        let result = run(
            &original,
            &modified,
            &options(ignore_trim_whitespace),
            &InfiniteTimeout,
        );
        assert!(result.is_ok(), "取り消していないのに結果がない");
    }
    // 入力を最後まで生かしておき、入力だけの子プロセスと条件をそろえる。
    drop((original, modified));
}

/// `/usr/bin/time` の出力から、最大常駐セットサイズと（macOS なら）peak memory footprint をバイトで読む。
fn measure_memory(
    case: Case,
    compute: bool,
    ignore_trim_whitespace: bool,
) -> Result<(u64, Option<u64>), String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("自分の実行ファイルが分からない: {error}"))?;
    let flag = if cfg!(target_os = "macos") {
        "-l"
    } else {
        "-v"
    };
    let output = Command::new("/usr/bin/time")
        .arg(flag)
        .arg(exe)
        .arg("--child")
        .arg(case.name())
        .arg(if compute { "diff" } else { "input" })
        .arg(ignore_trim_whitespace.to_string())
        .output()
        .map_err(|error| format!("/usr/bin/time を起動できない: {error}"))?;
    let report = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "子プロセスが失敗した（{}）: {report}",
            output.status
        ));
    }
    let not_found = |label: &str| format!("/usr/bin/time の出力に {label} がない");
    // 行の中の最初の数（macOS の time -l は「数 ラベル」の並び）。
    let number_before = |label: &str| {
        report
            .lines()
            .find(|line| line.contains(label))
            .and_then(|line| {
                line.split(' ')
                    .find(|word| !word.is_empty())?
                    .parse::<u64>()
                    .ok()
            })
    };
    if cfg!(target_os = "macos") {
        let rss = number_before("maximum resident set size")
            .ok_or_else(|| not_found("maximum resident set size"))?;
        Ok((rss, number_before("peak memory footprint")))
    } else {
        // GNU time は "Maximum resident set size (kbytes): N"。
        let label = "Maximum resident set size";
        let kib = report
            .lines()
            .find(|line| line.contains(label))
            .and_then(|line| {
                line.rsplit(':')
                    .next()?
                    .trim_matches(' ')
                    .parse::<u64>()
                    .ok()
            })
            .ok_or_else(|| not_found(label))?;
        Ok((kib * 1024, None))
    }
}

/// バイトを MiB の概数にする（表示用）。KiB にしてから倍精度にするので、4 TiB までは値が欠けない。
fn mib(bytes: u64) -> f64 {
    f64::from(u32::try_from(bytes / 1024).unwrap_or(u32::MAX)) / 1024.0
}

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn bench_memory(case: Case, ignore_trim_whitespace: bool) {
    if case.input_or_skip().is_none() {
        return;
    }
    let measured = measure_memory(case, false, ignore_trim_whitespace)
        .and_then(|input| Ok((input, measure_memory(case, true, ignore_trim_whitespace)?)));
    let (input, diff) = match measured {
        Ok(measured) => measured,
        Err(error) => {
            println!("{:<12} メモリを測れなかった: {error}", case.name());
            return;
        }
    };
    let footprint = match (input.1, diff.1) {
        (Some(before), Some(after)) => format!(
            "  peak memory footprint {:.1}MiB（入力だけ {:.1}MiB、差 {:.1}MiB）",
            mib(after),
            mib(before),
            mib(after.saturating_sub(before))
        ),
        _ => String::new(),
    };
    println!(
        "{:<12} 空白を無視={:<5} 最大常駐 {:.1}MiB（入力だけ {:.1}MiB、差 {:.1}MiB）{footprint}",
        case.name(),
        ignore_trim_whitespace,
        mib(diff.0),
        mib(input.0),
        mib(diff.0.saturating_sub(input.0)),
    );
}

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, case, mode, ignore] = args.as_slice()
        && flag == "--child"
    {
        let case = Case::from_name(case).expect("知らないケース");
        child(case, mode == "diff", ignore == "true");
        return;
    }

    println!("時間（max_computation_time_ms = {MAX_COMPUTATION_TIME_MS}）");
    for case in Case::ALL {
        for ignore_trim_whitespace in [false, true] {
            bench_time(case, ignore_trim_whitespace);
        }
    }
    println!();
    println!("ピークのメモリ（子プロセスを /usr/bin/time で測る）");
    for case in Case::ALL {
        for ignore_trim_whitespace in [false, true] {
            bench_memory(case, ignore_trim_whitespace);
        }
    }
    println!();
    println!("取り消し");
    // 全面置換の計算は、時間とともに行の差分から文字の差分へ段階が変わり、止めた時点で生きている経路の
    // 量も増えていく。どの時点でも取り消しが効くかを見るため、5 秒の上限の中で時刻を散らして取り消す。
    for case in [Case::ReplaceAll, Case::ReplaceAllJs] {
        for after in [50, 200, 1_000, 2_500, 3_500, 4_500, 4_900] {
            bench_cancel(case, Duration::from_millis(after));
        }
    }
}
