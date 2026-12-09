//! GCD の `dispatch_apply` で、左右の仕事を並行して動かす（設計書 7 章のハイライトの左右）。

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use dispatch2::{DispatchQoS, DispatchQueue, GlobalQueueIdentifier};
use snipdiff_core::highlight::Work;

/// `original` と `modified` を `QOS_CLASS_UTILITY` の global queue で並行して動かし、両方が終わるまで
/// 待つ。呼んだスレッドも片方を受け持つ。
///
/// `std::thread` を作らないのは、ハイライトのキュー（`QOS_CLASS_UTILITY`）から作ったスレッドが
/// `QOS_CLASS_DEFAULT` になり、差分の計算と CPU を取り合うため。
pub(crate) fn join_on_utility_queue(original: Work<'_>, modified: Work<'_>) {
    unsafe extern "C-unwind" fn trampoline(context: *mut c_void, index: usize) {
        // SAFETY: context は下で渡した `works`（`[Work; 2]`）を指し、dispatch_apply_f が戻るまで
        // 生きている。`Work` は Sync なので、2 つのスレッドから同時に読んで呼んでよい。
        let works = unsafe { &*context.cast::<[Work<'_>; 2]>() };
        let Some(work) = works.get(index) else {
            return;
        };
        // panic を libdispatch のフレームへ突き抜けさせない。呼ぶ側の仕事は panic を自分で捕まえて
        // 結果に残すので、ここに来るのは仕事の外の不具合だけ。その回の仕事は結果を残さずに終わり、
        // 呼ぶ側が「動かなかった側がある」として panic する。
        if catch_unwind(AssertUnwindSafe(work)).is_err() {
            crate::diag::log!("並行の仕事 {index} が panic した");
        }
    }
    let works: [Work<'_>; 2] = [original, modified];
    let queue = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::Utility,
    ));
    let context = (&raw const works).cast_mut().cast::<c_void>();
    // SAFETY: trampoline は context を `[Work; 2]` の参照として読むだけで、書き換えない。context は
    // `works` 変数を指し、dispatch_apply_f はすべての回が終わるまで戻らない。
    unsafe { DispatchQueue::apply_f(works.len(), Some(&queue), context, trampoline) };
}
