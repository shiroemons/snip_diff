#!/usr/bin/env bash
# 更新の連鎖の試験のログを、成果物の置き場（UPDATE_CHAIN_OUT）に集める。成功でも失敗でも呼ぶ。
#
# 使い方: scripts/update-chain/collect-logs.sh
# 集めるもの: Squirrel（ShipIt）のログ、Sparkle と SnipDiff の統合ログ、Electron 版のログ、クラッシュの記録、
# 試験の後の UserDefaults と Application Support の一覧、最後の画面。
set -uo pipefail

# shellcheck source=scripts/update-chain/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

screenshot "final"
cp "$HOME/Library/Caches/com.snipdiff.app.ShipIt/"*.log "$UPDATE_CHAIN_OUT/" 2>/dev/null
cp -R "$HOME/Library/Logs/SnipDiff" "$UPDATE_CHAIN_OUT/electron-logs" 2>/dev/null
mkdir -p "$UPDATE_CHAIN_OUT/crash"
cp "$HOME/Library/Logs/DiagnosticReports/"SnipDiff* "$UPDATE_CHAIN_OUT/crash/" 2>/dev/null
# Rust 版はログを標準エラーに出すが、Squirrel と Sparkle が起動したプロセスの標準エラーは残らない。
# Sparkle とインストーラーの統合ログで、更新の流れを追う。
log show --last 2h --style compact \
    --predicate 'subsystem BEGINSWITH "org.sparkle-project" OR process CONTAINS "SnipDiff" OR process == "Autoupdate" OR process == "Updater" OR process == "ShipIt"' \
    >"$UPDATE_CHAIN_OUT/unified.log" 2>&1
defaults read com.snipdiff.app >"$UPDATE_CHAIN_OUT/defaults.txt" 2>&1
ls -la "$HOME/Library/Application Support/SnipDiff" >"$UPDATE_CHAIN_OUT/application-support.txt" 2>&1
echo "今の版: $(installed_version)" >"$UPDATE_CHAIN_OUT/installed-version.txt"
exit 0
