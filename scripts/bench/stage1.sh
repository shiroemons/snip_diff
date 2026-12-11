#!/bin/bash
# 段階 1 の判定の計測（計画書の段階 1、設計書 16 章）。Rust 版と Electron 版を、同じ Mac・同じデータで測る。
# 2 つのモードがある。
#
# 前面のモード（既定）: 時間、操作の 10 秒後の footprint、描画用のメモリの内訳を測る。計測の間、アプリの
# ウィンドウが何度も前面に出る。計測中は Mac を操作しない（操作するとアプリが前面から外れ、その回のログは
# APP_ACTIVE=0 になる）。画面をロックするとアプリは前面に出られないので、ロックに気づいたら測り終えた
# ケースだけを集計して止まる（終了コード 4）。主ディスプレイには、フルスクリーンでない通常の操作スペースを
# 表示しておく（フルスクリーンのアプリを表示していると、ウィンドウが画面に出ず、そのケースは測り直しになる）。
# Rust 版は 1 組 12 分ほど、Electron 版は 1 組 9 分ほどかかる。
# Electron 版は絶対値の比較に使うだけで、組の間のぶれが数 % なので、既定では 1 組目だけ測る。
#
# 透明なウィンドウのモード（HIDDEN=1）: ピークのメモリを測る。Rust 版の台本を SNIPDIFF_E2E_HIDDEN=1 で
# 走らせるので、画面を奪わず、利用者が使っている間にも回せる。前面のウィンドウに乗る描画用のメモリ
# （owned unmapped (graphics)）がほとんどの回で乗らないので、アプリのデータの量に近い値で判定できる
# （設計書 16 章）。時間は前面より遅く出るので判定に使わない。
# Electron 版、起動とアイドルの計測（measure.sh）、.app の大きさは測らない。
#
# 外れたケース（ほかのプロセスの負荷が上がった、前面から外れた、透明なウィンドウに描画用のメモリが
# 乗った）は、そのケースだけを測り直す。各ケースはアプリを起動し直して測るので、ほかのケースと同じ回で
# ある必要はない。組を丸ごと測り直すと、30 ほどのケースのうち 1 つが外れただけで 20 分を捨てることになる。
#
# 使い方: ELECTRON_APP=<SnipDiff.app> scripts/bench/stage1.sh <出力ディレクトリ>
#         HIDDEN=1 scripts/bench/stage1.sh <出力ディレクトリ>
# 環境変数:
#   ELECTRON_APP    Electron 版の .app（README の「計測の実行」と同じ未署名の arm64 ビルド）。
#                   HIDDEN=1 か ELECTRON_ROUNDS=0 なら要らない
#   BENCH_USERDATA  Electron 版の --user-data-dir。省略時は scripts/bench/ud-electron
#   ROUNDS          組の数。省略時は 3
#   ELECTRON_ROUNDS Electron 版を測る組の数（1 組目から）。省略時は 1
#   HIDDEN          1 なら透明なウィンドウのモード
#   ONLY            測るケースの名前（空白区切り。paste、hl-top、electron-ops など）。省略時は全部
#   RUST_EXE        Rust 版の実行ファイル（feature e2e-driver 入りの release ビルド）。指定するとビルドせずに
#                   これを .app に包む。実装の前後を同じ条件で比べるときに、前の版の写しを渡す
#   SIZE            0 なら .app の大きさを測らない。配布と同じ組み立て（universal のビルド）を省くので、
#                   版を替えて何度も回すときに速い。省略時は 1
#   QUIET           ほかのプロセスの CPU 使用率（ps の %cpu）の合計の上限。省略時は 100（1 コア分）。
#                   各ケースの前に、これ以下になるまで待つ（最大 20 分）。ケースの後に超えていたら、そのケース
#                   だけを測り直す（1 ケースにつき最大 3 回。3 回とも外れたら、その組のそのケースは値なし）
# 前提: scripts/bench/gen-data.sh でデータを作り、winwatch をビルドしてあること（README）。
#
# Rust 版のメモリの指標:
#   FOOTPRINT_NOW_MIB  台本を終えた直後の footprint。前面では描画用のメモリが乗ったり外れたりするので、
#                      測る瞬間によって大きくぶれる
#   FOOTPRINT_MIB      前面のモードで、footprint の予算があるケース（hl-top・hl-end・hl-replace）だけ、
#                      台本を終えた 10 秒後に測る
#   IOSURFACE_MIB      FOOTPRINT_MIB と同じ時点の、テキストのビューの表示用のバッファー（vmmap の IOSurface の
#                      DIRTY）。量はデータではなくウィンドウの大きさで決まる（前面で 38.7 MiB）
#   FOOTPRINT_DATA_MIB FOOTPRINT_MIB から IOSURFACE_MIB を引いた値。footprint の予算はこの値で判定する
#                      （設計書 16 章）
#   PEAK_MIB           プロセスの生涯のピーク（phys_footprint_peak）。予算は透明なウィンドウのモードの値で判定する
#
# 出力（<出力ディレクトリ> の下）:
#   round<N>/<ケース>.log  各ケースの標準出力。Rust 版は NAME=値 の行、Electron 版は RESULT の行
#   round<N>/<ケース>.vmmap  Rust 版の最後に footprint を測った直後のメモリの内訳（vmmap -summary）。
#                  前面では、レイヤーが画面に出すための描画用のメモリ（owned unmapped (graphics) など）が
#                  footprint に乗るので、その分とアプリのデータの分を切り分けるために残す
#   round<N>/load.tsv  ケース・試行ごとの前後の負荷と、捨てた理由
#   round<N>/discarded-try<M>/  M 回目に外れたケースの出力
#   results.tsv    採用した値（組・ケース・指標・値）。同じ指標が 1 つのログに何回も出るもの
#                  （打鍵ごとの KEY_MS など）は、出た回数だけ行がある
#   discarded.tsv  外れて捨てた値（組の列は <組>-<試行>。ほかは同じ列）
#   summary.tsv    ケース・指標ごとの数・p50・p95・最小・最大（採用した値だけ。百分位数は最近接順位法）
#   size.tsv       .app の大きさ（KiB）
#
# Rust 版の .app は、計測の台本（feature e2e-driver）入りの release ビルドを、Sparkle を入れずに .app に
# 包んだもの。Electron 版も自動更新を切って測っているのでそろう。Sparkle の分のメモリは段階 0 の試験で測る。
# 大きさだけは、配布と同じ組み立て（scripts/build-app.sh。universal と Sparkle 入り）で測る。
set -u

