#!/bin/bash
# 計測の入力データ（scripts/bench/data/）を作り直す。生成物なので Git の管理対象にしない。
# 使い方: scripts/bench/gen-data.sh
#   REACT_DOM_CLIENT  real20k.js の元にする react-dom-client.development.js のパス（省略時は node_modules から探す）
#
# 作るもの（すべて改行は LF。left20k.txt と right20k.txt は最後の行に改行を付けない）:
#   left20k.txt   "Line N: Original content for testing large file handling" を N=1〜20000 で並べたもの
#   right20k.txt  同じだが、N が 1, 101, 201, ... （100 行ごと）の行だけ "Modified" に変わる
#   real20k.js    react-dom-client.development.js の先頭 20000 行（実コードの 2 万行。ReactDOM のバージョンに依存する）
#   gaps-left.txt   left20k.txt と同じだが、N を 5 で割った余りが 2 の行は日本語、4 の行は韓国語
#   gaps-right.txt  gaps-left.txt の日本語の行の前に 2 行、韓国語の行の前に 1 行を足したもの（32000 行）
#                   （左の差分ペインで、5 行ごとに 3 段のすき間ができ、その直後に等幅フォントにない
#                     文字の行が来る。末尾へ飛んだときの左右の行揃えを確かめる。すき間がまばらだと、
#                     非連続レイアウトの推定の高さのずれが小さく、行揃えの不具合が出ない）
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
data="$here/data"
mkdir -p "$data"

# node_modules は作業ツリーにないことがあるため、メインのチェックアウト（共通の .git の親）も探す
repo=$(git -C "$here" rev-parse --show-toplevel)
main=$(dirname "$(git -C "$here" rev-parse --path-format=absolute --git-common-dir)")

react_dom_client=${REACT_DOM_CLIENT:-}
if [ -z "$react_dom_client" ]; then
  for root in "$repo" "$main"; do
    cand="$root/node_modules/react-dom/cjs/react-dom-client.development.js"
    if [ -f "$cand" ]; then
      react_dom_client=$cand
      break
    fi
  done
fi
if [ -z "$react_dom_client" ] || [ ! -f "$react_dom_client" ]; then
  echo "react-dom-client.development.js が見つからない。npm ci を実行するか REACT_DOM_CLIENT で指定する" >&2
  exit 1
fi

# $1: 行数, $2: 100 行ごとに差し替える語（空なら差し替えない）
gen_lines() {
  awk -v n="$1" -v changed="$2" '
    BEGIN {
      for (i = 1; i <= n; i++) {
        if (i > 1) printf "\n"
        word = (changed != "" && i % 100 == 1) ? changed : "Original"
        printf "Line %d: %s content for testing large file handling", i, word
      }
    }'
}

# $1: 行数, $2: 1 なら日本語と韓国語の行の前に足す行を入れる
gen_gap_lines() {
  awk -v n="$1" -v inserted="$2" '
    BEGIN {
      for (i = 1; i <= n; i++) {
        if (i > 1) printf "\n"
        if (i % 5 == 2) {
          if (inserted) printf "追加 %d-1\n追加 %d-2\n", i, i
          printf "日本語の行 %d: 設定を読み込む", i
        } else if (i % 5 == 4) {
          if (inserted) printf "추가 %d\n", i
          printf "한국어 줄 %d: 설정을 읽는다", i
        } else {
          printf "Line %d: Original content for testing large file handling", i
        }
      }
    }'
}

gen_lines 20000 "" > "$data/left20k.txt"
gen_lines 20000 "Modified" > "$data/right20k.txt"
head -n 20000 "$react_dom_client" > "$data/real20k.js"
gen_gap_lines 20000 0 > "$data/gaps-left.txt"
gen_gap_lines 20000 1 > "$data/gaps-right.txt"

wc -lc "$data/left20k.txt" "$data/right20k.txt" "$data/real20k.js" "$data/gaps-left.txt" "$data/gaps-right.txt"
