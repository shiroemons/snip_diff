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

コミットの前に、次のスクリプトを通します。CI も同じスクリプトを使います。

```sh
scripts/check-rust.sh
```

スクリプトが行う検査は次のとおりです。

| 検査 | コマンド |
|---|---|
| 整形 | `cargo fmt --all --check` |
| lint（製品の構成） | `cargo clippy --workspace --all-targets` |
| lint（全 feature） | `cargo clippy --workspace --all-targets --all-features` |
| テスト（2 つの構成） | `cargo test --workspace`（`--all-features` でも） |
| ドキュメント | `cargo doc --workspace --no-deps --document-private-items` |
| 依存の禁止 | `cargo deny check bans`（設定は `deny.toml`） |
| 旧テストの対応表 | `scripts/check-migration-map.sh` |

- cargo-deny は `cargo install --locked cargo-deny` で入れます。`deny.toml` は `all-features = true` で、feature で入る依存にも禁止を効かせます。既定では、既定の feature の依存しか調べないためです。
- 警告は `CARGO_BUILD_WARNINGS=deny` で失敗にします。clippy に `-D warnings` を渡す方法は、cargo 自身の lint（`cargo::unused_dependencies` など）に効かないため使いません。
- rustdoc の lint は `RUSTDOCFLAGS="-D warnings"` で失敗にします。
- lint を 2 つの構成で回すのは、feature（`e2e-driver`）の有無で使われるコードが変わり、`dead_code` などの結果が変わるためです。

lint の例外は、必要な最小の範囲に `#[expect(lint, reason = "...")]` で付け、理由を書きます。`#[allow]` は使いません。`expect` なら、指摘が出なくなった時点で不要な例外だと分かるためです。lint の設定を変えるときは、理由をルートの `Cargo.toml` のコメントに書きます。

構成によって指摘が出たり出なかったりする例外は、次のどちらかで書きます。片方の構成でしか出ない指摘に `expect` を付けると、もう片方の構成で `unfulfilled_lint_expectations` になるためです。

- 項目ごと `#[cfg(feature = "...")]` で外す（こちらを優先します）。
- `#[cfg_attr(not(feature = "e2e-driver"), expect(dead_code, reason = "..."))]` のように、出る構成にだけ付ける。

統合テストは `tests/<名前>/main.rs` に 1 つの crate としてまとめ、補助のモジュールは同じフォルダの `support.rs` に置きます。`tests/common/mod.rs` は `mod_module_files` に当たり、テストのファイルを分けるとリンクの回数も増えるためです。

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
| スレッドは `thread::Builder` でスタックの大きさを決めて作る | `clippy::disallowed_methods` |
| 空白の判定と trim は、JS に合わせて移植した関数を使う | `clippy::disallowed_methods` |
| HashMap・HashSet を for で回さない | `clippy::iter_over_hash_type` |
| 64KiB を超えるスタックフレームを作らない | `clippy::large_stack_frames` |

`disallowed_methods` の対象と理由は `clippy.toml` にあります。JS と std の空白の定義は違います（例: `str::trim` は U+0085 を外し、U+FEFF を外しません。JS の `trim` はその逆です）。ASCII 版（`is_ascii_whitespace`・`trim_ascii` など）は U+000B を空白に含めませんが、JS は含めます。また std の Unicode の版はツールチェーンを上げると変わります。

## lint で検査できない書き方

次の場面では、右の列の書き方を使います。

| 場面 | 使う書き方 | 安定化 |
|---|---|---|
| 条件の中で `if let` を重ねる | let チェーン（`if let Some(x) = a && x > 0`） | 1.88 |
| match の腕の中で `if let` を書く | `if let` ガード | 1.95 |
| 失敗しない処理の `Result` | `Result<T, !>`（`Infallible` は `!` の別名） | 1.100 |
| スコープを抜けるときに後始末する | `std::mem::DropGuard` | 1.100 |
| 遅延して初期化する static | `LazyLock` | 1.80 |
| 一度だけ値を入れる static | `OnceLock` | 1.70 |
| スレッド内の遅延初期化 | `LazyCell` | 1.80 |
| スレッド内で一度だけ値を入れる | `OnceCell` | 1.70 |
| `Cell` の値を読んで書き戻す | `Cell::update` | 1.88 |
| テストで列挙子の形を確かめる | `assert_matches!`・`debug_assert_matches!` | 1.96 |
| 整数の符号を付け替える | `cast_signed()`・`cast_unsigned()` | 1.87 |
| 負にならない不変条件の引き算 | `strict_sub` | 1.91 |
| 共有をやめて中身を取り出す | `Rc::into_inner` | 1.70 |
| スライスの中の部分の位置を求める | `subslice_range` | 1.98 |
| スライスの中の要素の添字を求める | `element_offset` | 1.94 |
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

