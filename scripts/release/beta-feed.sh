#!/usr/bin/env bash
# ベータを本番の appcast で配る（設計書 13 章・計画書の段階 4）。
#
# 切り替えの前に、本番の SUFeedURL（latest/download/appcast.xml）と本番の鍵で Rust 版が次の版に上がれることを
# 確かめるため、最新のリリース（Electron 版）に、ベータの appcast.xml を資産として足す。electron-updater は
# appcast.xml を読まないので、Electron 版の利用者には影響がない（段階 0 と更新の連鎖の試験で確かめた）。
# 切り替えのリリースが最新になれば、そちらの appcast.xml が読まれる。足した資産は、切り替えの後に消してよい。
#
# 使い方:
#   scripts/release/beta-feed.sh attach --repo OWNER/NAME
#     v<版>（ベータ）の appcast.xml（$SNIPDIFF_APPCAST_PATH）を、最新のリリースに足す。次を確かめてから足す。
#     - 最新のリリースが、直前の Electron 版（config.sh の SNIPDIFF_ELECTRON_LAST_VERSION）である
#       （切り替えの後の Rust 版の appcast.xml を、ベータで上書きしないため）
#     - Rust 版の正式版を一度も出していない（切り替えを戻して最新のリリースが Electron 版に戻った後に、
#       切り替えの版より大きいベータを足すと、Rust 版の正式版の利用者にベータが届くため）
#     - v<版> が公開済みのプレリリースである
#     - appcast の item が 1 つで、その版が v<版> と同じで、enclosure が v<版> の zip（鍵を替えた版から後は DMG）だけを指す
#       （item の版は既存のどの版よりも大きく作るので、後から出す切り替えのリリースより必ず小さい）
#     - すでに足した appcast.xml があれば、その版より大きい（ベータの利用者を古い版へ戻さないため）
#     足した後、latest/download/appcast.xml がこの appcast になるまで待つ。足した資産の名前・sha256・日時・
#     目的を出力し、GITHUB_STEP_SUMMARY があればそこにも書く（運用文書に写すため）。
#   scripts/release/beta-feed.sh stand-in-electron --repo OWNER/NAME --zip FILE --yml FILE
#     検証用リポジトリに、直前の Electron 版の代わりのリリースを最新として作る（attach の試験のため。
#     中身は本番の Electron 版の zip と latest-mac.yml）。本番のリポジトリには使えない
#   scripts/release/beta-feed.sh delete-stand-in --repo OWNER/NAME
#     上の代わりのリリースとタグを消す。なければ何もしない。本番のリポジトリには使えない
# 環境変数: GH_TOKEN（配信先に書けるトークン）、SNIPDIFF_VERSION ほか（config.sh を参照）
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/../config.sh"
# shellcheck source=scripts/release/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

command="${1:-}"
shift || true
repo=""
zip=""
yml=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --repo) repo="$2"; shift 2 ;;
        --zip) zip="$2"; shift 2 ;;
        --yml) yml="$2"; shift 2 ;;
        *)
            echo "不明な引数: $1" >&2
            exit 2
            ;;
    esac
done
: "${repo:?--repo を渡す}"
electron_tag="v$SNIPDIFF_ELECTRON_LAST_VERSION"

appcast_field() {
    xmllint --xpath "$2" "$1" 2>/dev/null || true
}

