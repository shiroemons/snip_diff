//! ワーカーの取り決め: 最新の入力だけを持つ枠、世代番号、取り消し、panic の捕捉（設計書 6 章の 2・3）。
//!
//! - 入力は「最新だけを持つ枠」に入れる。ワーカーが前の計算をしている間に届いた入力は、新しいものだけが残る。
//! - 入力ごとに世代番号（1 から 1 ずつ増える）を振る。計算中に新しい世代が来たら、ジョブに渡した
//!   `CancelToken`（`diff::Timeout` を実装）が無効になり、ジョブは途中で止めて `Cancelled` を返す。
//!   取り消した結果は捨て、届けない。
//! - 計算が終わった結果は、最新の世代でなくても届ける（打ち続けている間も表示が進むように）。
//!   受け取る側は「表示中より新しい世代」なら差し替える。
//! - ジョブの panic は `catch_unwind` で捕まえてエラーとして届け、ワーカーは次の入力を待ち続ける。
//! - 結果を届ける口は外から注入する（mac は dispatch のメインキューに回し、テストはチャンネルで受ける）。
//!   ワーカーは Objective-C のオブジェクトに一切触らない。

use std::any::Any;
use std::fmt;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use crate::diff::Timeout;

/// ワーカーのスレッドのスタックの大きさ（8 MiB）。
///
/// - Rust が作るスレッドの既定は 2 MiB、GCD のキューのスレッドは 512 KiB で、どちらも macOS の
///   メインスレッド（8 MiB）より小さい。差分の移植は再帰しない作りにするが（Myers の経路の `Drop` も
///   再帰させない。設計書 3 章）、2 万行の全面置換のような大きな入力でも、メインスレッドと同じ余裕を持たせる。
/// - スタックはプロセスが触ったページだけが実メモリ（footprint）に数えられるので、大きく取っても
///   増えるのは予約する仮想アドレスだけ。
/// - スタックあふれは panic ではないので `catch_unwind` で止まらず、アプリごと落ちる。「製品と同じ
///   スタックの大きさのワーカー」で走らせるテスト（設計書 3 章）は、この定数を使う。
pub const WORKER_STACK_SIZE: usize = 8 * 1024 * 1024;

/// 入力の世代番号。最初の入力が 1 で、`Engine::submit` のたびに 1 ずつ増える。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(pub u64);

/// 計算中のジョブに渡す取り消しの判定。新しい世代が `submit` されたら無効になる。
///
/// 判定は原子変数を 1 つ読むだけなので、差分の内側のループから頻繁に呼んでよい。
#[derive(Debug)]
pub struct CancelToken<'a> {
    latest: &'a AtomicU64,
    generation: u64,
}

impl<'a> CancelToken<'a> {
    /// `latest`（最新の世代の番号）が `generation` から変わったら無効になる判定。
    ///
    /// `Engine` を使わずに最新だけを処理するワーカー（mac のハイライトは dispatch のキューで動かす。
    /// 設計書 7 章）も、同じ判定を使えるように公開する。
    #[must_use]
    pub const fn new(latest: &'a AtomicU64, generation: Generation) -> Self {
        Self {
            latest,
            generation: generation.0,
        }
    }
}

impl CancelToken<'_> {
    /// このジョブの入力の世代。
    #[must_use]
    pub const fn generation(&self) -> Generation {
        Generation(self.generation)
    }

    /// 新しい世代が来て、このジョブの結果が要らなくなったか。
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        // 枠の入れ替えは Mutex で守っており、この変数で受け渡すデータはないので、Relaxed で足りる
        // （新しい世代がいずれ見えればよい）。
        self.latest.load(Ordering::Relaxed) != self.generation
    }
}

impl Timeout for CancelToken<'_> {
    fn is_valid(&self) -> bool {
        !self.is_cancelled()
    }
}

/// ジョブが取り消しに応じて、結果を出さずに止まったことを表す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cancelled;

/// ジョブが panic したことを表す。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct JobPanic {
    /// panic の内容（文字列で投げられたものだけ。ほかは定型文）。
    pub message: String,
}

