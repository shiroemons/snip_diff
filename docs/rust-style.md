# Rust の書き方

SnipDiff の Rust のコード（`crates/`）を書くときの決まりです。Rust 1.100 で使える書き方にそろえ、古い書き方を残しません。lint で検査できる決まりは lint に任せ、この文書には lint で検査できない決まりと、例外の扱いを書きます。

## 前提

| 項目 | 値 | 置き場所 |
|---|---|---|
| ツールチェーン | 1.100.1 | `rust-toolchain.toml` |
| edition | 2024 | ルートの `Cargo.toml` |
| 最低対応版（`rust-version`） | 1.100 | ルートの `Cargo.toml` |
| rustfmt の様式 | 2024 | `rustfmt.toml` |
| lint の設定 | 警告もエラーにする | `Cargo.toml` と `clippy.toml` |

`rust-version` を最新の版に合わせています。そのため clippy は 1.100 までの API を前提にし、古い API の呼び出しを新しい API に書き換えるよう指摘します。

## 検査

コミットの前に、次の 2 つを通します。

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

lint の例外は、必要な最小の範囲に `#[expect(lint, reason = "...")]` で付け、理由を書きます。`#[allow]` は使いません。`expect` なら、指摘が出なくなった時点で不要な例外だと分かるためです。lint の設定を変えるときは、理由をルートの `Cargo.toml` のコメントに書きます。

## lint で強制する書き方

次の書き方は lint が指摘します。

| 書き方 | lint |
|---|---|
| モジュールは `foo.rs` と `foo/` に置く | `clippy::mod_module_files` |
| メソッドのためだけのトレイトは `use Trait as _;` | `clippy::unused_trait_names` |
| `ref` を使わず、参照に対する match で束縛する | `clippy::ref_patterns` |
| 早く抜ける `match` は `let ... else` にする | `clippy::manual_let_else` |
| 書式文字列には変数を埋め込む（`{name}`） | `clippy::uninlined_format_args` |
| ポインタの変換は `cast()` と `&raw const` | `clippy::ptr_as_ptr` など |
| unsafe ブロックは操作ごとに分ける | `clippy::multiple_unsafe_ops_per_block` |
| unsafe ブロックに SAFETY コメントを書く | `clippy::undocumented_unsafe_blocks` |
| unsafe は `snipdiff-mac` の `ffi` の中だけ | `unsafe_code` |
| 標準出力・標準エラーへの出力は `diag` だけで行う | `clippy::print_stdout` など |

## lint で検査できない書き方

次の場面では、右の列の書き方を使います。

| 場面 | 使う書き方 | 安定化 |
|---|---|---|
| 条件の中で `if let` を重ねる | let チェーン（`if let Some(x) = a && x > 0`） | 1.88 |
| match の腕の中で `if let` を書く | `if let` ガード | 1.95 |
| 戻らない関数 | 戻り値の型を `!` にする | 1.100 |
| スコープを抜けるときに後始末する | `std::mem::DropGuard` | 1.100 |
| 遅延して初期化する static | `LazyLock`・`OnceLock` | 1.80 |
| スレッド内の遅延初期化 | `LazyCell`・`OnceCell` | 1.80 |
| `Cell` の値を読んで書き戻す | `Cell::update` | 1.88 |
| テストで列挙子の形を確かめる | `assert_matches!` | 1.96 |
| その場限りの `Display` の実装 | `std::fmt::from_fn` | 1.93 |
| `cfg` で実装を切り替える | `cfg_select!` | 1.95 |
| 隣り合う要素を組で見る | `array_windows::<2>()` | 1.94 |
| 固定の長さで区切る | `as_chunks::<N>()` | 1.88 |
| 長さと添字から `Vec` を作る | `Vec::from_fn(len, f)` | 1.100 |
| 接頭辞・接尾辞があれば外す | `trim_prefix`・`trim_suffix` | 1.100 |
| `map_or(Default::default(), f)` | `map_or_default(f)` | 1.98 |
| 条件に合う要素を取り出す | `Vec::extract_if` | 1.87 |
| 2 か所を同時に可変で借りる | `get_disjoint_mut` | 1.86 |
| コンパイル時に確かめる | `const { assert!(...) }` | 1.79 |

`assert_matches!` だけは、使うファイルで `use std::assert_matches;` が必要です。

## 標準ライブラリで足りる crate

次の crate は追加しません。標準ライブラリの右の列の機能で同じことができます。

| crate | 代わりに使うもの |
|---|---|
| `lazy_static`・`once_cell` | `LazyLock`・`OnceLock`・`LazyCell`・`OnceCell` |
| `scopeguard` | `std::mem::DropGuard` |
| `cfg-if` | `cfg_select!` |
| `static_assertions` | `const { assert!(...) }` |
| `assert_matches` | `std::assert_matches!` |

## 速さのための書き方

`core::hint::cold_path`、`get_unchecked` などの unsafe な添字、手書きの SIMD は、計測で効果を確かめた箇所にだけ使います。効果を示す計測の結果を、コメントかコミットの説明に残します。

## 版を上げるとき

1. `rust-toolchain.toml` の `channel` と、ルートの `Cargo.toml` の `rust-version` を同時に上げます。
2. リリースノートの Language と Stabilized APIs を読み、使う場面がある機能を「lint で検査できない書き方」の表に足します。
3. 新しい clippy の指摘を直し、整形と lint を通します。
