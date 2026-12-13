#!/usr/bin/env bash
# Rust のコードの整形・lint・テスト・ドキュメント・依存の禁止を、CI と同じ条件でまとめて検査する
# （docs/rust-style.md の「検査」）。
#
# 使い方: scripts/check-rust.sh
# 前提: cargo-deny（`cargo install --locked cargo-deny`）
# 途中で失敗しても最後まで走らせ、失敗した検査の一覧を出してから 0 以外で終わる
# （1 回の実行で、整形・lint・テストの失敗をまとめて見られるように）。
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

# rustc・clippy・cargo 自身の lint（未使用の依存など）の警告を、すべて失敗にする。
# clippy に `-D warnings` を渡す方法は、cargo の lint には効かない。
export CARGO_BUILD_WARNINGS=deny
# 壊れた doc のリンクなど、rustdoc の lint は cargo doc でしか出ない。
export RUSTDOCFLAGS="-D warnings"

failed=()

run() {
    echo "==> $*"
    local status=0
    "$@" || status=$?
    if [[ $status -ne 0 ]]; then
        failed+=("$*")
    fi
}

run cargo fmt --all --check

# 製品の構成（feature なし）と、計測の台本（e2e-driver）を入れた構成の両方を検査する。
# feature の有無で使われるコードが変わり、dead_code などの結果が変わるため。
# --locked: Cargo.lock が古いまま、解き直した依存で検査が通ってしまわないように。
run cargo clippy --locked --workspace --all-targets
run cargo clippy --locked --workspace --all-targets --all-features

run cargo test --locked --workspace
run cargo test --locked --workspace --all-features

run cargo doc --locked --workspace --no-deps --document-private-items

# 依存の検査（deny.toml）。脆弱性の告知・ライセンス・禁止した依存（similar など）・取得元を、どの feature の
# 組み合わせでも調べる。advisories は RustSec の告知のデータベースを取得するので、ネットワークが要る。
run cargo deny --locked check advisories licenses bans sources

# 旧テストの対応表が、凍結した旧テスト名の一覧と食い違っていないか（設計書 15 章）。切り替えのリリースで外す。
run scripts/check-migration-map.sh

if [[ ${#failed[@]} -ne 0 ]]; then
    echo "失敗した検査: ${#failed[@]} 件" >&2
    printf '  %s\n' "${failed[@]}" >&2
    exit 1
fi
echo "すべての検査が通った"
