#!/usr/bin/env bash
# 署名と、認証情報があるときだけの公証・ステープル。
#
# 使い方:
#   scripts/sign-notarize.sh app [path/to/SnipDiff.app]   .app を署名し、公証・ステープルする
#   scripts/sign-notarize.sh dmg [path/to/file.dmg]       DMG を署名し、公証・ステープルする
# 環境変数:
#   CODESIGN_IDENTITY  署名の ID（"Developer ID Application: ..." など）。未設定なら ad-hoc（"-"）で署名する。
#                      ad-hoc は動作確認用。ライブラリ検証が効かないため Sparkle の読み込みの確認としては不十分
#   APPLE_ID・APPLE_APP_SPECIFIC_PASSWORD・APPLE_TEAM_ID  3 つがそろったときだけ公証する
#
# 署名は内側から外側へ個別に行う。--deep は使わない（Sparkle の公式ドキュメントも禁止している。
# 内側の署名の順序と、個々の署名のオプションを制御できなくなるため）。
# entitlements は付けない（空のままにして、ライブラリ検証で Sparkle の読み込みを同じ Team ID に限る）。
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

mode="${1:-}"
identity="${CODESIGN_IDENTITY:--}"

sign() {
    if [[ "$identity" == "-" ]]; then
        # ad-hoc では timestamp サーバーに問い合わせない（オフラインでも署名できるように）。
        # Hardened Runtime も付けない。実測で、runtime 付きの ad-hoc 署名の本体は、同じく ad-hoc の
        # Sparkle.framework を Library Validation で拒否した（Team ID がないため）。
        # ここでの ad-hoc は読み込みの経路を確かめるためだけのもので、本番の保証にならない。
        codesign -f -s - "$@"
    else
        codesign -f -o runtime --timestamp -s "$identity" "$@"
    fi
}

sign_app() {
    local app="$1" framework version_dir
    framework="$app/Contents/Frameworks/Sparkle.framework"
    version_dir="$(sparkle_version_dir "$framework")"

    # 内側から外側へ。Autoupdate → Updater.app → Sparkle.framework → Squirrel.framework → 本体。
    sign "$version_dir/Autoupdate"
    sign "$version_dir/Updater.app"
    sign "$framework"
    sign "$app/Contents/Frameworks/Squirrel.framework"
    sign "$app"
}

case "$mode" in
    app)
        app="${2:-$SNIPDIFF_APP_PATH}"
        sign_app "$app"
        codesign --verify --strict --deep "$app"
        notarize_and_staple "$app"
        ;;
    dmg)
        dmg="${2:-$SNIPDIFF_DMG_PATH}"
        sign "$dmg"
        notarize_and_staple "$dmg"
        ;;
    *)
        echo "使い方: $0 app|dmg [パス]" >&2
        exit 2
        ;;
esac