impl JobPanic {
    /// `catch_unwind` で受け取った panic の値から作る。`Engine` を使わないワーカーも使う。
    #[must_use]
    pub fn from_payload(payload: &(dyn Any + Send)) -> Self {
        let message = payload
            .downcast_ref::<&str>()
            .map(|&message| message.to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "文字列でない値で panic した".to_owned());
        Self { message }
    }
}

impl fmt::Display for JobPanic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ジョブが panic した: {}", self.message)
    }
}

impl std::error::Error for JobPanic {}

/// ワーカーが届ける結果。
#[derive(Debug, PartialEq, Eq)]
pub struct Delivery<O> {
    /// 結果の元になった入力の世代。
    pub generation: Generation,
    /// ジョブの出力か、ジョブの panic。
    pub result: Result<O, JobPanic>,
}

/// 最新の入力だけを処理するワーカー。`I` は入力の型。
///
/// `Engine` を捨てると、計算中のジョブを取り消し、ワーカーのスレッドの終了を待つ。
pub struct Engine<I> {
    shared: Arc<Shared<I>>,
    worker: Option<JoinHandle<()>>,
}

struct Shared<I> {
    slot: Mutex<Slot<I>>,
    wake: Condvar,
    /// 最後に `submit` した世代。終了するときは `u64::MAX` にして、計算中のジョブを取り消す。
    latest: AtomicU64,
    /// 届ける口が panic して届けられなかった結果の数。
    lost_deliveries: AtomicU64,
}

struct Slot<I> {
    /// まだ処理していない最新の入力と、その世代。
    pending: Option<(u64, I)>,
    last_generation: u64,
    shutdown: bool,
}

impl<I> Shared<I> {
    fn lock(&self) -> MutexGuard<'_, Slot<I>> {
        // 枠を握っている間に panic する処理はないが、毒が入っても枠の中身は壊れていないので使い続ける。
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 次の入力を待って取り出す。終了するなら `None`。
    fn take_next(&self) -> Option<(u64, I)> {
        let mut slot = self.lock();
        loop {
            if slot.shutdown {
                return None;
            }
            if let Some(next) = slot.pending.take() {
                return Some(next);
            }
            slot = self.wake.wait(slot).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl<I: Send + 'static> Engine<I> {
    /// ワーカーのスレッドを `WORKER_STACK_SIZE` のスタックで起動する。
    ///
    /// - `job` は入力と取り消しの判定を受け取り、出力か `Cancelled` を返す。長い計算の途中では
    ///   `token`（`&dyn Timeout` としても渡せる）を見て、無効なら `Err(Cancelled)` で止める。
    /// - `deliver` はワーカーのスレッドで、取り消されなかった結果ごとに 1 回呼ばれる（世代の順）。
    ///   mac 側はここでメインキューに回す。`deliver` が panic したらその結果は捨て、`lost_deliveries` を増やす。
    ///
    /// # Errors
    ///
    /// スレッドを作れなかったときは、`std::thread::Builder::spawn` のエラーを返す。
    pub fn spawn<O, J, D>(name: &str, job: J, deliver: D) -> io::Result<Self>
    where
        O: Send + 'static,
        J: FnMut(I, &CancelToken<'_>) -> Result<O, Cancelled> + Send + 'static,
        D: Fn(Delivery<O>) + Send + 'static,
    {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot {
                pending: None,
                last_generation: 0,
                shutdown: false,
            }),
            wake: Condvar::new(),
            latest: AtomicU64::new(0),
            lost_deliveries: AtomicU64::new(0),
        });
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name(name.to_owned())
            .stack_size(WORKER_STACK_SIZE)
            .spawn(move || run_worker(&worker_shared, job, deliver))?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    /// 入力を枠に入れ、その世代を返す。まだ処理していない古い入力は捨てる。
    /// 計算中のジョブがあれば、その取り消しの判定が無効になる。
    pub fn submit(&self, input: I) -> Generation {
        let mut slot = self.shared.lock();
        slot.last_generation += 1;
        let generation = slot.last_generation;
        slot.pending = Some((generation, input));
        // 枠を握ったまま世代を上げる。ワーカーが次に枠を取り出したときには、必ずこの世代が見えている
        // （古い値を読んで新しいジョブを誤って取り消すことがない）。
        self.shared.latest.store(generation, Ordering::Relaxed);
        drop(slot);
        self.shared.wake.notify_one();
        Generation(generation)
    }
}

impl<I> Engine<I> {
    /// 最後に `submit` した世代（まだ何も入れていなければ 0）。
    #[must_use]
    pub fn latest_generation(&self) -> Generation {
        Generation(self.shared.lock().last_generation)
    }