case "$command" in
    attach)
        tag="v$SNIPDIFF_VERSION"
        appcast="$SNIPDIFF_APPCAST_PATH"
        latest="$(latest_tag)"
        if [[ "$latest" != "$electron_tag" ]]; then
            echo "最新のリリースが直前の Electron 版（${electron_tag}）でない（今: ${latest:-なし}）。足さない" >&2
            exit 1
        fi
        # 切り替えを戻すと、最新のリリースは Electron 版に戻る。その後に出すベータは切り替えのリリースより
        # 大きいので、ここで足すと、Rust 版の正式版の利用者にベータが更新として届く。正式版を一度でも
        # 出したら、ベータの appcast は足さない。
        stable_tags="$(stable_rust_tags)"
        if [[ -n "$stable_tags" ]]; then
            echo "Rust 版の正式版（$(tr '\n' ' ' <<<"$stable_tags")）を出したことがあるので、足さない" >&2
            exit 1
        fi
        release_state="$(gh release view "$tag" -R "$repo" --json isPrerelease,isDraft -q '"\(.isPrerelease) \(.isDraft)"')"
        if [[ "$release_state" != "true false" ]]; then
            echo "${tag} が公開済みのプレリリースでない（isPrerelease isDraft: ${release_state}）" >&2
            exit 1
        fi
        items="$(appcast_field "$appcast" 'count(//item)')"
        item_version="$(appcast_field "$appcast" 'string(//item/*[local-name()="version"])')"
        enclosures="$(appcast_field "$appcast" 'count(//enclosure)')"
        enclosure_url="$(appcast_field "$appcast" 'string(//enclosure/@url)')"
        # Sparkle の鍵を替えた版から後は、enclosure は DMG を指す（config.sh の SNIPDIFF_APPCAST_ENCLOSURE）。
        case "$SNIPDIFF_APPCAST_ENCLOSURE" in
            dmg) archive_name="$SNIPDIFF_DMG_NAME" ;;
            *) archive_name="$SNIPDIFF_ZIP_NAME" ;;
        esac
        expected_url="https://github.com/$repo/releases/download/$tag/$archive_name"
        if [[ "$items" != 1 || "$enclosures" != 1 ]]; then
            echo "appcast の item と enclosure は 1 つずつにする（item ${items}、enclosure ${enclosures}）" >&2
            exit 1
        fi
        if [[ "$item_version" != "$SNIPDIFF_BUNDLE_VERSION" ]]; then
            echo "appcast の版（${item_version}）が ${SNIPDIFF_BUNDLE_VERSION} でない" >&2
            exit 1
        fi
        if [[ "$enclosure_url" != "$expected_url" ]]; then
            echo "appcast の enclosure が ${expected_url} でない: $enclosure_url" >&2
            exit 1
        fi
        # すでに足した appcast があれば、取れなかったときは止める（取り違えて新しいベータを古い版で
        # 上書きしないため）。
        electron_assets="$(gh release view "$electron_tag" -R "$repo" --json assets -q '.assets[].name')"
        if grep -qx 'appcast.xml' <<<"$electron_assets"; then
            current="$(mktemp)"
            gh release download "$electron_tag" -R "$repo" -p appcast.xml -O "$current" --clobber
            current_version="$(appcast_field "$current" 'string(//item/*[local-name()="version"])')"
            rm -f "$current"
            if [[ -z "$current_version" ]]; then
                echo "すでに足した appcast の版を読めない" >&2
                exit 1
            fi
            highest="$(printf '%s\n%s\n' "$current_version" "$item_version" | sort -V | tail -n 1)"
            if [[ "$current_version" == "$item_version" || "$highest" != "$item_version" ]]; then
                echo "すでに足した appcast の版（${current_version}）より大きくない: $item_version" >&2
                exit 1
            fi
            echo "すでに足した appcast（${current_version}）を置き換える"
        fi
        gh release upload "$electron_tag" -R "$repo" --clobber "$appcast"
        deadline=$((SECONDS + 300))
        fetched="$(mktemp)"
        until curl -fsSL -o "$fetched" "https://github.com/$repo/releases/latest/download/appcast.xml" 2>/dev/null &&
            cmp -s "$fetched" "$appcast"; do
            if ((SECONDS > deadline)); then
                rm -f "$fetched"
                echo "latest/download/appcast.xml がベータの appcast にならない" >&2
                exit 1
            fi
            sleep 5
        done
        rm -f "$fetched"
        record="$(
            cat <<EOF
### ベータの appcast を最新のリリースに足した

| 項目 | 値 |
|---|---|
| リポジトリ | $repo |
| 足した先 | $electron_tag |
| 資産の名前 | appcast.xml |
| sha256 | $(shasum -a 256 "$appcast" | awk '{ print $1 }') |
| 日時（UTC） | $(date -u '+%Y-%m-%dT%H:%M:%SZ') |
| 指す版 | ${tag}（プレリリース） |
| 目的 | 本番の appcast と鍵で、ベータが次の版に上がれることを確かめる |

切り替えのリリースが最新になった後は、この資産を消してよい。
EOF
        )"
        echo "$record"
        if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
            echo "$record" >>"$GITHUB_STEP_SUMMARY"
        fi
        ;;
    stand-in-electron)
        if [[ "$repo" == "$release_production_repo" ]]; then
            echo "本番のリポジトリには使えない" >&2
            exit 2
        fi
        : "${zip:?--zip を渡す}"
        : "${yml:?--yml を渡す}"
        gh release create "$electron_tag" -R "$repo" --latest \
            --title "${SNIPDIFF_ELECTRON_LAST_VERSION}（試験用の代わり）" \
            --notes "リリースの試験で、直前の Electron 版の代わりに置いたリリースです。使わないでください。" \
            "$zip" "$yml"
        deadline=$((SECONDS + 300))
        until [[ "$(latest_tag)" == "$electron_tag" ]]; do
            if ((SECONDS > deadline)); then
                echo "/releases/latest が ${electron_tag} を指さない" >&2
                exit 1
            fi
            sleep 5
        done
        echo "作った: ${repo} ${electron_tag}（直前の Electron 版の代わり）"
        ;;
    delete-stand-in)
        delete_release "$electron_tag"
        ;;
    *)
        echo "使い方: scripts/release/beta-feed.sh attach|stand-in-electron|delete-stand-in --repo OWNER/NAME ..." >&2
        exit 2
        ;;
esac
