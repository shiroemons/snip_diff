# shellcheck shell=bash
# 台本のビルドを回すスクリプト（scenarios.sh・welcome.sh・manual-app.sh）が読み込む関数。

# run_limited <秒> <コマンド> [引数...]
# コマンドを動かし、上限の秒数を過ぎたら止める。コマンドの終了コードを返す。台本が終わらないとき
# （シートが残って終了の命令が効かないなど）も先へ進めるため。CI のランナーの macOS には timeout が
# ないので、自前で見張る。
run_limited() {
  local limit=$1
  shift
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

# 台本のビルドは、置き場（SNIPDIFF_E2E_CONFIG_DIR）を Application Support/SnipDiff、その下の Caches を
# ~/Library/Caches とみなす。次の関数は、その置き場に Electron 版の残りと利用者のファイルを置く。

# Electron 版の残り（一覧の一部）と、Electron 版の更新の残りを置く
plant_leftovers() {
  mkdir -p "$1/Cache" "$1/GPUCache"
  printf 'x' > "$1/Local State"
  printf 'x' > "$1/Cache/data_0"
  plant_caches "$1"
}

plant_caches() {
  mkdir -p "$1/Caches/snipdiff-updater" "$1/Caches/com.snipdiff.app.ShipIt"
}

# 後始末で消してはいけない、利用者のファイル
plant_user_files() {
  mkdir -p "$1"
  printf '{}' > "$1/config.json"
  printf 'keep' > "$1/keep.txt"
}
