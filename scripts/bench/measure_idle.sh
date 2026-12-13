#!/bin/bash
# 起動時間・アイドル時メモリ・アイドル時 CPU を計測する。
# 使い方: measure_idle.sh <label> <.app のパス> <runs> [アプリに渡す追加引数...]
# 1 回目はウォームアップとして捨て、続く <runs> 回を記録する。
set -u
label=$1; app=$2; runs=$3; shift 3
exe="$app/Contents/MacOS/$(/usr/libexec/PlistBuddy -c 'Print CFBundleExecutable' "$app/Contents/Info.plist")"
here=$(cd "$(dirname "$0")" && pwd)
out="$here/results-$label.tsv"
# ps は macOS の一時フォルダーのパスを /private を省いて表示することがあるため、接頭辞を外して照合する
pat="${app#/private}/Contents/"
printf 'run\twindow_ms\tprocs\tfootprint_mib_t10\trss_mib_t10\tcpu_sec_t10_t40\n' > "$out"

app_pids() { ps -axo pid=,command= | grep -F "$pat" | grep -v grep | awk '{print $1}'; }

# ps の cputime（[[dd-]hh:]mm:ss.xx）を秒に変換して合計する
cpu_total() {
  local p
  for p in $(app_pids); do ps -o time= -p "$p" 2>/dev/null; done |
    awk -F: '{ s=0; for(i=1;i<=NF;i++){ s=s*60+$i }; t+=s } END { printf "%.2f", t }'
}

for i in $(seq 0 "$runs"); do
  line=$("$here/winwatch" "$exe" "$@")
  wms=${line##*window_ms=}
  sleep 10
  pids=$(app_pids)
  nprocs=$(echo $pids | wc -w | tr -d ' ')
  fp_args=""; for p in $pids; do fp_args="$fp_args -p $p"; done
  # 複数プロセスを渡すと末尾に "Summary Footprint" の合計行も出るため、PID 付きの行だけを足す
  fp_bytes=$(footprint -f bytes $fp_args 2>/dev/null | awk '/\[[0-9]+\]: / && match($0, /Footprint: [0-9]+ B/) { split(substr($0, RSTART, RLENGTH), a, " "); s+=a[2] } END { print s+0 }')
  rss_kb=$(ps -o rss= -p "$(echo $pids | tr ' ' ',')" | awk '{s+=$1} END {print s+0}')
  c0=$(cpu_total); sleep 30; c1=$(cpu_total)
  cpu=$(awk -v a="$c0" -v b="$c1" 'BEGIN{printf "%.2f", b-a}')
  kill $pids 2>/dev/null; sleep 2; left=$(app_pids); [ -n "$left" ] && kill -9 $left 2>/dev/null
  if [ "$i" -eq 0 ]; then echo "warmup: window_ms=$wms"; sleep 2; continue; fi
  printf '%s\t%s\t%s\t%.1f\t%.1f\t%s\n' "$i" "$wms" "$nprocs" "$(awk -v b="$fp_bytes" 'BEGIN{print b/1048576}')" "$(awk -v k="$rss_kb" 'BEGIN{print k/1024}')" "$cpu" >> "$out"
  sleep 2
done
cat "$out"