here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
out=${1:?出力ディレクトリを指定する}
userdata=${BENCH_USERDATA:-$here/ud-electron}
rounds=${ROUNDS:-3}
hidden=${HIDDEN:-0}
only=${ONLY:-}
quiet=${QUIET:-100}
size=${SIZE:-1}
data=$here/data
if [ "$hidden" = 1 ]; then
  electron_rounds=0
else
  electron_rounds=${ELECTRON_ROUNDS:-1}
fi

for file in left20k.txt right20k.txt replaced20k.txt real20k.js real20k-edited.js other20k.js long-paren.js; do
  [ -f "$data/$file" ] || { echo "$data/$file がない。scripts/bench/gen-data.sh を実行する" >&2; exit 1; }
done
[ -x "$here/winwatch" ] || { echo "winwatch がない。README の手順でビルドする" >&2; exit 1; }
if [ "$electron_rounds" -gt 0 ]; then
  : "${ELECTRON_APP:?ELECTRON_APP に Electron 版の .app のパスを指定する}"
  [ -d "$ELECTRON_APP" ] || { echo "ELECTRON_APP が見つからない: $ELECTRON_APP" >&2; exit 1; }
fi

mkdir -p "$out"
out=$(cd "$out" && pwd)

# --- Rust 版の .app を作る ---
if [ -z "${RUST_EXE:-}" ]; then
  (cd "$repo" && cargo build --locked --release --features e2e-driver -p snipdiff-mac) || exit 1
  RUST_EXE=$repo/target/release/SnipDiff
fi
[ -x "$RUST_EXE" ] || { echo "RUST_EXE が実行できない: $RUST_EXE" >&2; exit 1; }
rust_app=$out/SnipDiffE2E.app
rust_exe=$rust_app/Contents/MacOS/SnipDiff
rm -rf "$rust_app"
mkdir -p "$rust_app/Contents/MacOS"
cp "$RUST_EXE" "$rust_exe"
cat > "$rust_app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>SnipDiff</string>
  <key>CFBundleIdentifier</key><string>dev.local.snipdiff-e2e-bench</string>
  <key>CFBundleName</key><string>SnipDiffE2E</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# --- .app の大きさ ---
