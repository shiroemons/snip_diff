//! 診断の出力。計測の値は標準出力（計測のハーネスが読む）、ログは標準エラーに出す。
//!
//! 出力先をこの 1 か所に集め、clippy の `print_stdout` と `print_stderr` の例外もここだけにする。

use std::fmt::Arguments;
use std::io::{self, Write as _};

/// 計測の値を `NAME=12.3` の形で標準出力に出す。
#[expect(
    clippy::print_stdout,
    reason = "計測のハーネスが標準出力から値を読むため"
)]
pub(crate) fn metric(name: &str, ms: f64) {
    println!("{name}={ms:.1}");
    // ハーネスはパイプで読むので、行ごとに確実に届ける。
    if let Err(error) = io::stdout().flush() {
        write_log(format_args!("計測の値 {name} を書き出せなかった: {error}"));
    }
}

/// 数でない値を `NAME=値` の形で標準出力に出す（台本の `gallery` が、撮る場面と矩形を伝える）。
#[cfg(feature = "e2e-driver")]
#[expect(
    clippy::print_stdout,
    reason = "台本を動かすスクリプトが標準出力から読むため"
)]
pub(crate) fn text(name: &str, value: &str) {
    println!("{name}={value}");
    if let Err(error) = io::stdout().flush() {
        write_log(format_args!("{name} を書き出せなかった: {error}"));
    }
}

/// ログを標準エラーに出す。
///
/// 書けなくても panic しない。GCD の踏み台（ffi/apply.rs）など、C のフレームの上で panic を捕まえた
/// 後にも呼ぶので、ここで panic すると libdispatch のフレームへ巻き戻しが抜けるため（`eprintln!` は
/// 書けないと panic する）。書けなかったログは報告する先がないので捨てる。
pub(crate) fn write_log(message: Arguments<'_>) {
    let _unreported = writeln!(io::stderr().lock(), "{message}");
}

/// `format!` と同じ書き方でログを出す。
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::diag::write_log(format_args!($($arg)*))
    };
}

pub(crate) use log;
