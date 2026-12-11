#!/bin/bash
# 正しさを確かめる台本（合否の行 <台本>_SCENARIO を出すもの）を、透明なウィンドウのモードで順に回す。
# 1 つが落ちても最後まで回し、落ちた台本の一覧を出してから 0 以外で終わる。
#
# 使い方: scripts/bench/scenarios.sh [実行ファイル]
#   実行ファイルは feature e2e-driver 入りの release ビルド。省略するとビルドして target/release/SnipDiff を使う。
#   SCENARIOS に名前を空白区切りで渡すと、その台本だけを回す（例: SCENARIOS="chrome status"）。名前は
#   下の all の一覧にあるもの。settings-preset は設定ファイルのある置き場の settings、welcome は 4 つの場面。
#   変更に関わる台本だけを回し、アプリの起動を必要な分にとどめるため。
#   台本ごとに $TMPDIR の下の新しい置き場を使う。台本のビルドは置き場だけを読み書きし、利用者の設定・
#   Application Support・Caches・UserDefaults には触らない。置き場とログは、終わった後も残す。
#   画面は奪わないが、台本ごとにアプリが起動し、Dock にアイコンが出る。終わった後に残ったアプリがあれば止め、
#   失敗として数える。
set -u

repo=$(cd "$(dirname "$0")/../.." && pwd)
all="chrome commands view fold overview edit unicode controls menus panel compact remap restyle crlf ime"
all="$all settings status reset settings-preset welcome"
selected=${SCENARIOS:-$all}
for name in $selected; do
  case " $all " in
    *" $name "*) ;;
    *)
      echo "知らない台本: ${name}（回せるのは: ${all}）" >&2
      exit 2
      ;;
  esac
done

if [ $# -ge 1 ]; then
  exe=$1
else
  (cd "$repo" && cargo build --locked --release --features e2e-driver -p snipdiff-mac) || exit 1
  exe=$repo/target/release/SnipDiff
fi
data=$repo/scripts/bench/data
work=$(mktemp -d "${TMPDIR:-/tmp}/snipdiff-scenarios.XXXXXX")
app_exe=$("$repo/scripts/bench/e2e-app.sh" "$exe") || exit 1
# 1 つの台本の上限（秒）。いちばん長い台本でも 1 分ほどで終わる。SCENARIO_LIMIT で変えられる。
limit=${SCENARIO_LIMIT:-180}
failed=()
# shellcheck source=scripts/bench/e2e-lib.sh
. "$repo/scripts/bench/e2e-lib.sh"

# run <名前> <台本> <置き場> [環境変数=値 ...]
run() {
  local name=$1 scenario=$2 dir=$3 rc=0
  shift 3
  local log=$work/$name.log
  local key
  key=$(printf '%s' "$scenario" | tr '[:lower:]-' '[:upper:]_')_SCENARIO
  run_limited "$limit" env SNIPDIFF_E2E_HIDDEN=1 SNIPDIFF_E2E="$scenario" SNIPDIFF_E2E_CONFIG_DIR="$dir" \
    SNIPDIFF_BENCH_LEFT="$data/gaps-left.txt" SNIPDIFF_BENCH_RIGHT="$data/gaps-right.txt" \
    "$@" "$app_exe" > "$log" 2>&1 || rc=$?
  if grep -qx "$key=1.0" "$log"; then
    echo "合格: $name"
  else
    echo "失敗: ${name}（終了コード ${rc}。ログ: ${log}）"
    # 落ちた確かめの行（値が 0 のもの）と、理由の行を出す
    grep -E '^[A-Z0-9_]+=0\.0$|^[A-Z0-9_]+: ' "$log" | grep -vE '_(MS|COUNT)=' | head -10
    failed+=("$name")
  fi
}

for name in $selected; do
  dir=$work/config-$name
  mkdir -p "$dir"
  case "$name" in
    settings-preset)
      # 設定ファイルがある置き場でも回す。アプリが知らないキー（extra）を書き戻しで落とさないことも確かめる。
      printf '%s' '{"theme": "dark", "defaultOptions": {"fontSize": 20, "viewMode": "unified", "renderWhitespace": "none"}, "defaultLanguage": "javascript", "defaultEOL": "CRLF", "extra": "keep"}' \
        > "$dir/config.json"
      run settings-preset settings "$dir"
      if ! grep -q '"extra": "keep"' "$dir/config.json"; then
        echo "失敗: settings-preset（知らないキー extra が設定ファイルから消えた）"
        failed+=("settings-preset の知らないキー")
      fi
      ;;
    welcome)
      # Electron 版から更新した起動は、同じ置き場で起動を重ねるので、専用のスクリプトで回す。
      echo "== welcome（4 つの場面）"
      if ! SCENARIO_LIMIT=$limit "$repo/scripts/bench/welcome.sh" "$exe"; then
        failed+=("welcome")
      fi
      ;;
    *)
      run "$name" "$name" "$dir"
      ;;
  esac
done

# 台本は自分で終了する。残っていたら止め、終わり方の不具合として数える。
left=$(pgrep -f -x -- "$app_exe" || true)
if [ -n "$left" ]; then
  echo "失敗: 終わった後もアプリが残っていたので止めた（pid: ${left//$'\n'/ }）"
  # shellcheck disable=SC2086
  kill $left 2>/dev/null
  failed+=("残ったアプリ")
fi

echo "置き場とログ: $work"
if [ ${#failed[@]} -ne 0 ]; then
  echo "落ちた台本: ${#failed[@]} 件" >&2
  printf '  %s\n' "${failed[@]}" >&2
  exit 1
fi
echo "すべての台本が合格した"
