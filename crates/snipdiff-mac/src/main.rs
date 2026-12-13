//! SnipDiff の macOS アプリ本体（純 AppKit）。
//!
//! unsafe は `ffi/` だけに置く（ワークスペースの lint で `unsafe_code` を deny にしている）。
//! `define_class!` のクラスは `ffi/` の薄い踏み台にし、中身は安全な側（app など）の関数に渡す
//! （設計書 14 章）。

mod app;
mod chrome;
mod colors;
mod compute;
mod control_glyphs;
mod diag;
mod diff_view;
#[cfg(feature = "e2e-driver")]
mod e2e;
mod eol;
#[expect(
    unsafe_code,
    reason = "objc2 の unsafe な呼び出しとクラス定義を ffi/ に閉じ込めるため"
)]
mod ffi;
mod gutter;
mod highlight;
mod input;
mod large_paste;
mod migration;
mod overview;
mod preferences;
mod settings_store;
mod shortcuts;
#[cfg(test)]
mod test_support;
mod text_panel;
mod text_style;
mod unicode;
mod updater;
mod whats_new;
mod window;

use std::time::Instant;

use objc2_foundation::MainThreadMarker;

fn main() {
    let started = Instant::now();
    let mtm = MainThreadMarker::new().expect("メインスレッドで起動する");
    app::run(mtm, started);
}
