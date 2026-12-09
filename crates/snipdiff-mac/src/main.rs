//! SnipDiff の macOS アプリ本体（純 AppKit）。
//!
//! unsafe は ffi/ だけに置く。define_class! のクラスは ffi/ の薄い踏み台にし、
//! 中身は安全な側（app など）の関数に渡す（設計書 14 章）。

#![deny(unsafe_code)]

mod app;
#[allow(unsafe_code)]
mod ffi;
mod updater;

use std::time::Instant;

use objc2_foundation::MainThreadMarker;

fn main() {
    let started = Instant::now();
    let mtm = MainThreadMarker::new().expect("メインスレッドで起動する");
    app::run(mtm, started);
}
