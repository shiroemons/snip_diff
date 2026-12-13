#!/usr/bin/env bash
# 検証用リポジトリのリリースを作る・消す。
#
# 使い方:
#   scripts/update-chain/releases.sh reset
#     リリースとタグをすべて消す（前の試験の残りで、偽の成功や失敗にならないように）
#   scripts/update-chain/releases.sh publish <版> [--with-appcast]
#     target/chain/<版>/ の zip・DMG・latest-mac.yml（と appcast.xml）で、最新のリリースを作る
#   scripts/update-chain/releases.sh prerelease <版>
#     target/chain/<版>/ の zip・DMG で、プレリリースを作る（ベータの置き場）
#   scripts/update-chain/releases.sh publish-electron <v2026.10.1 のチェックアウト先> <appcast の版>
#     検証用の Electron 版の zip・latest-mac.yml に、target/chain/<appcast の版>/appcast.xml を足して、
#     最新のリリースを作る
# 環境変数: GH_TOKEN（検証用リポジトリだけに書けるトークン）
#
# 更新の連鎖は、設計書 13 章の順に従う。まず 1 つ目だけを公開して Squirrel を確かめ、次に 2 つ目と appcast を
# 公開して Sparkle を確かめる（最初から 2 つ置くと、Electron 版が新しい方へ飛ぶ）。連鎖のリリースは draft や
# プレリリースにしない（electron-updater は、どちらも更新として見ない）。
#
# prerelease と publish-electron は、切り替えの前に本番の appcast を確かめる手順の予行に使う（計画書の段階 0
# と段階 4）。最新のリリースは Electron 版のままで、その資産の appcast.xml がプレリリースのベータを指す。
set -euo pipefail

# shellcheck source=scripts/update-chain/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

# latest_tag: 最新のリリースのタグ。GitHub の /releases/latest は、Accept: application/json でタグを返す。
latest_tag() {
    curl -fsSL -H 'Accept: application/json' "https://github.com/$TEST_REPO/releases/latest" 2>/dev/null |
        jq -r '.tag_name // empty' 2>/dev/null || true
}

# wait_latest <タグ>: electron-updater と Sparkle が読む /releases/latest が、続けて 3 回そのタグを指すまで待つ。
# 反映はサーバーごとにずれ、1 回受け取った直後でも古い応答が返ることがあるため（アプリの確認の側も、
# lib.sh の retry_on_stale_latest と sparkle-update.sh でやり直す）。
wait_latest() {
    local tag="$1" deadline=$((SECONDS + 300)) streak=0
    while ((streak < 3)); do
        if [[ "$(latest_tag)" == "$tag" ]]; then
            streak=$((streak + 1))
        else
            streak=0
        fi
        if ((SECONDS > deadline)); then
            echo "/releases/latest が続けて ${tag} を指さない（今: $(latest_tag)）" >&2
            exit 1
        fi
        sleep 5
    done
}

# wait_appcast <版>: Sparkle が読む最新のリリースの appcast.xml が、その版の item を続けて 3 回返すまで待つ。
# 反映はサーバーごとにずれ、1 回受け取った直後でも古い応答が返ることがあるため（sparkle-update.sh も確認し直す）。
wait_appcast() {
    local version="$1" deadline=$((SECONDS + 300)) streak=0
    local url="https://github.com/$TEST_REPO/releases/latest/download/appcast.xml"
    while ((streak < 3)); do
        if grep -q "<sparkle:shortVersionString>$version<" <<<"$(curl -fsSL "$url" 2>/dev/null)"; then
            streak=$((streak + 1))
        else
            streak=0
        fi
        if ((SECONDS > deadline)); then
            echo "$url が ${version} の appcast を続けて返さない" >&2
            exit 1
        fi
        sleep 5
    done
}

notes="更新の連鎖の試験用のビルドです。本番の配布物ではありません。使わないでください。"

case "${1:-}" in
    reset)
        gh release list -R "$TEST_REPO" --limit 100 --json tagName -q '.[].tagName' |
            while IFS= read -r tag; do
                gh release delete "$tag" -R "$TEST_REPO" --cleanup-tag --yes
                echo "消した: $tag"
            done
        ;;
    publish)
        version="${2:?版を渡す}"
        dir="$UPDATE_CHAIN_ROOT/target/chain/$version"
        assets=("$dir/SnipDiff-$version-universal-mac.zip" "$dir/SnipDiff-$version-universal.dmg" "$dir/latest-mac.yml")
        with_appcast=0
        if [[ "${3:-}" == --with-appcast ]]; then
            with_appcast=1
            assets+=("$dir/appcast.xml")
        fi
        gh release create "v$version" -R "$TEST_REPO" --latest \
            --title "${version}（試験用）" --notes "$notes" "${assets[@]}"
        wait_latest "v$version"
        if [[ "$with_appcast" -eq 1 ]]; then
            wait_appcast "$version"
        fi
        echo "公開した: v$version"
        ;;
    prerelease)
        version="${2:?版を渡す}"
        dir="$UPDATE_CHAIN_ROOT/target/chain/$version"
        gh release create "v$version" -R "$TEST_REPO" --prerelease --latest=false \
            --title "${version}（試験用のベータ）" --notes "$notes" \
            "$dir/SnipDiff-$version-universal-mac.zip" "$dir/SnipDiff-$version-universal.dmg"
        echo "プレリリースにした: v$version"
        ;;
    publish-electron)
        src="${2:?v${ELECTRON_LAST_VERSION} のチェックアウト先を渡す}"
        appcast_version="${3:?appcast の版を渡す}"
        assets=("$src/release/SnipDiff-${ELECTRON_LAST_VERSION}-universal-mac.zip" "$src/release/latest-mac.yml"
            "$UPDATE_CHAIN_ROOT/target/chain/$appcast_version/appcast.xml")
        for asset in "${assets[@]}"; do
            [[ -f "$asset" ]] || fail "資産がない: $asset"
        done
        gh release create "v$ELECTRON_LAST_VERSION" -R "$TEST_REPO" --latest \
            --title "${ELECTRON_LAST_VERSION}（試験用）" --notes "$notes" "${assets[@]}"
        wait_latest "v$ELECTRON_LAST_VERSION"
        wait_appcast "$appcast_version"
        echo "公開した: v${ELECTRON_LAST_VERSION}（appcast は ${appcast_version}）"
        ;;
    *)
        echo "使い方: $0 reset | publish <版> [--with-appcast] | prerelease <版> | publish-electron <チェックアウト先> <appcast の版>" >&2
        exit 2
        ;;
esac
