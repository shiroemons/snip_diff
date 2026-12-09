#!/usr/bin/env bash
# latest-mac.yml を作る。Electron 版（electron-updater / Squirrel.Mac）から更新できるように、
# 現行と同じ書式にする（設計書 13 章）。
#
# 使い方: scripts/make-latest-mac-yml.sh
# 入力: $SNIPDIFF_OUT_DIR の最終の zip と DMG（公証・ステープル後のもの。sha512 はこの 1 つから計算する）
# 環境変数: SNIPDIFF_RELEASE_DATE（ISO 8601。未設定なら現在時刻。再現が要るときに固定する）
# 出力: $SNIPDIFF_OUT_DIR/latest-mac.yml
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

for file in "$SNIPDIFF_ZIP_PATH" "$SNIPDIFF_DMG_PATH"; do
    if [[ ! -f "$file" ]]; then
        echo "ファイルがない: $file" >&2
        exit 1
    fi
done

zip_sha512="$(sha512_base64 "$SNIPDIFF_ZIP_PATH")"
dmg_sha512="$(sha512_base64 "$SNIPDIFF_DMG_PATH")"
release_date="${SNIPDIFF_RELEASE_DATE:-$(date -u +%Y-%m-%dT%H:%M:%S.000Z)}"

# 現行の latest-mac.yml と同じ並び・折りたたみ（sha512 は >- の次の行）・引用符（releaseDate だけ単引用符）。
cat >"$SNIPDIFF_LATEST_YML_PATH" <<EOF
version: $SNIPDIFF_VERSION
files:
  - url: $SNIPDIFF_ZIP_NAME
    sha512: >-
      $zip_sha512
    size: $(file_size "$SNIPDIFF_ZIP_PATH")
  - url: $SNIPDIFF_DMG_NAME
    sha512: >-
      $dmg_sha512
    size: $(file_size "$SNIPDIFF_DMG_PATH")
path: $SNIPDIFF_ZIP_NAME
sha512: >-
  $zip_sha512
releaseDate: '$release_date'
minimumSystemVersion: $SNIPDIFF_MIN_DARWIN
EOF
echo "作った: $SNIPDIFF_LATEST_YML_PATH"
