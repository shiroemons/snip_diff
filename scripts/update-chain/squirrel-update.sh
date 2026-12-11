#!/usr/bin/env bash
# 検証用の Electron 版を /Applications に置き、electron-updater（Squirrel.Mac）で Rust 版の 1 つ目へ更新する
# （設計書 13 章）。
#
# 使い方: scripts/update-chain/squirrel-update.sh <v2026.10.1 のチェックアウト先>
# 前提: チェックアウト先で build.sh electron を済ませ、1 つ目を最新のリリースとして公開してある。
set -euo pipefail

# shellcheck source=scripts/update-chain/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

src="${1:?v${ELECTRON_LAST_VERSION} のチェックアウト先を渡す}"
zip="$src/release/SnipDiff-${ELECTRON_LAST_VERSION}-universal-mac.zip"
[[ -f "$zip" ]] || fail "検証用の Electron 版がない: $zip"

# 古いキャッシュや設定で偽の成功にならないよう、両方のアプリが使う場所を消してから始める（設計書 13 章）。
# ランナーは毎回まっさらだが、同じジョブの中で試験をやり直したときのために消す。
rm -rf "$INSTALLED_APP" \
    "$HOME/Library/Application Support/SnipDiff" \
    "$HOME/Library/Caches/snipdiff-updater" \
    "$HOME/Library/Caches/com.snipdiff.app.ShipIt"
defaults delete com.snipdiff.app >/dev/null 2>&1 || true

# DMG から直接起動すると App Translocation で Squirrel の置き換えが失敗するので、/Applications に置く。
ditto -x -k "$zip" /Applications
[[ "$(installed_version)" == "$ELECTRON_LAST_VERSION" ]] || fail "Electron 版を /Applications に置けなかった"

# @playwright/test をチェックアウトの node_modules から読むため、チェックアウトの中に写して動かす。
cp "$UPDATE_CHAIN_ROOT/scripts/update-chain/electron-update.mjs" "$src/update-chain-electron-update.mjs"
(cd "$src" && UPDATE_CHAIN_OUT="$UPDATE_CHAIN_OUT" node update-chain-electron-update.mjs) ||
    fail "Electron 版の更新の操作が終わらなかった"

# Squirrel の ShipIt が置き換え、Rust 版を起動する。
wait_installed "$RUST_V1" 300
# Rust 版は、Electron 版の残りから移行を判定して記録する（設計書 13 章）。
wait_defaults MigrationFromElectron 1 60
screenshot "squirrel-relaunched"
