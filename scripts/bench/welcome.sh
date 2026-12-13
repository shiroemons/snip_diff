#!/bin/bash
# 台本 welcome（Electron 版から更新した起動の後始末と案内のシート）を、5 つの場面で回す。
#
# 1 回の起動では 1 つの場面しか見られないので、同じ置き場で起動を重ねる。
#   first     Electron 版の残りを置いた最初の起動。案内のシートを出し、「変更点を見る」で閉じる
#   second    first に続く起動。案内は出さず、Caches の残りも消す
#   new       Electron 版の残りのない置き場（新しい利用者）。Caches に同じ名前があっても消さない
#   deferral  Electron 版の残りを置いた最初の起動。シートを開いたまま、Sparkle を遅らせる上限を過ぎる
#   relaunch  Electron 版の残りを置いた最初の起動。シートを開いたまま、Sparkle の再起動の直前の知らせを
#             受け、シートを閉じて、終了の Apple Event で終わる
#
# どの場面も、台本の合格に加えて、時間の上限の前に終了コード 0 で終わることを求める。
#
# 使い方: scripts/bench/welcome.sh [実行ファイル]
#   実行ファイルは feature e2e-driver 入りの release ビルド（省略時は target/release/SnipDiff）。
#   置き場は $TMPDIR の下に作り、終わった後も残す（ログもそこに置く）。台本のビルドは置き場だけを
#   読み書きし、利用者の Application Support・Caches・UserDefaults には触らない。
#   透明なウィンドウのモードで回すので、画面は奪わない。
set -u

repo=$(cd "$(dirname "$0")/../.." && pwd)
exe=${1:-$repo/target/release/SnipDiff}
data=$repo/scripts/bench/data
work=$(mktemp -d "${TMPDIR:-/tmp}/snipdiff-welcome.XXXXXX")
# Dock に製品と同じアイコンを出すため、.app に包んで起動する。
exe=$("$repo/scripts/bench/e2e-app.sh" "$exe") || exit 1
failed=0
# shellcheck source=scripts/bench/e2e-lib.sh
. "$repo/scripts/bench/e2e-lib.sh"

run() {
  local name=$1 expect=$2 dir=$3 rc=0 result
  shift 3
  run_limited "${SCENARIO_LIMIT:-180}" env SNIPDIFF_E2E_HIDDEN=1 SNIPDIFF_E2E=welcome SNIPDIFF_WELCOME_EXPECT="$expect" \
    SNIPDIFF_E2E_CONFIG_DIR="$dir" \
    SNIPDIFF_BENCH_LEFT="$data/gaps-left.txt" SNIPDIFF_BENCH_RIGHT="$data/gaps-right.txt" \
    "$@" "$exe" > "$work/$name.log" 2>&1 || rc=$?
  result=$(grep '^WELCOME_SCENARIO=' "$work/$name.log" || true)
  echo "$name: exit=$rc ${result:-WELCOME_SCENARIO なし}"
  grep -E '^WELCOME_[A-Z_]+=0\.0$|^WELCOME_[A-Z_]+: ' "$work/$name.log" || true
  [ "$result" = "WELCOME_SCENARIO=1.0" ] || failed=1
  [ "$rc" -eq 0 ] || failed=1
}

migrated=$work/migrated
plant_user_files "$migrated"
plant_leftovers "$migrated"
run first first "$migrated"
run second second "$migrated"

fresh=$work/fresh
plant_user_files "$fresh"
plant_caches "$fresh"
run new new "$fresh"

deferred=$work/deferred
plant_user_files "$deferred"
plant_leftovers "$deferred"
run deferral deferral "$deferred" SNIPDIFF_E2E_UPDATER_DEFERRAL_MS=3000

relaunching=$work/relaunching
plant_user_files "$relaunching"
plant_leftovers "$relaunching"
run relaunch relaunch "$relaunching"

echo "置き場とログ: $work"
exit "$failed"
