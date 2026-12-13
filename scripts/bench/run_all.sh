#!/bin/bash
# 全候補を同じ条件で順に計測する（ほかの重い処理が動いていないときに実行する）。
# 使い方:
#   ELECTRON_APP=<SnipDiff.app> APPKIT_APP=<Spike.app> GPUI_APP=<Spike.app> WRY_APP=<Spike.app> \
#     [BENCH_USERDATA=<ディレクトリ>] [RUNS=3] scripts/bench/run_all.sh
#   ELECTRON_APP  Electron 版の .app（electron-builder --mac dir で作ったもの）
#   APPKIT_APP / GPUI_APP / WRY_APP  試作の .app（release ビルド）
#   BENCH_USERDATA  Electron 版の --user-data-dir。省略時は scripts/bench/ud-electron（計測のあいだ再利用する）
#   RUNS  計測回数。省略時は 3
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
: "${ELECTRON_APP:?ELECTRON_APP に Electron 版の .app のパスを指定する}"
: "${APPKIT_APP:?APPKIT_APP に AppKit 試作の .app のパスを指定する}"
: "${GPUI_APP:?GPUI_APP に GPUI 試作の .app のパスを指定する}"
: "${WRY_APP:?WRY_APP に wry 試作の .app のパスを指定する}"
userdata=${BENCH_USERDATA:-$here/ud-electron}
R=${RUNS:-3}

cd "$here" || exit 1
status=0
./measure.sh electron "$ELECTRON_APP" "$R" idle "--user-data-dir=$userdata" || status=$?
./measure.sh appkit "$APPKIT_APP" "$R" idle || status=$?
./measure.sh appkit "$APPKIT_APP" "$R" loaded || status=$?
./measure.sh gpui "$GPUI_APP" "$R" idle || status=$?
./measure.sh gpui "$GPUI_APP" "$R" loaded || status=$?
EXTRA_PAT="WebKit.framework/Versions/A/XPCServices" ./measure.sh wry "$WRY_APP" "$R" idle || status=$?
EXTRA_PAT="WebKit.framework/Versions/A/XPCServices" ./measure.sh wry "$WRY_APP" "$R" loaded || status=$?
# Electron の 2 万行読み込みは Playwright で操作する（起動直後の計測値も同時に出る）。
# npx は依存のあるチェックアウト（node_modules がある場所）で実行する。README を参照。
(cd "$repo" &&
  BENCH_APP="$ELECTRON_APP" BENCH_USERDATA="$userdata" BENCH_RUNS="$R" \
  npx playwright test -c "$here/pw/playwright.config.ts" 2>&1 | grep -E "RESULT|passed|failed|Error") || status=$?
echo "ALL_DONE status=$status"
