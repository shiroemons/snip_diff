//! 時間の上限と取り消しの判定。Monaco の `DateTimeout` と `InfiniteTimeout` に当たる。

use std::cell::Cell;
use std::time::{Duration, Instant};

use super::types::Timeout;

/// 経過時間を測る時計。テストでは差し替えて、時間切れを決定的に起こす（設計書 3 章）。
pub trait Clock {
    /// 単調に増える時刻。起点は任意で、差だけを使う。
    fn now(&self) -> Duration;
}

/// 実際の時計（`Instant`）。
#[derive(Clone, Copy, Debug)]
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Valid,
    TimedOut,
    Cancelled,
}

/// 1 回の差分の計算の全体で共有する判定。
///
/// Monaco は行の対応づけと、すべての文字単位の精緻化で 1 つの `DateTimeout` を共有し、
/// 一度上限に達したら以後はずっと無効を返す。ここでも同じく、一度無効になったら戻らない。
/// 時間の上限に加えて、呼び出し側の `Timeout`（engine の世代の取り消し）も同じ場所で見る（設計書 6 章の 2）。
pub(crate) struct Deadline<'a> {
    cancel: &'a dyn Timeout,
    clock: &'a dyn Clock,
    start: Duration,
    /// `None` は上限なし（Monaco の `maxComputationTimeMs` が 0 のときの `InfiniteTimeout`）。
    limit: Option<Duration>,
    state: Cell<State>,
}

impl<'a> Deadline<'a> {
    pub(crate) fn new(
        max_computation_time_ms: u64,
        cancel: &'a dyn Timeout,
        clock: &'a dyn Clock,
    ) -> Self {
        Self {
            cancel,
            clock,
            start: clock.now(),
            limit: (max_computation_time_ms > 0)
                .then(|| Duration::from_millis(max_computation_time_ms)),
            state: Cell::new(State::Valid),
        }
    }

    /// 計算を続けてよいか。Monaco の `ITimeout.isValid`。
    pub(crate) fn is_valid(&self) -> bool {
        if self.state.get() != State::Valid {
            return false;
        }
        // 取り消しを先に見る。取り消された計算は結果を捨てるので、「簡易表示」と区別する。
        if !self.cancel.is_valid() {
            self.state.set(State::Cancelled);
            return false;
        }
        if let Some(limit) = self.limit
            && self.clock.now().saturating_sub(self.start) >= limit
        {
            self.state.set(State::TimedOut);
            return false;
        }
        true
    }

    /// 取り消しで止まったか。止まったときの結果は使わない。
    pub(crate) fn was_cancelled(&self) -> bool {
        self.state.get() == State::Cancelled
    }
}
