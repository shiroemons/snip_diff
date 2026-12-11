#!/usr/bin/env bash
# 更新の連鎖の試験に使うビルドを作る。どちらも本番と同じ証明書で署名し、配信先だけを検証用リポジトリに向ける。
#
# 使い方:
#   scripts/update-chain/build.sh electron <v2026.10.1 のチェックアウト先>
#     直前の Electron 版と同じコードで、更新先だけを差し替えたビルドを作る（release/ に出る）
#   scripts/update-chain/build.sh rust <版>
#     Rust 版を作る（target/chain/<版>/ に .app・zip・DMG・latest-mac.yml・appcast.xml）
# 環境変数:
#   electron: CSC_LINK・CSC_KEY_PASSWORD（electron-builder が署名に使う）
#   rust:     CODESIGN_IDENTITY・SPARKLE_PUBLIC_ED_KEY・SPARKLE_ED_KEY_FILE（scripts/ci/ が用意する）
#
# 公証はしない。electron-updater はダウンロードした zip に検疫属性を付けず、Sparkle は展開した更新から
# 検疫属性を外すので、公証の有無は更新の連鎖に響かない。公証は rust.yml の verify-migration.sh で確かめる。
set -euo pipefail

# shellcheck source=scripts/update-chain/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
unset APPLE_ID APPLE_APP_SPECIFIC_PASSWORD APPLE_TEAM_ID

case "${1:-}" in
    electron)
        src="${2:?v${ELECTRON_LAST_VERSION} のチェックアウト先を渡す}"
        cd "$src"
        npm ci
        npm run build
        # 配信先（app-update.yml に入る）だけを差し替える。ターゲットは zip だけにする（.app は DMG と同じもの）。
        npx electron-builder --mac zip --universal --publish never \
            -c.publish.owner="${TEST_REPO%%/*}" -c.publish.repo="${TEST_REPO#*/}"
        ;;
    rust)
        version="${2:?版を渡す}"
        export SNIPDIFF_VERSION="$version"
        export SNIPDIFF_OUT_DIR="$UPDATE_CHAIN_ROOT/target/chain/$version"
        export SNIPDIFF_FEED_URL="https://github.com/$TEST_REPO/releases/latest/download/appcast.xml"
        export SNIPDIFF_RELEASE_BASE_URL="https://github.com/$TEST_REPO/releases/download/v$version"
        # DMG のアイコンの配置は Finder の自動操作を使う。ランナーでは許可を出せないので飛ばす。
        export SNIPDIFF_DMG_LAYOUT=0
        scripts="$UPDATE_CHAIN_ROOT/scripts"
        "$scripts/build-app.sh"
        "$scripts/sign-notarize.sh" app
        "$scripts/make-zip.sh"
        "$scripts/make-dmg.sh"
        "$scripts/sign-notarize.sh" dmg
        "$scripts/make-latest-mac-yml.sh"
        "$scripts/make-appcast.sh"
        ;;
    *)
        echo "使い方: $0 electron <チェックアウト先> | rust <版>" >&2
        exit 2
        ;;
esac
