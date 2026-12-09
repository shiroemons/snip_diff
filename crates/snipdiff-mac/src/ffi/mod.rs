//! unsafe を閉じ込める層。ここの外はワークスペースの lint で `unsafe_code` が deny。
//!
//! - `define_class!` のクラスは薄い踏み台にし、中身は安全な側の関数に渡す。
//! - 踏み台の中で `catch_unwind` し、panic を AppKit のフレームへ突き抜けさせない。
//! - unsafe なブロックには SAFETY コメントを必ず書く。

pub(crate) mod app_delegate;
pub(crate) mod appkit;

use std::panic::{AssertUnwindSafe, catch_unwind};

/// 踏み台から安全な側を呼ぶ。panic はログに残して握り、AppKit には戻り値の既定値を返す。
///
/// `define_class!` のメソッドは `extern "C-unwind"` なので、捕まえないと panic が
/// AppKit のフレームを突き抜ける（設計書 14 章）。
pub(crate) fn guarded<R: Default>(what: &str, f: impl FnOnce() -> R) -> R {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "（文字列でない panic）".to_owned());
            crate::diag::log!("{what} で panic を捕まえた: {message}");
            R::default()
        }
    }
}
