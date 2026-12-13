#!/usr/bin/env bash
# Sparkle の appcast.xml を作る。enclosure は latest-mac.yml と同じ最終 zip を指し、
# EdDSA 署名もその 1 ファイルから計算する（設計書 12 章。公開後に資産を差し替えない）。
# Sparkle の鍵を替えた版から後は、SNIPDIFF_APPCAST_ENCLOSURE=dmg で、署名と公証を済ませた DMG を指す（config.sh を参照）。
#
# 使い方: scripts/make-appcast.sh
# 環境変数:
#   SPARKLE_ED_KEY_FILE   EdDSA 秘密鍵のファイル（sign_update の --ed-key-file）。未設定なら Keychain の鍵を使う
#   SNIPDIFF_RELEASE_BASE_URL  zip の置き場の URL（検証用リポジトリでは差し替える）
#   SNIPDIFF_APPCAST_ENCLOSURE  zip（既定）か dmg
# 出力: $SNIPDIFF_OUT_DIR/appcast.xml
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

case "$SNIPDIFF_APPCAST_ENCLOSURE" in
    zip)
        archive="$SNIPDIFF_ZIP_PATH"
        archive_name="$SNIPDIFF_ZIP_NAME"
        ;;
    dmg)
        archive="$SNIPDIFF_DMG_PATH"
        archive_name="$SNIPDIFF_DMG_NAME"
        ;;
    *)
        echo "SNIPDIFF_APPCAST_ENCLOSURE は zip か dmg: $SNIPDIFF_APPCAST_ENCLOSURE" >&2
        exit 2
        ;;
esac
if [[ ! -f "$archive" ]]; then
    echo "ファイルがない: $archive" >&2
    exit 1
fi

"$SNIPDIFF_REPO_ROOT/scripts/fetch-sparkle.sh" >/dev/null

sign_args=(-p)
if [[ -n "${SPARKLE_ED_KEY_FILE:-}" ]]; then
    sign_args+=(--ed-key-file "$SPARKLE_ED_KEY_FILE")
fi
# -p は署名だけを出力する。
signature="$("$SPARKLE_DIR/bin/sign_update" "${sign_args[@]}" "$archive")"
if [[ -z "$signature" ]]; then
    echo "EdDSA 署名を作れなかった" >&2
    exit 1
fi

pub_date="$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S +0000')"

cat >"$SNIPDIFF_APPCAST_PATH" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle" xmlns:dc="http://purl.org/dc/elements/1.1/">
    <channel>
        <title>$SNIPDIFF_APP_NAME</title>
        <item>
            <title>Version $SNIPDIFF_VERSION</title>
            <pubDate>$pub_date</pubDate>
            <sparkle:version>$SNIPDIFF_BUNDLE_VERSION</sparkle:version>
            <sparkle:shortVersionString>$SNIPDIFF_VERSION</sparkle:shortVersionString>
            <sparkle:minimumSystemVersion>$SNIPDIFF_MIN_MACOS</sparkle:minimumSystemVersion>
            <enclosure url="$SNIPDIFF_RELEASE_BASE_URL/$archive_name" length="$(file_size "$archive")" type="application/octet-stream" sparkle:edSignature="$signature"/>
        </item>
    </channel>
</rss>
EOF
xmllint --noout "$SNIPDIFF_APPCAST_PATH"
echo "作った: $SNIPDIFF_APPCAST_PATH"
