//! 差分の計算の 3 段（`compute_diff`: 行の索引・差分・射影）の時間と、
//! ピークのメモリを測る。アプリのワーカーと同じ関数を呼ぶので、測る範囲はアプリの core の部分と同じ。
//!
//! ```text
//! cargo run --release -p snipdiff-core --example diff_bench
//! cargo run --release -p snipdiff-core --example diff_bench -- compact   # Compact の計測だけ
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
//!
//! Compact の文字範囲（`compute_compact_ranges`）は、差分を 1 回だけ計算した後で、Compact をオンにしたときの
//! 計算だけを測る（設計書 16 章の「全面置換の後に Compact をオン」と「Compact オン」の 2 行）。製品の上限での
//! 時間・粗く塗った文字の変更の数・保険の壁時計が効いた回数に加えて、全面置換では作業量の上限ごとの時間も出す
//! （`CompactLimits::DEFAULT` の `max_work` を決めた根拠）。ピークのメモリは差分だけの子プロセスと比べる。

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use snipdiff_core::compute::{DiffResult, StageTimings, ViewSpec, compute_diff};
use snipdiff_core::diff::{
    CompactLimits, CompactRanges, CompactText, DiffOptions, InfiniteTimeout, LinesDiff,
    SystemClock, Timeout, compute_compact_ranges_with, compute_lines_diff,
};
use snipdiff_core::engine::Cancelled;
use snipdiff_core::text::{LineIndex, normalize_eol};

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

/// 子プロセスで計算するもの。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// 入力を作るだけ。
    Input,
    /// 3 段（`compute_diff`）。
    SideBySide,
    /// 行の差分だけ（Compact と比べる基準）。
    LinesDiff,
    /// 行の差分の後に Compact の文字範囲。
    Compact,
}

