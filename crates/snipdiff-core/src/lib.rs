//! SnipDiff の GUI に依存しないロジック。
//!
//! テキストは UTF-16 のコードユニット列（`Vec<u16>`）で持ち、位置は（行, UTF-16 の列）で表す。
//! `NSString` と Monaco がどちらも UTF-16 なので、境界での変換をなくすため。
//! 設計は docs/rust-migration/design.md の 2〜4 章と 6 章。

#![forbid(unsafe_code)]

// 行番号・列（u32）を添字（usize）にするとき、std に From がないので `as usize` を使う
// （docs/rust-style.md）。値が欠けないことをここで保証する。
const _: () = assert!(
    usize::BITS >= u32::BITS,
    "u32 を usize に欠けずに変換できる環境だけを対象にする"
);

pub mod cleanup;
pub mod compute;
pub mod diff;
pub mod edit;
pub mod engine;
pub mod highlight;
pub mod migration;
pub mod session;
pub mod settings;
pub mod status;
pub mod text;
pub mod unicode;
pub mod view;

#[cfg(test)]
mod test_support;
