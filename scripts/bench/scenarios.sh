#!/bin/bash
# 正しさを確かめる台本（合否の行 <台本>_SCENARIO を出すもの）を、透明なウィンドウのモードで順に回す。
# 1 つが落ちても最後まで回し、落ちた台本の一覧を出してから 0 以外で終わる。
#
# 使い方: scripts/bench/scenarios.sh [実行ファイル]
#   実行ファイルは feature e2e-driver 入りの release ビルド。省略するとビルドして target/release/SnipDiff を使う。
#   台本ごとに $TMPDIR の下の新しい置き場を使う。台本のビルドは置き場だけを読み書きし、利用者の設定・
#   Application Support・Caches・UserDefaults には触らない。置き場とログは、終わった後も残す。
#   画面は奪わないが、台本ごとにアプリが起動し、Dock にアイコンが出る。
set -u

repo=$(cd "$(dirname "$0")/../.." && pwd)
if [ $# -ge 1 ]; then
  exe=$1
else
  (cd "$repo" && cargo build --locked --release --features e2e-driver -p snipdiff-mac) || exit 1
  exe=$repo/target/release/SnipDiff
fi
data=$repo/scripts/bench/data
work=$(mktemp -d "${TMPDIR:-/tmp}/snipdiff-scenarios.XXXXXX")
app_exe=$("$repo/scripts/bench/e2e-app.sh" "$exe" "$work/SnipDiffE2E.app") || exit 1
# 1 つの台本の上限。いちばん長い台本でも 1 分ほどで終わる。
limit=180
failed=()

# 台本が終わらないとき（シートが残って終了の命令が効かないなど）も先へ進めるよう、上限の秒数で止める。
# CI のランナーの macOS には timeout がないので、自前で見張る。
run_limited() {
  "$@" &
  local pid=$! rc=0
  (
    for _ in $(seq "$limit"); do
      sleep 1
      kill -0 "$pid" 2>/dev/null || exit 0
    done
    echo "上限の ${limit} 秒を過ぎたので止める" >&2
    kill "$pid" 2>/dev/null
  ) &
  local watcher=$!
  wait "$pid" || rc=$?
  wait "$watcher" 2>/dev/null
  return "$rc"
}

# run <名前> <台本> <置き場> [環境変数=値 ...]
run() {
  local name=$1 scenario=$2 dir=$3 rc=0
  shift 3
  local log=$work/$name.log
  local key
  key=$(printf '%s' "$scenario" | tr '[:lower:]-' '[:upper:]_')_SCENARIO
  run_limited env SNIPDIFF_E2E_HIDDEN=1 SNIPDIFF_E2E="$scenario" SNIPDIFF_E2E_CONFIG_DIR="$dir" \
    SNIPDIFF_BENCH_LEFT="$data/gaps-left.txt" SNIPDIFF_BENCH_RIGHT="$data/gaps-right.txt" \
    "$@" "$app_exe" > "$log" 2>&1 || rc=$?
  if grep -qx "$key=1.0" "$log"; then
    echo "合格: $name"
  else
    echo "失敗: $name（終了コード $rc。ログ: $log）"
    # 落ちた確かめの行（値が 0 のもの）と、理由の行を出す
    grep -E '^[A-Z0-9_]+=0\.0$|^[A-Z0-9_]+: ' "$log" | grep -vE '_(MS|COUNT)=' | head -10
    failed+=("$name")
  fi
}

for scenario in chrome commands view fold overview edit unicode controls menus panel compact \
  remap restyle crlf ime settings status reset; do
  dir=$work/config-$scenario
  mkdir -p "$dir"
  run "$scenario" "$scenario" "$dir"
done

# 設定ファイルがある置き場でも回す。アプリが知らないキー（extra）を書き戻しで落とさないことも確かめる。
dir=$work/config-settings-preset
mkdir -p "$dir"
printf '%s' '{"theme": "dark", "defaultOptions": {"fontSize": 20, "viewMode": "unified", "renderWhitespace": "none"}, "defaultLanguage": "javascript", "defaultEOL": "CRLF", "extra": "keep"}' \
  > "$dir/config.json"
run settings-preset settings "$dir"
if ! grep -q '"extra": "keep"' "$dir/config.json"; then
  echo "失敗: settings-preset（知らないキー extra が設定ファイルから消えた）"
  failed+=("settings-preset の知らないキー")
fi

# Electron 版から更新した起動は、同じ置き場で起動を重ねるので、専用のスクリプトで回す。
echo "== welcome（4 つの場面）"
if ! "$repo/scripts/bench/welcome.sh" "$exe"; then
  failed+=("welcome")
fi

echo "置き場とログ: $work"
if [ ${#failed[@]} -ne 0 ]; then
  echo "落ちた台本: ${#failed[@]} 件" >&2
  printf '  %s\n' "${failed[@]}" >&2
  exit 1
fi
echo "すべての台本が合格した"
