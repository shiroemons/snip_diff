#!/usr/bin/env bash
# リリースを作る・確かめる・消す（設計書 12〜14 章・計画書の段階 4）。
#
# 使い方:
#   scripts/release/publish.sh publish --repo OWNER/NAME --channel beta|stable [--target SHA]
#     $SNIPDIFF_OUT_DIR の資産で v<版> のリリースを作る。資産を載せた下書きを作ってから公開する
#     （公開した瞬間に資産がそろっているように。途中で latest/download を読んだ利用者が 404 を受けないため）。
#     stable は最新のリリースにする。資産は DMG・zip・latest-mac.yml・appcast.xml。
#     beta はプレリリースにし、最新にしない。資産は DMG・zip・appcast.xml。latest/download も electron-updater も
#     プレリリースを見ないので、Electron 版の利用者にも Rust 版の正式版の利用者にも届かない。appcast.xml は、
#     切り替えの前に本番の appcast を確かめるジョブが、Electron 版の最新のリリースへ写すために置く。
#     --target は、タグを付けるコミット（省略すると配信先の既定のブランチの先頭）
#   scripts/release/publish.sh verify --repo OWNER/NAME --channel beta|stable
#     公開した資産を、利用者と同じ公開の URL から取り直して、手元の資産と比べる。stable は、
#     latest/download の latest-mac.yml と appcast.xml がこの版になったことも確かめる。beta は、
#     最新のリリースがこの版になっていないことを確かめる
#   scripts/release/publish.sh delete --repo OWNER/NAME
#     v<版> のリリース（下書きを含む）とタグを消す。なければ何もしない（検証用リポジトリの試験の後片付け。
#     本番のリポジトリには使えない）
# 環境変数: GH_TOKEN（配信先に書けるトークン）、SNIPDIFF_VERSION ほか（config.sh を参照）
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/../config.sh"
# shellcheck source=scripts/release/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

command="${1:-}"
shift || true
repo=""
channel=""
target=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --repo) repo="$2"; shift 2 ;;
        --channel) channel="$2"; shift 2 ;;
        --target) target="$2"; shift 2 ;;
        *)
            echo "不明な引数: $1" >&2
            exit 2
            ;;
    esac
done
: "${repo:?--repo を渡す}"
tag="v$SNIPDIFF_VERSION"

assets_for() {
    case "$1" in
        stable) printf '%s\n' "$SNIPDIFF_DMG_PATH" "$SNIPDIFF_ZIP_PATH" "$SNIPDIFF_LATEST_YML_PATH" "$SNIPDIFF_APPCAST_PATH" ;;
        beta) printf '%s\n' "$SNIPDIFF_DMG_PATH" "$SNIPDIFF_ZIP_PATH" "$SNIPDIFF_APPCAST_PATH" ;;
        *)
            echo "--channel は beta か stable: $1" >&2
            exit 2
            ;;
    esac
}

# fetch_same <URL> <手元のファイル>: 公開の URL の中身が手元のファイルと同じになるまで待つ
# （リリースの公開から配信の URL に反映されるまで、少し遅れることがあるため）。
fetch_same() {
    local url="$1" local_file="$2" deadline=$((SECONDS + 300)) fetched
    fetched="$(mktemp)"
    until curl -fsSL -o "$fetched" "$url" 2>/dev/null && cmp -s "$fetched" "$local_file"; do
        if ((SECONDS > deadline)); then
            rm -f "$fetched"
            echo "FAIL ${url} が手元の $(basename "$local_file") と同じにならない" >&2
            return 1
        fi
        sleep 5
    done
    rm -f "$fetched"
    echo "PASS ${url} が手元の $(basename "$local_file") と同じ"
}

case "$command" in
    publish)
        : "${channel:?--channel を渡す}"
        assets=()
        while IFS= read -r asset; do
            if [[ ! -f "$asset" ]]; then
                echo "資産がない: $asset" >&2
                exit 1
            fi
            assets+=("$asset")
        done < <(assets_for "$channel")
        title="$SNIPDIFF_VERSION"
        create_args=(--draft)
        if [[ -n "$target" ]]; then
            create_args+=(--target "$target")
        fi
        notes="$(mktemp)"
        if [[ "$channel" == beta ]]; then
            title="${SNIPDIFF_VERSION}（ベータ）"
            create_args+=(--prerelease --latest=false)
            cat >"$notes" <<EOF
# SnipDiff ${SNIPDIFF_VERSION}（ベータ）

Rust で作り直した SnipDiff のベータ版です。DMG を開き、SnipDiff を「アプリケーション」に入れてください。

- Electron 版の自動更新では届きません。
- 正式版が出たら、アプリの自動更新で正式版に上がります。
- macOS 13（Ventura）以降が必要です。Intel と Apple Silicon に対応します。
EOF
        else
            printf '# SnipDiff %s\n' "$SNIPDIFF_VERSION" >"$notes"
        fi
        if [[ "$repo" != "$release_production_repo" ]]; then
            printf '\n試験用のビルドです。本番の配布物ではありません。使わないでください。\n' >>"$notes"
        fi
        gh release create "$tag" -R "$repo" "${create_args[@]}" --title "$title" --notes-file "$notes" "${assets[@]}"
        rm -f "$notes"
        if [[ "$channel" == stable ]]; then
            gh release edit "$tag" -R "$repo" --draft=false --latest
        else
            gh release edit "$tag" -R "$repo" --draft=false
        fi
        echo "公開した: ${repo} ${tag}（${channel}）"
        ;;
    verify)
        : "${channel:?--channel を渡す}"
        status=0
        base="https://github.com/$repo/releases/download/$tag"
        while IFS= read -r asset; do
            fetch_same "$base/$(basename "$asset")" "$asset" || status=1
        done < <(assets_for "$channel")
        if [[ "$channel" == stable ]]; then
            fetch_same "https://github.com/$repo/releases/latest/download/latest-mac.yml" "$SNIPDIFF_LATEST_YML_PATH" || status=1
            fetch_same "https://github.com/$repo/releases/latest/download/appcast.xml" "$SNIPDIFF_APPCAST_PATH" || status=1
        else
            latest="$(latest_tag)"
            if [[ "$latest" == "$tag" ]]; then
                echo "FAIL 最新のリリースがベータ（${tag}）になった" >&2
                status=1
            else
                echo "PASS 最新のリリースはベータでない（今: ${latest:-なし}）"
            fi
        fi
        exit "$status"
        ;;
    delete)
        delete_release "$tag"
        ;;
    *)
        echo "使い方: scripts/release/publish.sh publish|verify|delete --repo OWNER/NAME ..." >&2
        exit 2
        ;;
esac