    /// 届ける口が panic して届けられなかった結果の数。
    #[must_use]
    pub fn lost_deliveries(&self) -> u64 {
        self.shared.lost_deliveries.load(Ordering::Relaxed)
    }
}

impl<I> fmt::Debug for Engine<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Engine")
            .field("latest_generation", &self.latest_generation())
            .field("lost_deliveries", &self.lost_deliveries())
            .finish_non_exhaustive()
    }
}

impl<I> Drop for Engine<I> {
    fn drop(&mut self) {
        let mut slot = self.shared.lock();
        slot.shutdown = true;
        slot.pending = None;
        // 計算中のジョブも取り消して、終了を待たせない。
        self.shared.latest.store(u64::MAX, Ordering::Relaxed);
        drop(slot);
        self.shared.wake.notify_one();
        // ワーカーの中ではジョブと届ける口の panic をすべて捕まえているので、join が失敗するのは
        // engine 自身の不具合だけ。黙って捨てずに呼び出し側へ伝える（すでに panic の途中なら二重の
        // panic で中断しないよう伝えない）。
        if let Some(worker) = self.worker.take()
            && let Err(payload) = worker.join()
            && !thread::panicking()
        {
            panic::resume_unwind(payload);
        }
    }
}

fn run_worker<I, O>(
    shared: &Shared<I>,
    mut job: impl FnMut(I, &CancelToken<'_>) -> Result<O, Cancelled>,
    deliver: impl Fn(Delivery<O>),
) {
    while let Some((generation, input)) = shared.take_next() {
        let token = CancelToken {
            latest: &shared.latest,
            generation,
        };
        // panic の後も同じ job を使い続ける。job が状態を持つなら、panic で途中になっても次の入力で
        // 困らない形にしておく（設計書 6 章の 1 と同じく、捕まえたら作り直せるものだけを持つ）。
        let result = match panic::catch_unwind(AssertUnwindSafe(|| job(input, &token))) {
            Ok(Ok(output)) => Ok(output),
            Ok(Err(Cancelled)) => continue,
            Err(payload) => Err(JobPanic::from_payload(payload.as_ref())),
        };
        let delivery = Delivery {
            generation: Generation(generation),
            result,
        };
        // 届ける口が panic しても、ワーカーを止めると以後の入力が黙って処理されなくなるので続ける。
        // panic の内容は panic フックが出し、ここでは数だけを残す。
        if panic::catch_unwind(AssertUnwindSafe(|| deliver(delivery))).is_err() {
            shared.lost_deliveries.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::hint::black_box;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::{Duration, Instant};

    use super::*;

    /// 待ちの上限。正しく動けばすぐ終わるので、遅い CI でも足りる長さにする。
    const WAIT: Duration = Duration::from_secs(10);

    fn channel<T>() -> (Sender<T>, Receiver<T>) {
        mpsc::channel()
    }

    /// 結果をチャンネルで同期的に受ける届け口。
    fn sink<O: Send + 'static>() -> (impl Fn(Delivery<O>) + Send + 'static, Receiver<Delivery<O>>) {
        let (sender, receiver) = channel();
        (
            move |delivery| sender.send(delivery).expect("受け手がいる"),
            receiver,
        )
    }

    /// 取り消されるまで回り、取り消されたら `Err(Cancelled)` を返す。
    fn spin_until_cancelled(token: &CancelToken<'_>) -> Result<(), Cancelled> {
        let deadline = Instant::now() + WAIT;
        while token.is_valid() {
            if Instant::now() > deadline {
                return Ok(());
            }
            thread::yield_now();
        }
        Err(Cancelled)
    }

    #[test]
    fn only_the_latest_pending_input_is_processed() {
        let (started, started_rx) = channel();
        let (release, release_rx) = channel::<()>();
        let (deliver, results) = sink();
        let engine = Engine::spawn(
            "engine-test",
            move |input: u32, _token: &CancelToken<'_>| {
                started.send(input).expect("受け手がいる");
                if input == 1 {
                    release_rx.recv_timeout(WAIT).expect("解放される");
                }
                Ok(input * 10)
            },
            deliver,
        )
        .expect("ワーカーを起動できる");

        assert_eq!(engine.submit(1), Generation(1));
        assert_eq!(started_rx.recv_timeout(WAIT).expect("始まる"), 1);
        // 1 の計算中に 3 つ入れると、枠に残るのは最後の 4 だけ。
        for input in 2..=4 {
            engine.submit(input);
        }
        release.send(()).expect("ジョブが待っている");

        let first = results.recv_timeout(WAIT).expect("届く");
        assert_eq!(
            first,
            Delivery {
                generation: Generation(1),
                result: Ok(10)
            }
        );
        let second = results.recv_timeout(WAIT).expect("届く");
        assert_eq!(
            second,
            Delivery {
                generation: Generation(4),
                result: Ok(40)
            }
        );
        assert_eq!(started_rx.recv_timeout(WAIT).expect("始まる"), 4);
        drop(engine);
        // 2 と 3 は処理されていない。
        assert_eq!(started_rx.try_iter().collect::<Vec<_>>(), Vec::<u32>::new());
    }

    #[test]
    fn a_newer_generation_cancels_the_running_job() {
        let (started, started_rx) = channel();
        let (outcome, outcome_rx) = channel();
        let (deliver, results) = sink();
        let engine = Engine::spawn(
            "engine-test",
            move |input: u32, token: &CancelToken<'_>| {
                if input == 1 {
                    started.send(()).expect("受け手がいる");
                    let spun = spin_until_cancelled(token);
                    outcome.send(spun).expect("受け手がいる");
                    return spun.map(|()| 0);
                }
                Ok(input)
            },
            deliver,
        )
        .expect("ワーカーを起動できる");

        engine.submit(1);
        started_rx.recv_timeout(WAIT).expect("始まる");
        engine.submit(2);
        // 1 は取り消されて届かず、最初に届くのは 2 の結果。
        let delivery = results.recv_timeout(WAIT).expect("届く");
        assert_eq!(
            delivery,
            Delivery {
                generation: Generation(2),
                result: Ok(2)
            }
        );
        // 1 のジョブは時間切れではなく、取り消しで止まった。
        assert_eq!(outcome_rx.try_recv(), Ok(Err(Cancelled)));
    }

    /// 設計書 3 章のテスト: 全面置換の差分の計算中に次の入力が来たら、古い計算は止まり、新しい結果だけが届く。
    #[test]
    fn a_full_replacement_diff_stops_when_the_next_input_arrives() {
        use crate::diff::{DiffOptions, compute_lines_diff};

        /// アプリと同じ時間の上限。取り消しが効かなければ、古い計算は上限まで回って先に届き、テストが落ちる。
        const OPTIONS: DiffOptions = DiffOptions {
            ignore_trim_whitespace: false,
            max_computation_time_ms: 5_000,
            extend_to_subwords: false,
        };

        fn lines(word: &str, count: usize) -> Vec<Vec<u16>> {
            (1..=count)
                .map(|n| {
                    format!("{word} {n}: text for the full replacement")
                        .encode_utf16()
                        .collect()
                })
                .collect()
        }

        let (started, started_rx) = channel();
        let (outcome, outcome_rx) = channel();
        let (deliver, results) = sink();
        let engine = Engine::spawn(
            "engine-test",
            move |(original, modified): (Vec<Vec<u16>>, Vec<Vec<u16>>), token: &CancelToken<'_>| {
                started.send(()).expect("受け手がいる");
                let original: Vec<&[u16]> = original.iter().map(Vec::as_slice).collect();
                let modified: Vec<&[u16]> = modified.iter().map(Vec::as_slice).collect();
                let diff = compute_lines_diff(&original, &modified, &OPTIONS, token);
                outcome.send(diff.is_some()).expect("受け手がいる");
                diff.map(|diff| diff.changes.len()).ok_or(Cancelled)
            },
            deliver,
        )
        .expect("ワーカーを起動できる");

        engine.submit((lines("Line", 2_000), lines("Row", 2_000)));
        started_rx
            .recv_timeout(WAIT)
            .expect("全面置換の計算が始まる");
        engine.submit((lines("Line", 3), lines("Line", 3)));

        let delivery = results.recv_timeout(WAIT).expect("届く");
        assert_eq!(
            delivery,
            Delivery {
                generation: Generation(2),
                result: Ok(0)
            },
            "最初に届くのは次の入力の結果"
        );
        assert_eq!(
            outcome_rx.try_iter().collect::<Vec<_>>(),
            [false, true],
            "全面置換の計算は取り消しで止まり、結果を返さない"
        );
    }

    #[test]
    fn finished_results_are_delivered_even_if_stale() {
        let (started, started_rx) = channel();
        let (release, release_rx) = channel::<()>();
        let (validity, validity_rx) = channel();
        let (deliver, results) = sink();
        let engine = Engine::spawn(
            "engine-test",
            move |input: u32, token: &CancelToken<'_>| {
                if input == 1 {
                    started.send(()).expect("受け手がいる");
                    release_rx.recv_timeout(WAIT).expect("解放される");
                    // 取り消しを見ずに計算を終えた。
                    validity.send(token.is_valid()).expect("受け手がいる");
                }
                Ok(input)
            },
            deliver,
        )
        .expect("ワーカーを起動できる");

        engine.submit(1);
        started_rx.recv_timeout(WAIT).expect("始まる");
        engine.submit(2);
        release.send(()).expect("ジョブが待っている");

        assert!(!validity_rx.recv_timeout(WAIT).expect("終わる"));
        let generations: Vec<Generation> = (0..2)
            .map(|_| results.recv_timeout(WAIT).expect("届く").generation)
            .collect();
        assert_eq!(generations, [Generation(1), Generation(2)]);
    }

    #[test]
    fn panics_are_delivered_as_errors_and_the_worker_keeps_running() {
        let (deliver, results) = sink();
        let engine = Engine::spawn(
            "engine-test",
            |input: u32, _token: &CancelToken<'_>| {
                assert!(input != 2, "壊れた入力 {input}");
                Ok(input)
            },
            deliver,
        )
        .expect("ワーカーを起動できる");

        let mut received = Vec::new();
        for input in 1..=3 {
            engine.submit(input);
            received.push(results.recv_timeout(WAIT).expect("届く"));
        }
        assert_eq!(
            received,
            [
                Delivery {
                    generation: Generation(1),
                    result: Ok(1)
                },
                Delivery {
                    generation: Generation(2),
                    result: Err(JobPanic {
                        message: "壊れた入力 2".to_owned()
                    })
                },
                Delivery {
                    generation: Generation(3),
                    result: Ok(3)
                },
            ]
        );
    }

    #[test]
    fn generations_increase_and_results_arrive_in_order() {
        let (deliver, results) = sink();
        let engine = Engine::spawn(
            "engine-test",
            |input: u32, token: &CancelToken<'_>| Ok((input, token.generation())),
            deliver,
        )
        .expect("ワーカーを起動できる");
        assert_eq!(engine.latest_generation(), Generation(0));

        let mut generations = Vec::new();
        for input in 1..=5 {
            let generation = engine.submit(input);
            let delivery = results.recv_timeout(WAIT).expect("届く");
            assert_eq!(delivery.generation, generation);
            assert_eq!(delivery.result, Ok((input, generation)));
            generations.push(generation);
        }
        assert!(generations.array_windows::<2>().all(|[a, b]| a < b));
        assert_eq!(engine.latest_generation(), Generation(5));
    }

    #[test]
    fn dropping_the_engine_cancels_the_running_job() {
        let (started, started_rx) = channel();
        let (finished, finished_rx) = channel();
        let (deliver, _results) = sink::<()>();
        let engine = Engine::spawn(
            "engine-test",
            move |(): (), token: &CancelToken<'_>| {
                started.send(()).expect("受け手がいる");
                let outcome = spin_until_cancelled(token);
                finished.send(outcome).expect("受け手がいる");
                outcome
            },
            deliver,
        )
        .expect("ワーカーを起動できる");
        engine.submit(());
        started_rx.recv_timeout(WAIT).expect("始まる");
        drop(engine);
        assert_eq!(finished_rx.try_recv(), Ok(Err(Cancelled)));
    }

    #[test]
    fn a_panicking_sink_does_not_stop_the_worker() {
        let (started, started_rx) = channel();
        let (sender, results) = channel();
        let engine = Engine::spawn(
            "engine-test",
            move |input: u32, _token: &CancelToken<'_>| {
                started.send(input).expect("受け手がいる");
                Ok(input)
            },
            move |delivery: Delivery<u32>| {
                assert!(delivery.result != Ok(1), "届ける口が壊れた");
                sender.send(delivery).expect("受け手がいる");
            },
        )
        .expect("ワーカーを起動できる");
        engine.submit(1);
        // 1 のジョブが始まってから 2 を入れるので、1 は置き換えられずに処理され、届ける口で panic する。
        assert_eq!(started_rx.recv_timeout(WAIT), Ok(1));
        engine.submit(2);
        let delivery = results.recv_timeout(WAIT).expect("届く");
        assert_eq!(delivery.result, Ok(2));
        assert_eq!(engine.lost_deliveries(), 1);
    }

    #[test]
    fn the_token_works_as_a_diff_timeout() {
        let latest = AtomicU64::new(7);
        let token = CancelToken {
            latest: &latest,
            generation: 7,
        };
        let timeout: &dyn Timeout = &token;
        assert!(timeout.is_valid());
        latest.store(8, Ordering::Relaxed);
        assert!(!timeout.is_valid());
        assert!(token.is_cancelled());
    }

    /// `base` からのスタックの使用量が `target` バイトに達するまで再帰し、達した使用量を返す。
    ///
    /// 1 段の大きさはビルドの設定で変わるので、段数ではなく局所変数の番地の差で使用量を測る。
    /// 配列を `black_box` に通して、再帰が最適化で消えないようにする。
    fn use_stack(base: usize, target: usize) -> usize {
        let frame = black_box([1_u8; 256]);
        let used = base.abs_diff((&raw const frame).addr());
        if used >= target {
            return used;
        }
        use_stack(base, target) + usize::from(black_box(frame)[255]) - 1
    }

    #[test]
    fn the_worker_has_a_larger_stack_than_the_default() {
        // 4 MiB を使う。既定の 2 MiB のスタックではあふれるが、WORKER_STACK_SIZE（8 MiB）なら足りる。
        const TARGET: usize = 4 * 1024 * 1024;
        let (deliver, results) = sink();
        let engine = Engine::spawn(
            "engine-test",
            |(): (), _token: &CancelToken<'_>| {
                let marker = black_box(0_u8);
                Ok(use_stack((&raw const marker).addr(), TARGET))
            },
            deliver,
        )
        .expect("ワーカーを起動できる");
        engine.submit(());
        let delivery = results.recv_timeout(WAIT).expect("届く");
        assert!(matches!(delivery.result, Ok(used) if used >= TARGET));
    }
}
