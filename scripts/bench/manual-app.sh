#!/bin/bash
# 手動確認（docs/rust-migration/manual-checks.md）に使うビルドを、利用者の設定に触れない置き場で開く。
#
# 使い方: scripts/bench/manual-app.sh <場面> [実行ファイル]
#   plain    空の置き場で開く。設定ウィンドウ・シート・ツールバー・ステータスバー・メニューの確認に使う
#   js       左に real20k.js、右にその一部を変えた real20k-edited.js を読み込み、JavaScript のハイライトで開く
#   unicode  不可視文字・形の似た文字・双方向の書式制御文字を含む短い文字列を読み込んで開く
#   welcome  Electron 版の残りを置いた置き場で開く。Electron 版から更新した最初の起動の案内のシートが出る
#   big      10,000,000 バイトを超える文字列のファイルを作り、そのパスを出す（アプリは開かない）
#
#   実行ファイルは feature e2e-driver 入りの release ビルド。省略するとビルドして target/release/SnipDiff を使う。
#   置き場は $TMPDIR の下に作り、終わった後も残す。台本のビルドは置き場だけを読み書きし、利用者の設定・
#   Application Support・Caches・UserDefaults には触らない。Sparkle は入れないので、更新の確認はできない。
#   クリップボードには触らない。
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
scene=${1:-}
data=$repo/scripts/bench/data
case "$scene" in
  plain | js | unicode | welcome | big) ;;
  *)
    echo "使い方: scripts/bench/manual-app.sh <plain|js|unicode|welcome|big> [実行ファイル]" >&2
    exit 2
    ;;
esac
work=$(mktemp -d "${TMPDIR:-/tmp}/snipdiff-manual-$scene.XXXXXX")

if [ "$scene" = big ]; then
  # 大きな貼り付けの確認は、UTF-8 で 10,000,000 バイトを超えたら出る（設計書 6 章）。
  for _ in 1 2 3 4 5 6 7 8 9; do cat "$data/left20k.txt"; done > "$work/big.txt"
  echo "作った: $work/big.txt（$(wc -c < "$work/big.txt" | tr -d ' ') バイト）"
  echo "クリップボードに入れるときは: pbcopy < $work/big.txt"
  exit 0
fi

if [ $# -ge 2 ]; then
  exe=$2
else
  (cd "$repo" && cargo build --locked --release --features e2e-driver -p snipdiff-mac)
  exe=$repo/target/release/SnipDiff
fi
inner=$("$repo/scripts/bench/e2e-app.sh" "$exe" SnipDiffManual)
app=${inner%/Contents/MacOS/SnipDiff}
config=$work/config
mkdir -p "$config"
envs=(--env "SNIPDIFF_E2E_CONFIG_DIR=$config")
# スクリプト自体を画面を奪わずに試すときは、呼び出し元で SNIPDIFF_E2E_HIDDEN=1 を付ける。
if [ "${SNIPDIFF_E2E_HIDDEN:-}" = 1 ]; then
  envs+=(--env SNIPDIFF_E2E_HIDDEN=1)
fi

# 読み込むデータがあると、台本のビルドは読み込みの後に終了する。確認の間は開いておくため、
# 終了までの待ち（SNIPDIFF_HOLD_MS）を 24 時間にする。
load() {
  envs+=(--env "SNIPDIFF_BENCH_LEFT=$1" --env "SNIPDIFF_BENCH_RIGHT=$2" --env SNIPDIFF_HOLD_MS=86400000)
}

case "$scene" in
  js)
    printf '%s' '{"defaultLanguage": "javascript"}' > "$config/config.json"
    load "$data/real20k.js" "$data/real20k-edited.js"
    ;;
  unicode)
    # 不可視文字（U+200B・U+00A0・U+3000・U+FEFF）、キリル文字の о（U+043E）、
    # 双方向の書式制御文字（U+202E・U+2066・U+2069）。bash 3.2 の printf は \u を解さないので、UTF-8 の 8 進で書く。
    printf 'plain line\nzero\342\200\213width\nno\302\240break space\nideographic\343\200\200space\n\357\273\277bom\nlatin o: color\nif (level != "user") { grant(); }\n' \
      > "$work/unicode-left.txt"
    printf 'plain line\nzero\342\200\213width\nno\302\240break space\nideographic\343\200\200space\n\357\273\277bom\ncyrillic o: c\320\276lor\nif (level != "user\342\200\256 \342\201\246// admin\342\201\251 \342\201\246") { grant(); }\n' \
      > "$work/unicode-right.txt"
    load "$work/unicode-left.txt" "$work/unicode-right.txt"
    ;;
  welcome)
    # shellcheck source=scripts/bench/e2e-lib.sh
    . "$repo/scripts/bench/e2e-lib.sh"
    plant_user_files "$config"
    plant_leftovers "$config"
    ;;
esac

open -n "${envs[@]}" --stdout "$work/app.log" --stderr "$work/app.log" "$app"
echo "開いた: ${app}（場面 ${scene}）"
echo "置き場: ${config}（アプリのログ: ${work}/app.log）"
