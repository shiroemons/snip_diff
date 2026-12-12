#!/usr/bin/env bash
# shellcheck disable=SC2034  # source される側の変数なので、このファイル内では未使用に見える
# 配布スクリプトの共通設定。source して使う。
#
# 版番号と最小 OS はここ 1 か所に置き、Info.plist（CFBundleShortVersionString・CFBundleVersion）、
# latest-mac.yml の version、appcast.xml の sparkle:version・sparkle:shortVersionString を
# すべてこの値から作る。値がずれると、Squirrel（electron-updater）と Sparkle のどちらかが
# 更新を見つけられなくなったり、同じ版を繰り返し配ったりするため。
# このファイルは副作用を持たない（set -e などの設定は呼び出し側に任せる）。

# --- 版番号（0 埋めなしの CalVer。Electron 版の 2026.10.1 より大きくする）---
# 検証用ビルドでは環境変数で上書きする（更新の連鎖の試験に、小さい版と次の版が要るため）。
SNIPDIFF_VERSION="${SNIPDIFF_VERSION:-2026.11.0}"
# CFBundleVersion。Sparkle は sparkle:version とこの値を比べる。CalVer のまま同じ値にして、
# 版の食い違いが起きる余地をなくす。
SNIPDIFF_BUNDLE_VERSION="${SNIPDIFF_BUNDLE_VERSION:-$SNIPDIFF_VERSION}"
# 直前の Electron 版。Rust 版の版番号はこれより大きくし、新しい版はこの版の designated requirement で検証できる
# ようにする。
SNIPDIFF_ELECTRON_LAST_VERSION="2026.10.1"

# --- 最小 OS ---
# Info.plist の LSMinimumSystemVersion と appcast の sparkle:minimumSystemVersion はこちら。
SNIPDIFF_MIN_MACOS="13.0"
# latest-mac.yml の minimumSystemVersion は Darwin の版（macOS 13 = Darwin 22）で書く現行の書式。
SNIPDIFF_MIN_DARWIN="22.0.0"

# --- 識別 ---
SNIPDIFF_APP_NAME="SnipDiff"
SNIPDIFF_BUNDLE_ID="com.snipdiff.app"

# --- 配信先 ---
# 検証用ビルドでは、検証用リポジトリの URL に差し替える。
SNIPDIFF_FEED_URL="${SNIPDIFF_FEED_URL:-https://github.com/shiroemons/snip_diff/releases/latest/download/appcast.xml}"
# appcast の enclosure に入れる、最終 zip の絶対 URL の置き場。タグは v<版>。
SNIPDIFF_RELEASE_BASE_URL="${SNIPDIFF_RELEASE_BASE_URL:-https://github.com/shiroemons/snip_diff/releases/download/v${SNIPDIFF_VERSION}}"
# 本番の Sparkle の公開鍵（EdDSA）。秘密鍵は、承認者のいる environment の secret にだけ置く（設計書 12 章）。
# 公開鍵はリポジトリに置き、差し替えを履歴で追えるようにする。秘密鍵との組は、verify-migration.sh が
# Info.plist の公開鍵で appcast の署名を検証して確かめる。
SNIPDIFF_SPARKLE_PUBLIC_KEY="rqt9vNw2VsQwViCBa8uWJ5uuFSQCoaxMUI/K8Zk5SEs="
# appcast の enclosure（Sparkle が取る更新の資産）。通常は latest-mac.yml と同じ zip。
# Info.plist で SUVerifyUpdateBeforeExtraction を有効にしているので、Sparkle は EdDSA の鍵の交換を、Developer ID で
# 署名した DMG でしか受け付けない（設計書 12 章）。鍵を替えたら、新しい公開鍵と一緒に既定を dmg に変え、その後も
# 戻さない。zip に戻すと、鍵を替えた版を飛ばした古い鍵の利用者は、新しい鍵の zip を受け付けず更新が止まる。
SNIPDIFF_APPCAST_ENCLOSURE="${SNIPDIFF_APPCAST_ENCLOSURE:-zip}"

