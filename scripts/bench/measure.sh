#!/bin/bash
# 起動時間・メモリ（phys_footprint）・CPU を計測する。
# 使い方: measure.sh <label> <.app のパス> <runs> <idle|loaded> [アプリに渡す引数...]
#   idle:   何も読み込まずに起動する
#   loaded: SNIPDIFF_BENCH_LEFT / SNIPDIFF_BENCH_RIGHT に 2 万行のデータを渡して起動する（Rust 試作用）
# 環境変数:
#   EXTRA_PAT  アプリの外で動く子プロセス（WKWebView の XPC など）のコマンドラインに含まれる文字列。
#              起動前に存在しなかった一致プロセスを、このアプリの分として合算する。
#   RESULTS_DIR  結果の TSV を書くディレクトリ。省略時は scripts/bench（基準の TSV を上書きする）
# 1 回目はウォームアップとして捨て、続く <runs> 回を記録する。
set -u
label=$1; app=$2; runs=$3; mode=$4; shift 4
exe="$app/Contents/MacOS/$(/usr/libexec/PlistBuddy -c 'Print CFBundleExecutable' "$app/Contents/Info.plist")"
here=$(cd "$(dirname "$0")" && pwd)
data="$here/data"
out="${RESULTS_DIR:-$here}/results-$label-$mode.tsv"
# ps は macOS の一時フォルダーのパスを /private を省いて表示することがあるため、接頭辞を外して照合する
pat="${app#/private}/Contents/"
extra_pat=${EXTRA_PAT:-}
printf 'run\twindow_ms\tready_ms\tdiff_ms\tprocs\tfootprint_mib_t10\tcpu_sec_t10_t40\tupdater_ms\n' > "$out"

own_pids() { ps -axo pid=,command= | grep -F "$pat" | grep -v grep | awk '{print $1}'; }
extra_pids() { [ -n "$extra_pat" ] && ps -axo pid=,command= | grep -F "$extra_pat" | grep -v grep | awk '{print $1}'; }

# 起動前から存在した EXTRA_PAT のプロセスを除外して、このアプリの分だけを返す
app_pids() {
  own_pids
  if [ -n "$extra_pat" ]; then
    for p in $(extra_pids); do
      case " $before_extra " in *" $p "*) ;; *) echo "$p" ;; esac
    done
  fi
}

cpu_total() {
  local p
  for p in $(app_pids); do ps -o time= -p "$p" 2>/dev/null; done |
    awk -F: '{ s=0; for(i=1;i<=NF;i++){ s=s*60+$i }; t+=s } END { printf "%.2f", t }'
}

for i in $(seq 0 "$runs"); do
  before_extra=" $(extra_pids | tr '\n' ' ') "
  log=$(mktemp "$here/stdout.XXXXXX")
  if [ "$mode" = loaded ]; then
    line=$(SNIPDIFF_BENCH_LEFT="$data/left20k.txt" SNIPDIFF_BENCH_RIGHT="$data/right20k.txt" WINWATCH_STDOUT="$log" "$here/winwatch" "$exe" "$@")
  else
    line=$(WINWATCH_STDOUT="$log" "$here/winwatch" "$exe" "$@")
  fi
  wms=${line##*window_ms=}
  sleep 10
  ready=$(grep -m1 '^READY_MS=' "$log" | cut -d= -f2); ready=${ready:--}
  diffms=$(grep -m1 '^DIFF_MS=' "$log" | cut -d= -f2); diffms=${diffms:--}
  updater=$(grep -m1 '^UPDATER_MS=' "$log" | cut -d= -f2); updater=${updater:--}
  pids=$(app_pids)
  nprocs=$(echo $pids | wc -w | tr -d ' ')
  fp_args=""; for p in $pids; do fp_args="$fp_args -p $p"; done
  # 複数プロセスを渡すと末尾に "Summary Footprint" の合計行も出るため、PID 付きの行だけを足す
  fp_bytes=$(footprint -f bytes $fp_args 2>/dev/null | awk '/\[[0-9]+\]: / && match($0, /Footprint: [0-9]+ B/) { split(substr($0, RSTART, RLENGTH), a, " "); s+=a[2] } END { print s+0 }')
  c0=$(cpu_total); sleep 30; c1=$(cpu_total)
  cpu=$(awk -v a="$c0" -v b="$c1" 'BEGIN{printf "%.2f", b-a}')
  own_pids | xargs kill 2>/dev/null; sleep 3
  left=$(app_pids); [ -n "$left" ] && own_pids | xargs kill -9 2>/dev/null
  rm -f "$log"
  if [ "$i" -eq 0 ]; then echo "warmup: window_ms=$wms"; sleep 2; continue; fi
  printf '%s\t%s\t%s\t%s\t%s\t%.1f\t%s\t%s\n' "$i" "$wms" "$ready" "$diffms" "$nprocs" "$(awk -v b="$fp_bytes" 'BEGIN{print b/1048576}')" "$cpu" "$updater" >> "$out"
  sleep 2
done
cat "$out"
