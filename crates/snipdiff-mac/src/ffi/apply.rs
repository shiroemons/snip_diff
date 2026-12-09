//! GCD の `dispatch_apply` で、仕事を並行して動かす（設計書 7 章のハイライトの左右）。

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use dispatch2::{DispatchQoS, DispatchQueue, GlobalQueueIdentifier};

type Work<'a> = &'a (dyn Fn(usize) + Sync);

/// `work(0)`〜`work(iterations - 1)` を `QOS_CLASS_UTILITY` の global queue で並行して動かし、
/// すべて終わるまで待つ。呼んだスレッドも仕事の 1 つを受け持つ。
///
/// `std::thread` を作らないのは、ハイライトのキュー（`QOS_CLASS_UTILITY`）から作ったスレッドが
/// `QOS_CLASS_DEFAULT` になり、差分の計算と CPU を取り合うため。
pub(crate) fn on_utility_queue(iterations: usize, work: Work<'_>) {
    unsafe extern "C-unwind" fn trampoline(context: *mut c_void, index: usize) {
        // SAFETY: context は下で渡した `work`（`Work` の参照）を指し、dispatch_apply_f が戻るまで
        // 生きている。`Work` は Sync なので、複数のスレッドから同時に呼んでよい。
        let work = unsafe { &*context.cast::<Work<'_>>() };
        // panic を libdispatch のフレームへ突き抜けさせない。呼ぶ側の仕事は panic を自分で捕まえて
        // 結果に残すので、ここに来るのは仕事の外の不具合だけ。その回の仕事は結果を残さずに終わる。
        if catch_unwind(AssertUnwindSafe(|| work(index))).is_err() {
            crate::diag::log!("並行の仕事 {index} が panic した");
        }
    }
    let queue = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::Utility,
    ));
    let context = (&raw const work).cast_mut().cast::<c_void>();
    // SAFETY: trampoline は context を `Work` の参照として読む。context は `work` 変数を指し、
    // dispatch_apply_f はすべての回が終わるまで戻らない。
    unsafe { DispatchQueue::apply_f(iterations, Some(&queue), context, trampoline) };
}
