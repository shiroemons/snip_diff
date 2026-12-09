#!/bin/bash
# 計測の入力データ（scripts/bench/data/）を作り直す。生成物なので Git の管理対象にしない。
# 使い方: scripts/bench/gen-data.sh
#   REACT_DOM_CLIENT  real20k.js の元にする react-dom-client.development.js のパス（省略時は node_modules から探す）
#   TYPESCRIPT_JS     other20k.js の元にする typescript.js のパス（省略時は node_modules から探す）
#   BLUEBIRD_MIN      long-minified.js の元にする bluebird.min.js のパス（省略時は node_modules から探す）
#
# 作るもの（すべて改行は LF。left20k.txt・right20k.txt・replaced20k.txt は最後の行に改行を付けない）:
#   left20k.txt   "Line N: Original content for testing large file handling" を N=1〜20000 で並べたもの
#   right20k.txt  同じだが、N が 1, 101, 201, ... （100 行ごと）の行だけ "Modified" に変わる
#   replaced20k.txt  "Row N: Replaced text for the full replacement benchmark case" を N=1〜20000 で並べたもの
#                 （left20k.txt と全行が異なる全面置換。Electron 版の Playwright の計測と同じ文）
#   real20k.js    react-dom-client.development.js の先頭 20000 行（実コードの 2 万行。ReactDOM のバージョンに依存する）
#   real20k-edited.js  real20k.js と同じだが、1, 101, 201, ... 行目（100 行ごと）の末尾に " // edited" を足したもの
#                 （1% の行を変えた右側。ハイライトで左の結果を借りられる量を測る）
#   other20k.js   typescript.js の先頭 20000 行（real20k.js と共通の行がほとんどない実コード。全面置換の計測用）
#   gaps-left.txt   left20k.txt と同じだが、N を 5 で割った余りが 2 の行は日本語、4 の行は韓国語
#   gaps-right.txt  gaps-left.txt の日本語の行の前に 2 行、韓国語の行の前に 1 行を足したもの（32000 行）
#                   （左の差分ペインで、5 行ごとに 3 段のすき間ができ、その直後に等幅フォントにない
#                     文字の行が来る。末尾へ飛んだときの左右の行揃えを確かめる。すき間がまばらだと、
#                     非連続レイアウトの推定の高さのずれが小さく、行揃えの不具合が出ない）
#   long-*.js     ハイライトと描画の最悪の場合を測る、1 行が 1 万文字（UTF-16）以下の病的な行。同じ行を 10 行並べる
#                 （long-deep-*.js は 100 行）。ハイライトの上限（1 行 10,000 文字）を超えないようにしてある
#     long-paren.js         ( を 5,000 個、) を 5,000 個
#     long-bracket.js       x=[[[...]]]（各 4,999 個）
#     long-escapes.js       s="\"\"...";（エスケープの続く文字列）
#     long-unterminated.js  s='aaa...（閉じない文字列）
#     long-cjk.js           s='あああ...（閉じない日本語の文字列）
#     long-comment.js       /*a */ b /* a */ b ...（ブロックコメントの開閉と空白が続く）
#     long-slashes.js       x=1/2/1/2...（割り算と正規表現の区別が続く。1 文字ごとに色が変わる）
#     long-tokens.js        a+b+a+b...（短い識別子と演算子が続く）
#     long-regex.js         x=/(?:a|[b-c]\d)+.../（長い正規表現リテラル）
#     long-minified.js      bluebird.min.js（ミニファイされた実物）を 1 万文字ずつに切ったもの
#     long-deep-object.js   x={a:{a:{a:...（閉じない入れ子。行をまたいで深くなる）
#     long-deep-template.js `${`${`${...（閉じないテンプレートの入れ子）
#     long-deep-bracket.js  x=[[[...（閉じない配列の入れ子）
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
data="$here/data"
mkdir -p "$data"

# node_modules は作業ツリーにないことがあるため、メインのチェックアウト（共通の .git の親）も探す
repo=$(git -C "$here" rev-parse --show-toplevel)
main=$(dirname "$(git -C "$here" rev-parse --path-format=absolute --git-common-dir)")