if [ "$hidden" != 1 ] && [ "$size" = 1 ]; then
  printf 'app\tkib\n' > "$out/size.tsv"
  if (cd "$repo" && SNIPDIFF_OUT_DIR="$out/package" scripts/build-app.sh > "$out/package.log" 2>&1); then
    printf 'rust\t%s\n' "$(du -sk "$out/package/SnipDiff.app" | cut -f1)" >> "$out/size.tsv"
  else
    echo "配布と同じ組み立てに失敗した（$out/package.log）。Rust 版の大きさは測らない" >&2
  fi
  [ "$electron_rounds" -gt 0 ] && printf 'electron\t%s\n' "$(du -sk "$ELECTRON_APP" | cut -f1)" >> "$out/size.tsv"
fi

# --- 負荷の確かめ ---
others_cpu() {
  ps -A -o %cpu=,comm= | awk 'index($0, "SnipDiff") == 0 { s += $1 } END { printf "%.0f", s }'
}
wait_quiet() {
  for _ in $(seq 1 80); do
    [ "$(others_cpu)" -le "$quiet" ] && return 0
    sleep 15
  done
  return 1
}

# --- 1 ケースを走らせる ---
# footprint を測り、FOOTPRINT_NOW_MIB か FOOTPRINT_MIB（$2）の行を出す。$3 が 1 ならピーク（PEAK_MIB）も出す
footprint_rows() {
  footprint -f bytes -p "$1" 2>/dev/null | awk -v name="$2" -v peak="$3" '
    match($0, /Footprint: [0-9]+ B/) { split(substr($0, RSTART, RLENGTH), a, " "); s += a[2] }
    /phys_footprint_peak:/ { p += $2 }
    END {
      printf "%s=%.1f\n", name, s / 1048576
      if (peak == 1) printf "PEAK_MIB=%.1f\n", p / 1048576
    }'
}

# vmmap -summary（$1）から表示用のバッファー（IOSurface の DIRTY）を読み、IOSURFACE_MIB と、ログ（$2）の
# FOOTPRINT_MIB から引いた FOOTPRINT_DATA_MIB の行を出す。vmmap が取れなかったときは引かない（安全側）
surface_rows() {
  awk -v footprint="$(sed -n 's/^FOOTPRINT_MIB=//p' "$2" | tail -n 1)" '
    function mib(s) {
      if (s ~ /K$/) return s / 1024
      if (s ~ /M$/) return s + 0
      if (s ~ /G$/) return s * 1024
      return s / 1048576
    }
    $1 == "IOSurface" && $4 ~ /^[0-9.]+[KMG]?$/ { surface += mib($4) }
    END { printf "IOSURFACE_MIB=%.1f\nFOOTPRINT_DATA_MIB=%.1f\n", surface, footprint - surface }' "$1"
}

