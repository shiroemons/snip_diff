#!/usr/bin/env bash
# 切り替えの前に本番の appcast を確かめる手順の予行（計画書の段階 0 と段階 4）。最新のリリースは Electron 版の
# ままで、その資産の appcast.xml がプレリリースのベータを指す形を、検証用リポジトリで試す。
#
# 使い方:
#   scripts/update-chain/beta-feed.sh electron <v2026.10.1 のチェックアウト先>
#     Electron 版の更新の確認が「更新なし」で終わる（appcast.xml とプレリリースを見ない）ことを確かめる
#   scripts/update-chain/beta-feed.sh rust
#     DMG から入れたのと同じ状態の Rust 版の 1 つ目が、その appcast.xml で 2 つ目（プレリリース）に上がる
#     ことを確かめる
# 前提: releases.sh prerelease <2 つ目> と releases.sh publish-electron <チェックアウト先> <2 つ目> を済ませてある。
set -euo pipefail

# 画面は更新の連鎖のものと分けて残す。
export UPDATE_CHAIN_OUT="${UPDATE_CHAIN_OUT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/target/chain/report}/beta-feed"
# shellcheck source=scripts/update-chain/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

case "${1:-}" in
    electron)
        src="${2:?v${ELECTRON_LAST_VERSION} のチェックアウト先を渡す}"
        zip="$src/release/SnipDiff-${ELECTRON_LAST_VERSION}-universal-mac.zip"
        [[ -f "$zip" ]] || fail "検証用の Electron 版がない: $zip"
        reset_installed_state
        ditto -x -k "$zip" /Applications
        [[ "$(installed_version)" == "$ELECTRON_LAST_VERSION" ]] || fail "Electron 版を /Applications に置けなかった"
        # @playwright/test をチェックアウトの node_modules から読むため、チェックアウトの中に写して動かす。
        cp "$UPDATE_CHAIN_ROOT/scripts/update-chain/electron-no-update.mjs" "$src/update-chain-electron-no-update.mjs"
        electron_no_update() {
            (cd "$src" && UPDATE_CHAIN_OUT="$UPDATE_CHAIN_OUT" ELECTRON_LAST_VERSION="$ELECTRON_LAST_VERSION" \
                node update-chain-electron-no-update.mjs)
        }
        retry_on_stale_latest "Electron 版の更新の確認が「更新なし」で終わらなかった" electron_no_update
        [[ "$(installed_version)" == "$ELECTRON_LAST_VERSION" ]] || fail "Electron 版が置き換わった（今: $(installed_version)）"
        ;;
    rust)
        zip="$UPDATE_CHAIN_ROOT/target/chain/$RUST_V1/SnipDiff-$RUST_V1-universal-mac.zip"
        [[ -f "$zip" ]] || fail "Rust 版の 1 つ目がない: $zip"
        # Electron 版の残りも消すので、移行ではない起動になる。案内のシートは出ず、Sparkle は最初のフレームの
        # 後に始まる。
        reset_installed_state
        ditto -x -k "$zip" /Applications
        open "$INSTALLED_APP"
        wait_installed "$RUST_V1" 60
        wait_defaults MigrationFromElectron 0 60
        "$UPDATE_CHAIN_ROOT/scripts/update-chain/sparkle-update.sh" --no-welcome
        ;;
    *)
        echo "使い方: $0 electron <チェックアウト先> | rust" >&2
        exit 2
        ;;
esac
