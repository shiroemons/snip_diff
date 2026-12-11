//! unsafe を閉じ込める層。ここの外はワークスペースの lint で `unsafe_code` が deny。
//!
//! - `define_class!` のクラスは薄い踏み台にし、中身は安全な側の関数に渡す。
//! - 踏み台の中で `catch_unwind` し、panic を AppKit のフレームへ突き抜けさせない。
//! - unsafe なブロックには SAFETY コメントを必ず書く。

pub(crate) mod app_delegate;
pub(crate) mod appkit;
pub(crate) mod apply;
pub(crate) mod color;
pub(crate) mod controls;
pub(crate) mod diff_layout;
#[cfg(feature = "e2e-driver")]
pub(crate) mod ime;
pub(crate) mod input_delegate;
pub(crate) mod line_layout;
pub(crate) mod notify;
pub(crate) mod overview;
pub(crate) mod paint;
pub(crate) mod pasteboard;
pub(crate) mod preferences_window;
pub(crate) mod ruler;
#[cfg(feature = "e2e-driver")]
pub(crate) mod snapshot;
pub(crate) mod sparkle;
pub(crate) mod split_delegate;
pub(crate) mod text_view;
pub(crate) mod toolbar;
pub(crate) mod undo;

use std::panic::{AssertUnwindSafe, catch_unwind};

/// 踏み台から安全な側を呼ぶ。panic はログに残して握り、AppKit には戻り値の既定値を返す。
///
/// `define_class!` のメソッドは `extern "C-unwind"` なので、捕まえないと panic が
/// AppKit のフレームを突き抜ける（設計書 14 章）。
pub(crate) fn guarded<R: Default>(what: &str, f: impl FnOnce() -> R) -> R {
    guarded_or(what, R::default(), f)
}

/// `guarded` と同じだが、panic したときに AppKit へ返す値を指定する。
///
/// 既定値では困るもの（`false` を返すと打鍵が止まる `shouldChange` 系など）に使う。
pub(crate) fn guarded_or<R>(what: &str, fallback: R, f: impl FnOnce() -> R) -> R {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("（文字列でない panic）");
            crate::diag::log!("{what} で panic を捕まえた: {message}");
            fallback
        }
    }
}