# $1: node_modules からの相対パス, $2: 指定があればそのパス, $3: 見つからないときに案内する環境変数
find_module() {
  if [ -n "$2" ]; then
    cand=$2
  else
    cand=
    for root in "$repo" "$main"; do
      if [ -f "$root/node_modules/$1" ]; then
        cand="$root/node_modules/$1"
        break
      fi
    done
  fi
  if [ -z "$cand" ] || [ ! -f "$cand" ]; then
    echo "$(basename "$1") が見つからない。npm ci を実行するか $3 で指定する" >&2
    exit 1
  fi
  echo "$cand"
}

react_dom_client=$(find_module react-dom/cjs/react-dom-client.development.js "${REACT_DOM_CLIENT:-}" REACT_DOM_CLIENT)
typescript_js=$(find_module typescript/lib/typescript.js "${TYPESCRIPT_JS:-}" TYPESCRIPT_JS)
bluebird_min=$(find_module bluebird/js/browser/bluebird.min.js "${BLUEBIRD_MIN:-}" BLUEBIRD_MIN)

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

# $1 を $2 回つなげる。awk の -v は \ を解釈するので、中身は環境変数で渡す
repeat() {
  PIECE="$1" COUNT="$2" awk 'BEGIN { s = ""; for (i = 0; i < ENVIRON["COUNT"]; i++) s = s ENVIRON["PIECE"]; printf "%s", s }'
}

# $1 の行を $2 行並べる
repeat_line() {
  LINE="$1" COUNT="$2" awk 'BEGIN { for (i = 0; i < ENVIRON["COUNT"]; i++) print ENVIRON["LINE"] }'
}

gen_long_lines() {
  repeat_line "$(repeat '(' 5000)$(repeat ')' 5000)" 10 > "$data/long-paren.js"
  repeat_line "x=$(repeat '[' 4999)$(repeat ']' 4999)" 10 > "$data/long-bracket.js"
  repeat_line "s=\"$(repeat '\"' 4997)\";" 10 > "$data/long-escapes.js"
  repeat_line "s='$(repeat 'a' 9997)" 10 > "$data/long-unterminated.js"
  repeat_line "s='$(repeat 'あ' 9997)" 10 > "$data/long-cjk.js"
  repeat_line "/*$(repeat 'a */ b /* ' 999)c" 10 > "$data/long-comment.js"
  repeat_line "x=$(repeat '1/2/' 2499)1;" 10 > "$data/long-slashes.js"
  repeat_line "$(repeat 'a+b+' 2499)a+b;" 10 > "$data/long-tokens.js"
  repeat_line "x=/$(repeat '(?:a|[b-c]\d)+' 714)/" 10 > "$data/long-regex.js"
  # 足りなければ同じ中身を繰り返してから、1 万バイトずつに切る（bluebird.min.js は ASCII だけ）
  tr -d '\n' < "$bluebird_min" | awk '{ s = $0; while (length(s) < 100000) s = s $0; for (i = 0; i < 10; i++) print substr(s, 1 + i * 10000, 10000) }' > "$data/long-minified.js"
  repeat_line "x=$(repeat '{a:' 3332)0" 100 > "$data/long-deep-object.js"
  repeat_line "$(repeat '`${' 3333)x" 100 > "$data/long-deep-template.js"
  repeat_line "x=$(repeat '[' 9998)" 100 > "$data/long-deep-bracket.js"
}

gen_lines 20000 "" > "$data/left20k.txt"
gen_lines 20000 "Modified" > "$data/right20k.txt"
awk 'BEGIN { for (i = 1; i <= 20000; i++) { if (i > 1) printf "\n"; printf "Row %d: Replaced text for the full replacement benchmark case", i } }' > "$data/replaced20k.txt"
head -n 20000 "$react_dom_client" > "$data/real20k.js"
awk '{ print (NR % 100 == 1) ? $0 " // edited" : $0 }' "$data/real20k.js" > "$data/real20k-edited.js"
head -n 20000 "$typescript_js" > "$data/other20k.js"
gen_gap_lines 20000 0 > "$data/gaps-left.txt"
gen_gap_lines 20000 1 > "$data/gaps-right.txt"
gen_long_lines

wc -lc "$data/left20k.txt" "$data/right20k.txt" "$data/replaced20k.txt" "$data/real20k.js" "$data/real20k-edited.js" \
  "$data/other20k.js" "$data/gaps-left.txt" "$data/gaps-right.txt" "$data"/long-*.js
