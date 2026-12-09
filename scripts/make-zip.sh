#!/usr/bin/env bash
# 署名・公証・ステープル済みの .app から、配布用の zip を作る。
#
# 使い方: scripts/make-zip.sh [path/to/SnipDiff.app]
# 出力: $SNIPDIFF_OUT_DIR/SnipDiff-<ver>-universal-mac.zip
#
# この zip が latest-mac.yml と appcast.xml の両方が指す最終の 1 ファイル。sha512 も EdDSA 署名も
# ここから計算するので、作った後は作り直さない（作り直すとハッシュがずれ、公開済みの資産を差し替えることになる）。
# ditto -c -k --keepParent は、Squirrel.Mac が期待する「直下に .app」の形を作り、
# Sparkle.framework のシンボリックリンクも保つ（zip コマンドでは壊れることがある）。
# blockmap は作らない。
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

app="${1:-$SNIPDIFF_APP_PATH}"
rm -f "$SNIPDIFF_ZIP_PATH"
ditto -c -k --keepParent "$app" "$SNIPDIFF_ZIP_PATH"
echo "作った: $SNIPDIFF_ZIP_PATH"
