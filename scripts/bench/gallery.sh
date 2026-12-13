#!/bin/bash
# 手動確認（docs/rust-migration/manual-checks.md）の見た目の項目を、前面の実際の画面で撮る。
#
# 使い方: scripts/bench/gallery.sh <出力ディレクトリ> [実行ファイル]
#   実行ファイルは feature e2e-driver 入りの release ビルド。省略するとビルドして target/release/SnipDiff を使う。
#
# 台本 gallery（crates/snipdiff-mac/src/e2e/gallery.rs）が画面を 1 つずつ開き、ライトとダークで
# GALLERY_STATE=<場面>-<外観> <矩形>;… を出す。このスクリプトは矩形ごとに screencapture -R で撮り、
# 撮り終えたら ack を置いて次へ進ませる。画像は <出力ディレクトリ>/<場面>-<外観>[-<番号>].png。
# 番号は、メインのウィンドウのほかに見えているウィンドウ（設定ウィンドウ・パネル・確認のダイアログ）が
# あるときに付く。
#
# 2 回起動する。1 回目は 2 万行の JavaScript の比較を読み込み、表示の切り替え・Unicode・大きな貼り付けの
# 確認・アプリについて・変更点・設定ウィンドウ・確認のシートを撮る。2 回目は Electron 版の残りを置いた
# 置き場で起動し、案内のシートを撮る。
#
# 前提:
#   - 撮る間、アプリのウィンドウが前面に出る。Mac から離れているときに回す（計測の前面のモードと同じ）。
#   - 主ディスプレイには、フルスクリーンでない通常の操作スペースを表示しておく。
#   - 端末（このスクリプトを動かすアプリ）に、画面収録の許可が要る。
#   - 置き場は $TMPDIR の下に作る。利用者の設定・クリップボードには触らない。
set -u

repo=$(cd "$(dirname "$0")/../.." && pwd)
data=$repo/scripts/bench/data
out=${1:?使い方: scripts/bench/gallery.sh <出力ディレクトリ> [実行ファイル]}
mkdir -p "$out"
out=$(cd "$out" && pwd)

if ioreg -n Root -d1 -a 2>/dev/null | grep -A1 '<key>CGSSessionScreenIsLocked</key>' | grep -q '<true/>'; then
  echo "画面がロックされている。ロックを外してから回す" >&2
  exit 4
fi

if [ $# -ge 2 ]; then
  exe=$2
else
  (cd "$repo" && cargo build --locked --release --features e2e-driver -p snipdiff-mac) || exit 1
  exe=$repo/target/release/SnipDiff
fi
inner=$("$repo/scripts/bench/e2e-app.sh" "$exe" SnipDiffGallery) || exit 1
app=${inner%/Contents/MacOS/SnipDiff}

# 撮っている間に画面が暗くなったりロックされたりしないようにする。
caffeinate -dimsu &
keep_awake=$!
trap 'kill "$keep_awake" 2>/dev/null; pkill -f -- "$inner" 2>/dev/null' EXIT

# $1: 回の名前、残り: アプリに渡す環境変数（NAME=値）
run_gallery() {
  local name=$1; shift
  local work log envs=() kv seen=0 line state rects i count rect file deadline
  work=$(mktemp -d "${TMPDIR:-/tmp}/snipdiff-gallery-$name.XXXXXX")
  log=$work/app.log
  mkdir -p "$work/config"
  for kv in "$@" "SNIPDIFF_E2E=gallery" "SNIPDIFF_GALLERY_DIR=$work" "SNIPDIFF_E2E_CONFIG_DIR=$work/config"; do
    envs+=(--env "$kv")
  done
  if [ "$name" = welcome ]; then
    # shellcheck source=scripts/bench/e2e-lib.sh
    . "$repo/scripts/bench/e2e-lib.sh"
    plant_user_files "$work/config"
    plant_leftovers "$work/config"
    printf 'a\n' > "$work/left.txt"
    printf 'b\n' > "$work/right.txt"
    envs+=(--env SNIPDIFF_GALLERY=welcome --env "SNIPDIFF_BENCH_LEFT=$work/left.txt" --env "SNIPDIFF_BENCH_RIGHT=$work/right.txt")
  else
    printf '%s' '{"defaultLanguage": "javascript"}' > "$work/config/config.json"
    envs+=(--env SNIPDIFF_LANGUAGE=javascript --env "SNIPDIFF_BENCH_LEFT=$data/real20k.js" --env "SNIPDIFF_BENCH_RIGHT=$data/real20k-edited.js")
  fi
  : > "$log"
  open -n "${envs[@]}" --stdout "$log" --stderr "$work/app.err" "$app" || return 1
  deadline=$((SECONDS + 600))
  while [ "$SECONDS" -lt "$deadline" ]; do
    count=$(wc -l < "$log" | tr -d ' ')
    while [ "$seen" -lt "$count" ]; do
      seen=$((seen + 1))
      line=$(sed -n "${seen}p" "$log")
      case "$line" in
        GALLERY_DONE=*)
          echo "$name: 撮り終えた"
          return 0
          ;;
        GALLERY_STATE=*)
          line=${line#GALLERY_STATE=}
          state=${line%% *}
          rects=${line#* }
          i=0
          IFS=';' read -r -a parts <<< "$rects"
          for rect in "${parts[@]}"; do
            i=$((i + 1))
            if [ "${#parts[@]}" -gt 1 ]; then file=$out/$state-$i.png; else file=$out/$state.png; fi
            screencapture -x -R"$rect" "$file" || echo "$name: 撮れなかった: $state $rect" >&2
          done
          echo "$name: ${state}（${#parts[@]} 枚）"
          : > "$work/ack"
          ;;
      esac
    done
    pgrep -f -- "$inner" > /dev/null || { echo "$name: アプリが終わった（GALLERY_DONE なし）。ログ: $work" >&2; return 1; }
    sleep 0.2
  done
  echo "$name: 時間切れ。ログ: $work" >&2
  return 1
}

status=0
run_gallery main || status=$?
pkill -f -- "$inner" 2>/dev/null
sleep 1
run_gallery welcome || status=$?
echo "画像: $out"
exit "$status"
