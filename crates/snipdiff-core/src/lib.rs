//! SnipDiff の GUI に依存しないロジック。
//!
//! テキストは UTF-16 のコードユニット列（`Vec<u16>`）で持ち、位置は（行, UTF-16 の列）で表す。
//! `NSString` と Monaco がどちらも UTF-16 なので、境界での変換をなくすため。
//! 設計は docs/rust-migration/design.md の 2〜4 章と 6 章。

#![forbid(unsafe_code)]

pub mod diff;
pub mod engine;
#[cfg(feature = "provisional-similar")]
pub mod provisional_diff;
pub mod text;
pub mod view;