# Rust 版を open で起動する（前面のモードでは LaunchServices が前面に出す。利用者が使うときと同じ）。
# $1: ログ、残り: アプリに渡す環境変数（NAME=値）
run_rust() {
  local log=$1; shift
  local envs=() kv pid settle=0 hold=5000 background=()
  for kv in "$@"; do envs+=(--env "$kv"); done
  # 透明なウィンドウでも、open が前面に出すとアプリは描画を続け、描画用のメモリが乗る（キー入力の行き先も
  # 奪う）。-g で背面のまま起動する
  [ "$hidden" = 1 ] && envs+=(--env SNIPDIFF_E2E_HIDDEN=1) && background=(-g)
  # footprint の予算があるケース（設計書 16 章）だけ、10 秒後にも測る。描画用のメモリが外れるのを待つ
  if [ "$hidden" != 1 ]; then
    case ${log##*/} in
      rust-hl-top.log | rust-hl-end.log | rust-hl-replace.log) settle=10 ;;
    esac
  fi
  # 待つ間に footprint と vmmap -summary（1〜2 秒）を取り終えられるだけ待たせる
  [ "$settle" -gt 0 ] && hold=$(( (settle + 5) * 1000 ))
  : > "$log"
  open -W -n ${background[@]+"${background[@]}"} "${envs[@]}" --env "SNIPDIFF_HOLD_MS=$hold" --stdout "$log" --stderr "$log" "$rust_app" &
  local opener=$!
  # 台本を終えたら（HOLDING=1）、終了を待つ間に footprint とピークを測る。10 分で打ち切る
  for _ in $(seq 1 3000); do
    grep -q '^HOLDING=' "$log" && break
    kill -0 "$opener" 2>/dev/null || break
    sleep 0.2
  done
  if grep -q '^HOLDING=' "$log"; then
    # 前のケースのアプリが終わりきっていないと、そちらを測ってしまう。1 つに決まらなければ測らない
    pid=$(pgrep -f -- "$rust_exe")
    if [ "$(printf '%s\n' "$pid" | grep -c .)" -ne 1 ]; then
      printf 'PIDS_MATCHED=%s\n' "$(printf '%s\n' "$pid" | grep -c .)" >> "$log"
      pid=
    fi
    if [ -n "$pid" ]; then
      if [ "$settle" -gt 0 ]; then
        footprint_rows "$pid" FOOTPRINT_NOW_MIB 0 >> "$log"
        sleep "$settle"
        footprint_rows "$pid" FOOTPRINT_MIB 1 >> "$log"
      else
        footprint_rows "$pid" FOOTPRINT_NOW_MIB 1 >> "$log"
      fi
      vmmap -summary "$pid" > "${log%.log}.vmmap" 2>/dev/null
      [ "$settle" -gt 0 ] && surface_rows "${log%.log}.vmmap" "$log" >> "$log"
    fi
  elif kill -0 "$opener" 2>/dev/null; then
    echo "TIMED_OUT=1" >> "$log"
    pkill -f -- "$rust_exe" 2>/dev/null
  else
    echo "EXITED_WITHOUT_RESULT=1" >> "$log"
  fi
  wait "$opener"
}

# ログから NAME=数値 の行を「ケース<TAB>指標<TAB>値」にする。
rust_rows() {
  awk -v c="$1" -F= '/^[A-Z0-9_]+=[0-9.]+$/ { printf "%s\t%s\t%s\n", c, $1, $2 }' "$2"
}

