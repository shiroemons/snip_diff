//! テストだけで使う道具。

use std::sync::{Mutex, PoisonError};

/// AppKit（フォント・TextKit）を使うテストの本体を、1 件ずつ、自動解放プールの中で動かす。
///
/// cargo test はテストを別々のスレッドで動かし、終わったスレッドは閉じる。スレッドが閉じるときには、
/// そのスレッドの自動解放プールに残った AppKit の物がまとめて解放される。その解放と、別のスレッドの
/// テストのフォントの作成が重なると、`+[NSFont monospacedSystemFontOfSize:weight:]` が NULL を返して
/// 落ちる（CI と手元で起きた。1 スレッドで順に動かすと起きない。鍵だけで 1 件ずつ動かすと手元で約半分が
/// 落ち、プールもこの中で空にすると 120 回とも通った）。アプリはメインスレッドでしか AppKit を
/// 使わないので、テストだけの問題である。鍵を持っている間に本体の物もプールに残った物も解放し終え、
/// ほかのテストの AppKit の利用と重ならないようにする。
pub(crate) fn with_appkit<R>(body: impl FnOnce() -> R) -> R {
    static LOCK: Mutex<()> = Mutex::new(());
    // 先に落ちたテストが鍵を毒しても、ほかのテストは続けて動かす（落ちた理由はそのテストが示す）。
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    objc2::rc::autoreleasepool(|_| body())
}