impl Mode {
    const ALL: [Self; 4] = [
        Self::Input,
        Self::SideBySide,
        Self::LinesDiff,
        Self::Compact,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::SideBySide => "diff",
            Self::LinesDiff => "lines-diff",
            Self::Compact => "compact",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// 子プロセスとして 1 回だけ計算する（`/usr/bin/time` でピークのメモリを測るため）。
fn child(case: Case, mode: Mode, ignore_trim_whitespace: bool) {
    let (original, modified) = case
        .input()
        .expect("親プロセスはデータがあるときだけ起動する");
    match mode {
        Mode::Input => {}
        Mode::SideBySide => {
            let result = run(
                &original,
                &modified,
                &options(ignore_trim_whitespace),
                &InfiniteTimeout,
            );
            assert!(result.is_ok(), "取り消していないのに結果がない");
        }
        Mode::LinesDiff | Mode::Compact => {
            let input = CompactInput::new(
                Arc::clone(&original),
                Arc::clone(&modified),
                ignore_trim_whitespace,
            );
            if mode == Mode::Compact {
                let ranges = input.compact(&CompactLimits::DEFAULT);
                // 範囲も最後まで生かしておく（画面が持つのと同じ）。
                drop(ranges);
            }
            drop(input);
        }
    }
    // 入力を最後まで生かしておき、入力だけの子プロセスと条件をそろえる。
    drop((original, modified));
}

/// `/usr/bin/time` の出力から、最大常駐セットサイズと（macOS なら）peak memory footprint をバイトで読む。
fn measure_memory(
    case: Case,
    mode: Mode,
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
        .arg(mode.name())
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

/// `baseline` と `mode` の子プロセスのピークのメモリを比べて表示する。
#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn bench_memory(case: Case, baseline: Mode, mode: Mode, ignore_trim_whitespace: bool) {
    if case.input_or_skip().is_none() {
        return;
    }
    let measured = measure_memory(case, baseline, ignore_trim_whitespace)
        .and_then(|before| Ok((before, measure_memory(case, mode, ignore_trim_whitespace)?)));
    let (before, after) = match measured {
        Ok(measured) => measured,
        Err(error) => {
            println!("{:<12} メモリを測れなかった: {error}", case.name());
            return;
        }
    };
    let footprint = match (before.1, after.1) {
        (Some(before_footprint), Some(after_footprint)) => format!(
            "  peak memory footprint {:.1}MiB（{} {:.1}MiB、差 {:.1}MiB）",
            mib(after_footprint),
            baseline.name(),
            mib(before_footprint),
            mib(after_footprint.saturating_sub(before_footprint))
        ),
        _ => String::new(),
    };
    println!(
        "{:<12} {:<10} 空白を無視={:<5} 最大常駐 {:.1}MiB（{} {:.1}MiB、差 {:.1}MiB）{footprint}",
        case.name(),
        mode.name(),
        ignore_trim_whitespace,
        mib(after.0),
        baseline.name(),
        mib(before.0),
        mib(after.0.saturating_sub(before.0)),
    );
}

/// Compact を測る入力: 左右の索引と、差分（アプリが Compact をオンにする前に持っている結果）。
struct CompactInput {
    original: Text,
    modified: Text,
    original_index: LineIndex,
    modified_index: LineIndex,
    diff: LinesDiff,
}

impl CompactInput {
    fn new(original: Text, modified: Text, ignore_trim_whitespace: bool) -> Self {
        let original_index = LineIndex::new(&original);
        let modified_index = LineIndex::new(&modified);
        let original_lines: Vec<&[u16]> = original_index.lines(&original).collect();
        let modified_lines: Vec<&[u16]> = modified_index.lines(&modified).collect();
        let diff = compute_lines_diff(
            &original_lines,
            &modified_lines,
            &options(ignore_trim_whitespace),
            &InfiniteTimeout,
        )
        .expect("取り消していないのに結果がない");
        Self {
            original,
            modified,
            original_index,
            modified_index,
            diff,
        }
    }

    fn compact(&self, limits: &CompactLimits) -> CompactRanges {
        compute_compact_ranges_with(
            &self.diff,
            CompactText {
                text: &self.original,
                lines: &self.original_index,
            },
            CompactText {
                text: &self.modified,
                lines: &self.modified_index,
            },
            limits,
            &InfiniteTimeout,
            &SystemClock::new(),
        )
        .expect("取り消していないのに結果がない")
    }

    fn char_changes(&self) -> usize {
        self.diff
            .changes
            .iter()
            .map(|change| change.inner_changes.as_ref().map_or(0, Vec::len))
            .sum()
    }
}

struct CompactTimes {
    min: Duration,
    median: Duration,
    max: Duration,
    runs: usize,
    /// 保険の壁時計が効いた回数。
    deadline_hits: usize,
    /// 1 回目（捨てた回）の結果。
    ranges: CompactRanges,
}

/// Compact の計算の時間を `runs` 回測る。1 回目は捨てる（ページフォールトとキャッシュを温める）。
fn time_compact(input: &CompactInput, limits: &CompactLimits, runs: usize) -> CompactTimes {
    let warmup = input.compact(limits);
    let mut deadline_hits = 0;
    let mut times: Vec<Duration> = (0..runs)
        .map(|_| {
            let start = Instant::now();
            let ranges = input.compact(limits);
            let elapsed = start.elapsed();
            deadline_hits += usize::from(ranges.hit_deadline);
            // 壁時計が効いた回は、どこで止まったかで結果が変わる。
            if !ranges.hit_deadline && !warmup.hit_deadline {
                assert_eq!(ranges, warmup, "同じ入力で結果が変わった");
            }
            elapsed
        })
        .collect();
    times.sort();
    CompactTimes {
        min: times[0],
        median: times[times.len() / 2],
        max: times[times.len() - 1],
        runs,
        deadline_hits,
        ranges: warmup,
    }
}

/// 作業量の上限を変えたときの時間（全面置換の Compact は、ほぼ上限の分だけ探索して粗く塗る）。
/// 壁時計の保険は外し、作業量だけで止まる時間を見る。
const MAX_WORK_SWEEP: [u64; 8] = [
    500_000, 1_000_000, 2_000_000, 2_500_000, 3_000_000, 4_000_000, 8_000_000, 16_000_000,
];

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn bench_compact(case: Case, ignore_trim_whitespace: bool) {
    let Some((original, modified)) = case.input_or_skip() else {
        return;
    };
    let input = CompactInput::new(original, modified, ignore_trim_whitespace);
    let runs = match case {
        Case::ChangeOnePercent => 51,
        Case::ReplaceAll | Case::ReplaceAllJs => 21,
    };
    let times = time_compact(&input, &CompactLimits::DEFAULT, runs);
    println!(
        "{:<12} 空白を無視={:<5} 最小 {:>8.3}ms  中央値 {:>8.3}ms  最大 {:>8.3}ms（{} 回）  差分の時間切れ={}  変更 {} 個・文字の変更 {} 個  粗く塗った文字の変更 {} 個  作業量 {}  保険が効いた回数 {}/{}",
        case.name(),
        ignore_trim_whitespace,
        milliseconds(times.min),
        milliseconds(times.median),
        milliseconds(times.max),
        times.runs,
        input.diff.hit_timeout,
        input.diff.changes.len(),
        input.char_changes(),
        times.ranges.coarse_char_changes,
        times.ranges.work,
        times.deadline_hits,
        times.runs + 1,
    );
    if case == Case::ChangeOnePercent {
        return;
    }
    for max_work in MAX_WORK_SWEEP {
        let limits = CompactLimits {
            max_work,
            max_computation_time_ms: 0,
            ..CompactLimits::DEFAULT
        };
        let times = time_compact(&input, &limits, 11);
        println!(
            "{:<12} 空白を無視={:<5}   max_work {:>10}: 中央値 {:>8.3}ms（最小 {:.3}ms・最大 {:.3}ms）  粗く塗った文字の変更 {} 個  作業量 {}",
            case.name(),
            ignore_trim_whitespace,
            max_work,
            milliseconds(times.median),
            milliseconds(times.min),
            milliseconds(times.max),
            times.ranges.coarse_char_changes,
            times.ranges.work,
        );
    }
}

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn bench_all_compact() {
    println!(
        "Compact（差分は max_computation_time_ms = {MAX_COMPUTATION_TIME_MS} で 1 回だけ計算し、Compact の計算だけを測る。上限は CompactLimits::DEFAULT = {:?}）",
        CompactLimits::DEFAULT
    );
    for case in Case::ALL {
        for ignore_trim_whitespace in [false, true] {
            bench_compact(case, ignore_trim_whitespace);
        }
    }
    println!();
    println!(
        "Compact のピークのメモリ（子プロセスを /usr/bin/time で測る。行の差分だけの子プロセスと比べる）"
    );
    for case in Case::ALL {
        bench_memory(case, Mode::LinesDiff, Mode::Compact, false);
    }
}

#[expect(clippy::print_stdout, reason = "計測の結果を表示する道具")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, case, mode, ignore] = args.as_slice()
        && flag == "--child"
    {
        let case = Case::from_name(case).expect("知らないケース");
        let mode = Mode::from_name(mode).expect("知らない計算");
        child(case, mode, ignore == "true");
        return;
    }
    if let [only] = args.as_slice()
        && only == "compact"
    {
        bench_all_compact();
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
            bench_memory(case, Mode::Input, Mode::SideBySide, ignore_trim_whitespace);
        }
    }
    println!();
    bench_all_compact();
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
