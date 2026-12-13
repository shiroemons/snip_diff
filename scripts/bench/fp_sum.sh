#!/bin/bash
# 指定パスを含むコマンドラインのプロセス群の phys_footprint 合計（MiB）とプロセス数を出力する。
# 使い方: fp_sum.sh <.app のパス>
set -u
# ps は macOS の一時フォルダーのパスを /private を省いて表示することがあるため、接頭辞を外して照合する
pat="${1#/private}/Contents/"
pids=$(ps -axo pid=,command= | grep -F "$pat" | grep -v grep | awk '{print $1}')
fp_args=""; for p in $pids; do fp_args="$fp_args -p $p"; done
n=$(echo $pids | wc -w | tr -d ' ')
footprint -f bytes $fp_args 2>/dev/null |
  awk -v n="$n" '/\[[0-9]+\]: / && match($0, /Footprint: [0-9]+ B/) { split(substr($0, RSTART, RLENGTH), a, " "); s+=a[2] } END { printf "procs=%d footprint_mib=%.1f\n", n, s/1048576 }'