# Electron 版の RESULT の行を「ケース<TAB>指標<TAB>値」にする。
# name=[a,b] は値ごとに 1 行、name[k=v ...] は name_k にする。上限で打ち切った over_N は N にして _capped を付ける。
electron_rows() {
  awk '
    /^RESULT electron/ {
      kase = ""; prefix = ""
      for (i = 3; i <= NF; i++) {
        t = $i
        if (t ~ /^run=/) continue
        if (t ~ /^case=/) { kase = "electron-" substr(t, 6); continue }
        if (t ~ /^[a-z0-9_]+\[/ && t !~ /=\[/) { p = t; sub(/\[.*/, "", p); prefix = p "_"; t = substr(t, length(p) + 2) }
        closing = 0
        if (t ~ /\]$/ && t !~ /=\[/) { sub(/\]$/, "", t); closing = 1 }
        k = t; sub(/=.*/, "", k); v = t; sub(/^[^=]*=/, "", v)
        if (v ~ /^\[/) {
          gsub(/[\[\]]/, "", v); n = split(v, a, ",")
          for (j = 1; j <= n; j++) printf "%s\t%s%s\t%s\n", kase, prefix, k, a[j]
        } else if (v ~ /^over_[0-9]+$/) {
          printf "%s\t%s%s_capped\t%s\n", kase, prefix, k, substr(v, 6)
        } else if (v ~ /^[0-9.]+$/) {
          printf "%s\t%s%s\t%s\n", kase, prefix, k, v
        }
        if (closing) prefix = ""
      }
    }' "$1"
}

# measure.sh の TSV を「ケース<TAB>指標<TAB>値」にする。
measure_rows() {
  awk -v c="$1" -F'\t' 'NR == 1 { for (i = 1; i <= NF; i++) h[i] = $i; next }
    { for (i = 2; i <= NF; i++) if ($i ~ /^[0-9.]+$/) printf "%s\t%s\t%s\n", c, h[i], $i }' "$2"
}

# 画面がロックされているか。ロック中はアプリが前面に出られず、Rust 版は前面にないときの遅い値になる。
screen_locked() {
  ioreg -n Root -d1 -a 2>/dev/null | grep -A1 '<key>CGSSessionScreenIsLocked</key>' | grep -q '<true/>'
}

# --- 1 ケース ---
# $1: ケース名。残りは実行するコマンド。前後の負荷を記録し、後の負荷が高いか、アプリが前面から外れたら、
# そのケースの出力を discarded-try<M>/ に移して測り直す。
# 前面のモードで画面がロックされていたら、測り終えたケースだけを集計して止まる（解除を待つと、利用者が使い
# 始めた後に測ることになる）。透明なウィンドウのモードは前面に出ないので、ロックも前面の外れも見ない
step() {
  local name=$1; shift
  local attempt before after reason produced
  if [ -n "$only" ] && [[ " $only " != *" $name "* ]]; then
    return 0
  fi
  for attempt in 1 2 3; do
    if [ "$hidden" != 1 ] && screen_locked; then
      echo "画面がロックされているので止める。測り終えたケースだけを集計する" >&2
      record_round
      summarize
      exit 4
    fi
    if ! wait_quiet; then
      echo "20 分待っても静かにならなかった（ほかのプロセスの CPU 使用率 $(others_cpu)%）。測り終えたケースだけを集計する" >&2
      record_round
      summarize
      exit 3
    fi
    # このケースが書いたファイルを、印より新しいもので見分ける（ケースごとに書くファイルの名前が違う）
    touch "$dir/.case-started"
    before=$(others_cpu)
    "$@"
    after=$(others_cpu)
    produced=$(find "$dir" -maxdepth 1 -type f -newer "$dir/.case-started" ! -name load.tsv)
    reason=
    [ "$after" -gt "$quiet" ] && reason=load
    if [ "$hidden" != 1 ]; then
      # $produced はスクリプトが作ったファイル名（空白を含まない）なので、分割してよい
      # shellcheck disable=SC2086
      [ -n "$produced" ] && grep -qs '^APP_ACTIVE=0' $produced && reason=inactive
      # 主ディスプレイがフルスクリーンのアプリの操作スペースを表示していると、ウィンドウは別の操作スペースに
      # 置かれて画面に出ない。台本は WINDOW_ONSCREEN=0 を出し、起動の計測（winwatch）は時間切れになる
      # shellcheck disable=SC2086
      [ -n "$produced" ] && grep -qsE '^WINDOW_ONSCREEN=0|^[0-9]+	timeout	' $produced && reason=offscreen
      # ディスプレイが複数あると、ウィンドウが倍率の違うディスプレイに開くことがある。描画用のメモリと描画の
      # 時間が変わるので、メニューバーのある主ディスプレイに出なかった回は測り直す
      # shellcheck disable=SC2086
      [ -n "$produced" ] && grep -qs '^WINDOW_ON_MAIN_DISPLAY=0' $produced && reason=otherdisplay
      screen_locked && reason=locked
    else
      # 透明なウィンドウでも、まれに描画用のメモリが乗る（26 ケース中 3 ケースで約 118 MiB）。
      # ピークは描画用のメモリを除いて判定するので、最後の vmmap に乗っていた回は測り直す
      # shellcheck disable=SC2086
      [ -n "$produced" ] && awk '/^owned unmapped \(graphics\)/ && $6 != "0K" { found = 1 } END { exit !found }' $produced && reason=graphics
    fi
    printf '%s\ttry=%s\tcpu_before=%s\tcpu_after=%s\tdiscarded=%s\n' \
      "$name" "$attempt" "$before" "$after" "${reason:--}" >> "$dir/load.tsv"
    [ -z "$reason" ] && return 0
    echo "組 ${round} の ${name}（試行 ${attempt}）を捨てる: ${reason}"
    mkdir -p "$dir/discarded-try$attempt"
    # shellcheck disable=SC2086
    [ -n "$produced" ] && mv $produced "$dir/discarded-try$attempt/"
  done
  echo "組 ${round} の ${name} は 3 回とも外れた。この組のこのケースは値なしにする"
}

# 組の採用した値と、捨てた値を集める
record_round() {
  local k
  collect "$dir" | awk -v r="$round" '{ print r "\t" $0 }' >> "$out/results.tsv"
  for k in 1 2 3; do
    [ -d "$dir/discarded-try$k" ] || continue
    collect "$dir/discarded-try$k" | awk -v r="$round-$k" '{ print r "\t" $0 }' >> "$out/discarded.tsv"
  done
  rm -f "$dir/.case-started"
}

run_round() {
  local d=$dir r
  # Rust 版: 操作の計測
  step paste run_rust "$d/rust-paste.log" SNIPDIFF_E2E=align \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/right20k.txt"
  step typing run_rust "$d/rust-typing.log" SNIPDIFF_E2E=typing \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/right20k.txt"
  step typing-busy run_rust "$d/rust-typing-busy.log" SNIPDIFF_E2E=typing SNIPDIFF_TYPING_WAIT=echo \
    SNIPDIFF_LANGUAGE=javascript "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/other20k.js"
  # 言語を選んだ打鍵。色は描く直前に外観で選ぶので、ライトとダークの両方で測る
  step typing-js run_rust "$d/rust-typing-js.log" SNIPDIFF_E2E=typing SNIPDIFF_LANGUAGE=javascript \
    SNIPDIFF_APPEARANCE=light "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/real20k-edited.js"
  step typing-js-dark run_rust "$d/rust-typing-js-dark.log" SNIPDIFF_E2E=typing SNIPDIFF_LANGUAGE=javascript \
    SNIPDIFF_APPEARANCE=dark "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/real20k-edited.js"
  step replace run_rust "$d/rust-replace.log" SNIPDIFF_E2E=align \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/replaced20k.txt"
  step compact-paste run_rust "$d/rust-compact-paste.log" SNIPDIFF_E2E=align SNIPDIFF_COMPACT=1 \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/right20k.txt"
  step compact-on run_rust "$d/rust-compact-on.log" SNIPDIFF_E2E=compact-on \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/replaced20k.txt"
  # 全面置換の計算の 4.5 秒後に ⌘Z で戻す（新しい入力から古い計算が止まるまでの待ちが CANCEL_WAIT_MS に入る）
  step cancel run_rust "$d/rust-cancel.log" SNIPDIFF_E2E=cancel "SNIPDIFF_CANCEL_TEXT=$data/replaced20k.txt" \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/right20k.txt"
  step hl-top run_rust "$d/rust-hl-top.log" SNIPDIFF_E2E=highlight \
    "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/real20k-edited.js"
  step hl-end run_rust "$d/rust-hl-end.log" SNIPDIFF_E2E=highlight SNIPDIFF_HIGHLIGHT_AT=end \
    "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/real20k-edited.js"
  step hl-replace run_rust "$d/rust-hl-replace.log" SNIPDIFF_E2E=highlight \
    "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/other20k.js"
  step hl-replace-then-edit run_rust "$d/rust-hl-replace-then-edit.log" SNIPDIFF_E2E=highlight \
    "SNIPDIFF_HIGHLIGHT_NEXT=$data/real20k-edited.js" \
    "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/other20k.js"
  # 同じ差し替えを ⌘A → ⌘V の道で（取り消しのために残る元の全文の分もメモリに入る）
  step hl-replace-then-paste run_rust "$d/rust-hl-replace-then-paste.log" SNIPDIFF_E2E=highlight \
    "SNIPDIFF_HIGHLIGHT_NEXT=$data/real20k-edited.js" SNIPDIFF_HIGHLIGHT_NEXT_BY=paste \
    "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/other20k.js"
  step scroll run_rust "$d/rust-scroll.log" SNIPDIFF_E2E=scroll \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/right20k.txt"
  step scroll-js run_rust "$d/rust-scroll-js.log" SNIPDIFF_E2E=scroll SNIPDIFF_LANGUAGE=javascript \
    "SNIPDIFF_BENCH_LEFT=$data/real20k.js" "SNIPDIFF_BENCH_RIGHT=$data/real20k-edited.js"
  step crlf run_rust "$d/rust-crlf.log" SNIPDIFF_E2E=crlf \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/right20k.txt"
  step ime run_rust "$d/rust-ime.log" SNIPDIFF_E2E=ime \
    "SNIPDIFF_BENCH_LEFT=$data/left20k.txt" "SNIPDIFF_BENCH_RIGHT=$data/right20k.txt"
  for f in "$data"/long-*.js; do
    r=$(basename "$f" .js)
    step "$r" run_rust "$d/rust-$r.log" SNIPDIFF_E2E=highlight "SNIPDIFF_BENCH_LEFT=$f" "SNIPDIFF_BENCH_RIGHT=$f"
  done
  # 透明なウィンドウのモードは、ピークのメモリを測る台本だけを回す
  [ "$hidden" = 1 ] && return 0
  # 起動・アイドル・2 万行の読み込み後（measure.sh。基準と同じ測り方。ウォームアップ 1 回 + 1 回）
  step rust-idle env RESULTS_DIR="$d" SNIPDIFF_PRINT_READY=1 "$here/measure.sh" rust "$rust_app" 1 idle > /dev/null
  step rust-loaded env RESULTS_DIR="$d" SNIPDIFF_PRINT_READY=1 "$here/measure.sh" rust "$rust_app" 1 loaded > /dev/null
  # Electron 版
  [ "$round" -le "$electron_rounds" ] || return 0
  step electron-idle env RESULTS_DIR="$d" "$here/measure.sh" electron "$ELECTRON_APP" 1 idle \
    "--user-data-dir=$userdata" > /dev/null
  step electron-ops sh -c 'cd "$1" && BENCH_APP="$2" BENCH_USERDATA="$3" BENCH_RUNS=1 \
    npx playwright test -c "$4/pw/playwright.config.ts" electron-uptodate > "$5" 2>&1' \
    _ "$repo" "$ELECTRON_APP" "$userdata" "$here" "$d/electron-ops.log"
  # 入力ペインの描画・ハイライト・スクロール・1 万文字の行。言語と空白の表示を変えるので、別の user-data-dir で
  step electron-stage1 sh -c 'cd "$1" && BENCH_APP="$2" BENCH_USERDATA="$3" BENCH_RUNS=1 \
    npx playwright test -c "$4/pw/playwright.config.ts" electron-stage1 > "$5" 2>&1' \
    _ "$repo" "$ELECTRON_APP" "$userdata-stage1" "$here" "$d/electron-stage1.log"
}

collect() {
  local d=$1 f c
  for f in "$d"/rust-*.log; do
    [ -f "$f" ] || continue
    c=$(basename "$f" .log)
    rust_rows "$c" "$f"
  done
  [ -f "$d/results-rust-idle.tsv" ] && measure_rows rust-idle "$d/results-rust-idle.tsv"
  [ -f "$d/results-rust-loaded.tsv" ] && measure_rows rust-loaded "$d/results-rust-loaded.tsv"
  [ -f "$d/results-electron-idle.tsv" ] && measure_rows electron-idle "$d/results-electron-idle.tsv"
  [ -f "$d/electron-ops.log" ] && electron_rows "$d/electron-ops.log"
  [ -f "$d/electron-stage1.log" ] && electron_rows "$d/electron-stage1.log"
}

# ケース・指標ごとに集計する（最近接順位法）。採用した組だけを使う
summarize() {
  printf 'case\tmetric\tn\tp50\tp95\tmin\tmax\n' > "$out/summary.tsv"
  tail -n +2 "$out/results.tsv" | sort -t "$(printf '\t')" -k2,2 -k3,3 -k4,4g |
    awk -F'\t' '
      function flush() {
        if (n == 0) return
        r50 = int((50 * n + 99) / 100); r95 = int((95 * n + 99) / 100)
        printf "%s\t%s\t%d\t%s\t%s\t%s\t%s\n", c, m, n, v[r50], v[r95], v[1], v[n]
      }
      { if ($2 != c || $3 != m) { flush(); c = $2; m = $3; n = 0 } v[++n] = $4 }
      END { flush() }' >> "$out/summary.tsv"
}

printf 'round\tcase\tmetric\tvalue\n' > "$out/results.tsv"
printf 'round\tcase\tmetric\tvalue\n' > "$out/discarded.tsv"
for round in $(seq 1 "$rounds"); do
  dir=$out/round$round
  mkdir -p "$dir"
  echo "組 ${round} を測る"
  run_round
  record_round
done
summarize
echo "終わった: $out/summary.tsv"
