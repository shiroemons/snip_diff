#!/usr/bin/env bash
# snipdiff-mac をビルドして SnipDiff.app を組み立てる（署名はしない。署名は sign-notarize.sh）。
#
# 使い方: scripts/build-app.sh [--arm64-only]
#   --arm64-only  aarch64 だけを作る（動作確認を速く回すための近道。配布には使わない）
# 環境変数:
#   SPARKLE_PUBLIC_ED_KEY  Info.plist の SUPublicEDKey に入れる公開鍵（EdDSA）。未設定なら空のまま警告する
#   SNIPDIFF_FEED_URL      SUFeedURL（検証用ビルドで差し替える）
#   SNIPDIFF_VERSION ほか   config.sh を参照
# 出力: $SNIPDIFF_OUT_DIR/SnipDiff.app
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

arm64_only=0
for arg in "$@"; do
    case "$arg" in
        --arm64-only) arm64_only=1 ;;
        *)
            echo "不明な引数: $arg" >&2
            exit 2
            ;;
    esac
done

cd "$SNIPDIFF_REPO_ROOT"

# 配布の最小 OS。.cargo/config.toml に書く方針（設計書 14 章）だが、スクリプト単体でも
# 同じ値でビルドされるようにここでも指定する。
export MACOSX_DEPLOYMENT_TARGET="$SNIPDIFF_MIN_MACOS"

"$SNIPDIFF_REPO_ROOT/scripts/fetch-sparkle.sh"

targets=(aarch64-apple-darwin)
if [[ "$arm64_only" -eq 0 ]]; then
    targets+=(x86_64-apple-darwin)
fi

installed="$(rustup target list --installed)"
for target in "${targets[@]}"; do
    if ! grep -qx "$target" <<<"$installed"; then
        rustup target add "$target"
    fi
    # --locked: Cargo.lock と食い違うビルドを配布物にしない。
    cargo build --locked -p snipdiff-mac --profile dist --target "$target"
done

binaries=()
for target in "${targets[@]}"; do
    binaries+=("target/$target/dist/$SNIPDIFF_APP_NAME")
done

rm -rf "$SNIPDIFF_APP_PATH"
mkdir -p "$SNIPDIFF_APP_PATH/Contents/MacOS" \
    "$SNIPDIFF_APP_PATH/Contents/Resources" \
    "$SNIPDIFF_APP_PATH/Contents/Frameworks"

if [[ "${#binaries[@]}" -eq 1 ]]; then
    cp "${binaries[0]}" "$SNIPDIFF_APP_PATH/Contents/MacOS/$SNIPDIFF_APP_NAME"
else
    lipo -create "${binaries[@]}" -output "$SNIPDIFF_APP_PATH/Contents/MacOS/$SNIPDIFF_APP_NAME"
fi

cp resources/icon.icns "$SNIPDIFF_APP_PATH/Contents/Resources/icon.icns"

public_key="${SPARKLE_PUBLIC_ED_KEY:-}"
if [[ -z "$public_key" ]]; then
    echo "警告: SPARKLE_PUBLIC_ED_KEY が未設定。SUPublicEDKey が空の .app は更新できない（配布には使わない）" >&2
fi

# 置き換えの値に & や / が入ると sed が壊れるので、区切りに | を使い、& をエスケープする。
escape_sed() {
    printf '%s' "$1" | sed -e 's/[&|\\]/\\&/g'
}
sed \
    -e "s|@SHORT_VERSION@|$(escape_sed "$SNIPDIFF_VERSION")|g" \
    -e "s|@BUNDLE_VERSION@|$(escape_sed "$SNIPDIFF_BUNDLE_VERSION")|g" \
    -e "s|@MIN_MACOS@|$(escape_sed "$SNIPDIFF_MIN_MACOS")|g" \
    -e "s|@FEED_URL@|$(escape_sed "$SNIPDIFF_FEED_URL")|g" \
    -e "s|@PUBLIC_ED_KEY@|$(escape_sed "$public_key")|g" \
    packaging/Info.plist.in >"$SNIPDIFF_APP_PATH/Contents/Info.plist"
plutil -lint "$SNIPDIFF_APP_PATH/Contents/Info.plist"

# ditto はフレームワークのシンボリックリンク（Versions/Current など）を保つ。cp -R でも保たれるが、
# 拡張属性やリソースフォークの扱いまで含めて macOS 標準の ditto に揃える。
ditto "$SPARKLE_DIR/Sparkle.framework" "$SNIPDIFF_APP_PATH/Contents/Frameworks/Sparkle.framework"

# Electron 版の Squirrel は、置き換えた後のアプリの中の Squirrel.framework/Resources/ShipIt に、アプリの起動を
# 任せる（packaging/squirrel-shim/ShipIt）。.framework のフォルダーは codesign が入れ子のバンドルとして
# 扱うので、実行ファイルのない最小のフレームワークの形にする。
squirrel="$SNIPDIFF_APP_PATH/Contents/Frameworks/Squirrel.framework"
mkdir -p "$squirrel/Versions/A/Resources"
cp packaging/squirrel-shim/Info.plist packaging/squirrel-shim/ShipIt "$squirrel/Versions/A/Resources/"
chmod 755 "$squirrel/Versions/A/Resources/ShipIt"
ln -s A "$squirrel/Versions/Current"
ln -s Versions/Current/Resources "$squirrel/Resources"

echo "組み立てた: $SNIPDIFF_APP_PATH"
lipo -archs "$SNIPDIFF_APP_PATH/Contents/MacOS/$SNIPDIFF_APP_NAME"