`assert_matches!` と `debug_assert_matches!` は、使うファイルで `use std::assert_matches;`（または `debug_assert_matches`）が必要です。`trim_prefix`・`trim_suffix` は `str` だけでなく `[T]` にもあり、UTF-16 の行（`[u16]`）にも使えます。

## 場面ごとの決まり

- 整数の変換に `as` を使いません。ただし u32 から usize への変換だけは `as usize` を使います。std に `From<u32> for usize` がなく、対象は 64 ビットの macOS だけなので値が欠けないためです（core の `lib.rs` の `const` の assert で保証しています）。
  - 広げる変換は `u32::from` などの `From` を使います。
  - 狭める変換は `u32::try_from` を使います。
  - 符号を付け替えるときは `cast_signed()`・`cast_unsigned()` を使います。
  - 負になりうる引き算は `checked_sub` を使います。負にならないことが不変条件なら `strict_sub` を使います（リリースでも panic し、ワーカーの `catch_unwind` で止まります）。
- `Mutex` は `lock().unwrap_or_else(PoisonError::into_inner)` でロックします。ワーカーはジョブが panic しても止めない設計なので、毒化（poison）で次の世代まで止まらないようにするためです。ガードは 1 文で取り出し、すぐに手放します（`significant_drop_tightening` を外した代わりの決まりです）。
- AppKit を呼んでいる間は `RefCell` の借用を持ちません（設計書 6 章）。再入を防ぐフラグは `DropGuard` で戻します。panic で巻き戻るときも戻るためです。

  ```rust
  applying.set(true);
  let _reset = DropGuard::new(&applying, |flag| flag.set(false));
  ```

- 経路などの再帰する構造を手放すときは、`Rc::try_unwrap(..).ok()` ではなく `Rc::into_inner` で中身を取り出し、ループで崩します。
- `Result` を捨てません。`let _ = ...` や、名前を付けた束縛（`let _flushed = ...`）で黙らせません。名前を付けた束縛は、ガードなら AppKit を呼んでいる間も残ってしまいます。
  - 報告先があれば、`if let Err(error) = ...` でログに残します（mac の `diag`）。
  - 報告先がなければ（core には `diag` がありません）、`?` で呼び出し元に返します。
  - 受け手が閉じたチャンネルへの送信の失敗は、`if tx.send(x).is_err() { break; }` のように、ワーカーを終える合図として扱います。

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

次のものは、計測で効果を確かめた箇所にだけ使います。効果を示す計測の結果を、コメントかコミットの説明に残します。

- `core::hint::cold_path`
- `get_unchecked` などの unsafe な添字
- 手書きの SIMD
- 独自のアロケータ（`std::alloc::Allocator`・`Vec::new_in` など。1.100）

## 版を上げるとき

1. `rust-toolchain.toml` の `channel` と、ルートの `Cargo.toml` の `rust-version` を同時に上げます。
2. リリースノートの Language と Stabilized APIs を読み、使う場面がある機能を「lint で検査できない書き方」の表に足します。
3. `char::UNICODE_VERSION` が変わったかを確かめます。変わったら、std の文字の判定に頼る箇所と、Unicode の表（xtask で作るもの）を見直します。
4. 文字列の `{:?}` の出力が変わっていないかを確かめます。エスケープの規則は版で変わることがあり（1.98〜1.100 で変わった）、文字列を Debug で比べるスナップショットが壊れるためです。
5. 新しい clippy の指摘を直し、`scripts/check-rust.sh` を通します。
