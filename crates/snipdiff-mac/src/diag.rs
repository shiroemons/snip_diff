//! 診断の出力。計測の値は標準出力（計測のハーネスが読む）、ログは標準エラーに出す。
//!
//! 出力先をこの 1 か所に集め、clippy の `print_stdout` と `print_stderr` の例外もここだけにする。

use std::fmt::Arguments;
use std::io::Write as _;

/// 計測の値を `NAME=12.3` の形で標準出力に出す。
#[expect(
    clippy::print_stdout,
    reason = "計測のハーネスが標準出力から値を読むため"
)]
pub(crate) fn metric(name: &str, ms: f64) {
    println!("{name}={ms:.1}");
    // ハーネスはパイプで読むので、行ごとに確実に届ける。
    if let Err(error) = std::io::stdout().flush() {
        write_log(format_args!("計測の値 {name} を書き出せなかった: {error}"));
    }
}

/// ログを標準エラーに出す。
#[expect(clippy::print_stderr, reason = "ログの出力先をここに集めているため")]
pub(crate) fn write_log(message: Arguments<'_>) {
    eprintln!("{message}");
}

/// `format!` と同じ書き方でログを出す。
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::diag::write_log(format_args!($($arg)*))
    };
}

pub(crate) use log;
