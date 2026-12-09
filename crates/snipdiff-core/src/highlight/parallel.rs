//! 左右の解析を並行して動かす口（設計書 7 章）。

use std::fmt;
use std::thread;

/// アプリのハイライトのスレッド（GCD）のスタックの大きさ。テストの並行も同じ大きさで動かし、解析と
/// 正規表現のコンパイルがこの大きさで足りることを確かめる。
pub const WORKER_STACK_SIZE: usize = 512 * 1024;

/// 左右の仕事。並行して呼ばれるので Sync。
pub type Work<'a> = &'a (dyn Fn() + Sync);

/// `original` と `modified` を並行して動かし、両方が終わるまで待つ。
///
/// アプリは GCD の `dispatch_apply`（的は `QOS_CLASS_UTILITY` の global queue）で実装する。ハイライトの
/// キューのスレッドから `std::thread` を作ると、新しいスレッドは `QOS_CLASS_UTILITY` を引き継がずに
/// `QOS_CLASS_DEFAULT` になり、差分の計算と CPU を取り合うため（段階 1 で確かめた）。仕事は panic
/// しない（呼ぶ側で捕まえる）ので、実装は C の関数をまたいで呼んでよい。
pub trait Parallel: Send + Sync + fmt::Debug {
    fn join(&self, original: Work<'_>, modified: Work<'_>);
}

/// `std::thread::scope` で動かす実装。テストと core 単体の計測に使う。
#[derive(Clone, Copy, Debug, Default)]
pub struct ScopedThreads;

impl Parallel for ScopedThreads {
    #[expect(
        clippy::expect_used,
        reason = "テストと計測でだけ使う。スレッドを作れないなら続けられない"
    )]
    fn join(&self, original: Work<'_>, modified: Work<'_>) {
        thread::scope(|scope| {
            thread::Builder::new()
                .stack_size(WORKER_STACK_SIZE)
                .spawn_scoped(scope, modified)
                .expect("解析のスレッドを作れる");
            original();
        });
    }
}
