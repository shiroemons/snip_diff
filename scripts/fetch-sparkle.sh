#!/usr/bin/env bash
# Sparkle 2 の安定版を、config.sh で固定した版と sha256 で取得して展開する。
#
# 使い方: scripts/fetch-sparkle.sh
# 結果: $SPARKLE_DIR/Sparkle.framework（XPCServices を取り除いたもの）と $SPARKLE_DIR/bin（sign_update など）。
# 取得先は GitHub の sparkle-project/Sparkle のリリース。sha256 が合わなければ中断する
# （配布物に入る第三者のバイナリなので、版だけでなく中身も固定する）。
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

if [[ -d "$SPARKLE_DIR/Sparkle.framework" && -x "$SPARKLE_DIR/bin/sign_update" && -f "$SPARKLE_DIR/.ready" ]]; then
    echo "Sparkle $SPARKLE_VERSION は取得済み: $SPARKLE_DIR"
    exit 0
fi

archive_name="Sparkle-$SPARKLE_VERSION.tar.xz"
url="https://github.com/sparkle-project/Sparkle/releases/download/$SPARKLE_VERSION/$archive_name"

mkdir -p "$SNIPDIFF_CACHE_DIR"
work="$(mktemp -d "$SNIPDIFF_CACHE_DIR/fetch.XXXXXX")"
trap 'rm -rf "$work"' EXIT

echo "取得する: $url"
curl --fail --location --silent --show-error --output "$work/$archive_name" "$url"

actual="$(shasum -a 256 "$work/$archive_name" | awk '{print $1}')"
if [[ "$actual" != "$SPARKLE_SHA256" ]]; then
    echo "sha256 が一致しない: 期待 $SPARKLE_SHA256 / 実際 $actual" >&2
    exit 1
fi

mkdir "$work/extract"
tar -xf "$work/$archive_name" -C "$work/extract"

# 非サンドボックスのアプリは XPC サービスを使わない（Sparkle 公式の Sandboxing の記述）。
# 残すと署名の対象が増え、Downloader.xpc などが余計な権限の経路になる。
# トップのシンボリックリンクも消す（残すと壊れたリンクになる）。
for dir in "$work/extract/Sparkle.framework/Versions"/*/XPCServices; do
    [[ -e "$dir" ]] && rm -r "$dir"
done
rm -f "$work/extract/Sparkle.framework/XPCServices"

rm -rf "$SPARKLE_DIR"
mkdir -p "$SPARKLE_DIR"
# ditto はシンボリックリンクを保ってコピーする。
ditto "$work/extract/Sparkle.framework" "$SPARKLE_DIR/Sparkle.framework"
ditto "$work/extract/bin" "$SPARKLE_DIR/bin"
touch "$SPARKLE_DIR/.ready"

echo "Sparkle $SPARKLE_VERSION を展開した: $SPARKLE_DIR"
