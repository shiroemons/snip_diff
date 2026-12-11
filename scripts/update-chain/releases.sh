#!/usr/bin/env bash
# 検証用リポジトリのリリースを作る・消す。
#
# 使い方:
#   scripts/update-chain/releases.sh reset
#     リリースとタグをすべて消す（前の試験の残りで、偽の成功や失敗にならないように）
#   scripts/update-chain/releases.sh publish <版> [--with-appcast]
#     target/chain/<版>/ の zip・DMG・latest-mac.yml（と appcast.xml）で、最新のリリースを作る
# 環境変数: GH_TOKEN（検証用リポジトリだけに書けるトークン）
#
# 設計書 13 章の順に従う。まず 1 つ目だけを公開して Squirrel を確かめ、次に 2 つ目と appcast を公開して
# Sparkle を確かめる（最初から 2 つ置くと、Electron 版が新しい方へ飛ぶ）。draft やプレリリースにはしない
# （electron-updater は、どちらも更新として見ない）。
set -euo pipefail

# shellcheck source=scripts/update-chain/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

# latest_tag: 最新のリリースのタグ。GitHub の /releases/latest は、Accept: application/json でタグを返す。
latest_tag() {
    curl -fsSL -H 'Accept: application/json' "https://github.com/$TEST_REPO/releases/latest" 2>/dev/null |
        jq -r '.tag_name // empty' 2>/dev/null || true
}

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
            --title "${version}（試験用）" \
            --notes "更新の連鎖の試験用のビルドです。本番の配布物ではありません。使わないでください。" \
            "${assets[@]}"
        # electron-updater と Sparkle が読む /releases/latest が、作ったリリースを指すまで待つ。
        deadline=$((SECONDS + 300))
        until [[ "$(latest_tag)" == "v$version" ]]; do
            if ((SECONDS > deadline)); then
                echo "/releases/latest が v${version} を指さない（今: $(latest_tag)）" >&2
                exit 1
            fi
            sleep 5
        done
        if [[ "$with_appcast" -eq 1 ]]; then
            url="https://github.com/$TEST_REPO/releases/latest/download/appcast.xml"
            until grep -q "<sparkle:shortVersionString>$version<" <<<"$(curl -fsSL "$url" 2>/dev/null)"; do
                if ((SECONDS > deadline)); then
                    echo "$url が ${version} の appcast を返さない" >&2
                    exit 1
                fi
                sleep 5
            done
        fi
        echo "公開した: v$version"
        ;;
    *)
        echo "使い方: $0 reset | publish <版> [--with-appcast]" >&2
        exit 2
        ;;
esac