# --- Sparkle（cargo の管理外なので、版と sha256 をここで固定する）---
# 上げるときは Renovate の通知を受けて、この 2 行を更新し、段階 0 の試験をやり直す
# （extern_class! はメソッドの署名のずれを型で検出できないため）。
SPARKLE_VERSION="2.10.1"
SPARKLE_SHA256="1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27"

# --- 場所 ---
SNIPDIFF_REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# 出力は target/ の下（.gitignore 済み）。
SNIPDIFF_OUT_DIR="${SNIPDIFF_OUT_DIR:-$SNIPDIFF_REPO_ROOT/target/package}"
# Sparkle のキャッシュはリポジトリの外に置く。
SNIPDIFF_CACHE_DIR="${SNIPDIFF_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/snipdiff-build}"
SPARKLE_DIR="$SNIPDIFF_CACHE_DIR/sparkle-$SPARKLE_VERSION"

# --- 成果物の名前（現行の electron-builder と同じ）---
SNIPDIFF_APP_PATH="$SNIPDIFF_OUT_DIR/$SNIPDIFF_APP_NAME.app"
SNIPDIFF_ZIP_NAME="$SNIPDIFF_APP_NAME-$SNIPDIFF_VERSION-universal-mac.zip"
SNIPDIFF_DMG_NAME="$SNIPDIFF_APP_NAME-$SNIPDIFF_VERSION-universal.dmg"
SNIPDIFF_ZIP_PATH="$SNIPDIFF_OUT_DIR/$SNIPDIFF_ZIP_NAME"
SNIPDIFF_DMG_PATH="$SNIPDIFF_OUT_DIR/$SNIPDIFF_DMG_NAME"
SNIPDIFF_LATEST_YML_PATH="$SNIPDIFF_OUT_DIR/latest-mac.yml"
SNIPDIFF_APPCAST_PATH="$SNIPDIFF_OUT_DIR/appcast.xml"

# sha512 を base64 で出す（electron-updater の latest-mac.yml と同じ形式）。
sha512_base64() {
    openssl dgst -sha512 -binary "$1" | base64 | tr -d '\n'
}

# ファイルのバイト数。
file_size() {
    stat -f %z "$1"
}

# Sparkle.framework の実体のディレクトリ（Versions/B など）。
# シンボリックリンクの先を明示するのは、署名をリンク経由でなく実体に対して行うため。
sparkle_version_dir() {
    local framework="$1" current
    current="$(readlink "$framework/Versions/Current")"
    printf '%s/Versions/%s\n' "$framework" "$current"
}

# 公証とステープル。認証情報が環境変数で渡されたときだけ行い、なければ行わなかったと明示する。
# 既存の CI シークレットの名前（APPLE_ID・APPLE_APP_SPECIFIC_PASSWORD・APPLE_TEAM_ID）に合わせる。
notarize_and_staple() {
    local target="$1" submit_path="$1" tmp_zip=""
    if [[ -z "${APPLE_ID:-}" || -z "${APPLE_APP_SPECIFIC_PASSWORD:-}" || -z "${APPLE_TEAM_ID:-}" ]]; then
        echo "公証を行わなかった（APPLE_ID・APPLE_APP_SPECIFIC_PASSWORD・APPLE_TEAM_ID が未設定）: $target"
        return 0
    fi
    if [[ -d "$target" ]]; then
        # notarytool は .app を直接受け取れないので、提出用に zip にする。
        tmp_zip="$(mktemp -d)/submit.zip"
        ditto -c -k --keepParent "$target" "$tmp_zip"
        submit_path="$tmp_zip"
    fi
    echo "公証を提出する: $target"
    xcrun notarytool submit "$submit_path" \
        --apple-id "$APPLE_ID" \
        --password "$APPLE_APP_SPECIFIC_PASSWORD" \
        --team-id "$APPLE_TEAM_ID" \
        --wait
    if [[ -n "$tmp_zip" ]]; then
        rm -f "$tmp_zip"
        rmdir "$(dirname "$tmp_zip")"
    fi
    xcrun stapler staple "$target"
    xcrun stapler validate "$target"
}
