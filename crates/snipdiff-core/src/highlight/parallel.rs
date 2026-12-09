//! 左右の解析を並行して動かす口（設計書 7 章）。

use std::fmt;
use std::thread;

/// `work(0)` と `work(1)` を並行して動かし、両方が終わるまで待つ。
///
/// アプリは GCD の `dispatch_apply`（的は `QOS_CLASS_UTILITY` の global queue）で実装する。ハイライトの
/// キューのスレッドから `std::thread` を作ると、新しいスレッドは `QOS_CLASS_UTILITY` を引き継がずに
/// `QOS_CLASS_DEFAULT` になり、差分の計算と CPU を取り合うため（段階 1 で確かめた）。`work` は panic
/// しない（呼ぶ側で捕まえる）ので、実装は C の関数をまたいで呼んでよい。
pub trait Parallel: Send + Sync + fmt::Debug {
    fn join(&self, work: &(dyn Fn(usize) + Sync));
}

/// `std::thread::scope` で動かす実装。テストと core 単体の計測に使う。
#[derive(Clone, Copy, Debug, Default)]
pub struct ScopedThreads;

impl Parallel for ScopedThreads {
    fn join(&self, work: &(dyn Fn(usize) + Sync)) {
        thread::scope(|scope| {
            scope.spawn(|| work(1));
            work(0);
        });
    }
}
