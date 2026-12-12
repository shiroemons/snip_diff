#!/usr/bin/env bash
# CI で、この実行だけの Sparkle の検証用の鍵を作る。本番と同じ手順（Sparkle の generate_keys と sign_update）を
# 使い、鍵そのものは本番の鍵と混ぜない（設計書 13 章）。
#
# 使い方: scripts/ci/create-sparkle-test-key.sh [接尾辞]
#   接尾辞を渡すと、別の鍵を作り、環境変数の名前の後ろにその接尾辞を付ける（鍵の交換の予行で 2 つ目の鍵に使う）
# 環境変数: RUNNER_TEMP・GITHUB_ENV・GITHUB_RUN_ID・GITHUB_RUN_ATTEMPT（GitHub Actions が渡す）
# 結果: GITHUB_ENV に SPARKLE_PUBLIC_ED_KEY（build-app.sh が Info.plist に入れる）と
#       SPARKLE_ED_KEY_FILE（make-appcast.sh と verify-migration.sh が使う）を書く。
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
"$repo/scripts/fetch-sparkle.sh"
# shellcheck source=scripts/config.sh
source "$repo/scripts/config.sh"

suffix="${1:-}"
account="snipdiff-ci-${GITHUB_RUN_ID}-${GITHUB_RUN_ATTEMPT}${suffix}"
"$SPARKLE_DIR/bin/generate_keys" --account "$account" >/dev/null
public_key="$("$SPARKLE_DIR/bin/generate_keys" --account "$account" -p)"
key_file="$RUNNER_TEMP/sparkle-ed-key${suffix}"
"$SPARKLE_DIR/bin/generate_keys" --account "$account" -x "$key_file"
echo "SPARKLE_PUBLIC_ED_KEY${suffix}=$public_key" >>"$GITHUB_ENV"
echo "SPARKLE_ED_KEY_FILE${suffix}=$key_file" >>"$GITHUB_ENV"
