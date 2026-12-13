#!/usr/bin/env bash
# 配布用の DMG を hdiutil で作る。配置は現行と同じ（アプリ x130,y220、Applications のリンク x410,y220）。
#
# 使い方: scripts/make-dmg.sh [path/to/SnipDiff.app]
# 環境変数:
#   SNIPDIFF_DMG_LAYOUT=0  Finder を使うアイコン配置を飛ばす（Finder の自動操作の許可がない環境向け）
# 出力: $SNIPDIFF_OUT_DIR/SnipDiff-<ver>-universal.dmg（署名・公証は sign-notarize.sh dmg）
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

app="${1:-$SNIPDIFF_APP_PATH}"
volume_name="$SNIPDIFF_APP_NAME $SNIPDIFF_VERSION"

# run_hdiutil <引数>...: hdiutil を、失敗したら間を置いて 5 回までやり直す。macOS 13 以降、作ったばかりの
# イメージを XProtect や Spotlight が読んでいる間は、create や detach が "Resource busy" で失敗することがある
# （GitHub の macOS ランナーでよく起きる）。-quiet は標準エラーまで閉じて失敗の理由が残らないので使わず、
# 標準出力だけを捨てる。
run_hdiutil() {
    local attempt
    for attempt in 1 2 3 4 5; do
        if hdiutil "$@" >/dev/null; then
            return 0
        fi
        echo "hdiutil $1 が失敗した（${attempt} 回目）" >&2
        sleep $((attempt * 3))
    done
    return 1
}

work="$(mktemp -d)"
# Finder がボリューム名で見つけられるよう、標準の /Volumes に載せる（-nobrowse は付けない）。
mount_point="/Volumes/$volume_name"
rw_dmg="$work/rw.dmg"
attached=0
cleanup() {
    if [[ "$attached" -eq 1 ]]; then
        hdiutil detach "$mount_point" -quiet -force || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT

staging="$work/staging"
mkdir -p "$staging"
ditto "$app" "$staging/$SNIPDIFF_APP_NAME.app"
ln -s /Applications "$staging/Applications"

# 書き込み可能な DMG を作り、Finder でアイコンの位置を決めてから、圧縮して読み取り専用にする。
# 位置は .DS_Store に保存されるので、Finder を経由しないと配置を決められない。
# やり直したときに途中のファイルが残っていても失敗しないよう、-ov で上書きする。
run_hdiutil create -ov -srcfolder "$staging" -volname "$volume_name" -fs HFS+ -format UDRW "$rw_dmg"
run_hdiutil attach -noverify -noautoopen -mountpoint "$mount_point" "$rw_dmg"
attached=1

if [[ "${SNIPDIFF_DMG_LAYOUT:-1}" == "1" ]]; then
    # Finder が応答しない環境でスクリプトごと止まらないよう、時間を区切り、失敗は配置なしで続ける。
    layout_status=0
    # macOS には timeout コマンドがないので、見張り役をバックグラウンドに置く。
    osascript <<EOF &
tell application "Finder"
    tell disk "$volume_name"
        open
        set current view of container window to icon view
        set toolbar visible of container window to false
        set statusbar visible of container window to false
        set the bounds of container window to {100, 100, 640, 480}
        set viewOptions to the icon view options of container window
        set arrangement of viewOptions to not arranged
        set icon size of viewOptions to 80
        set position of item "$SNIPDIFF_APP_NAME.app" of container window to {130, 220}
        set position of item "Applications" of container window to {410, 220}
        close
        update without registering applications
        delay 1
    end tell
end tell
EOF
    osascript_pid=$!
    (
        sleep 60
        kill "$osascript_pid" 2>/dev/null || true
    ) &
    watchdog_pid=$!
    wait "$osascript_pid" || layout_status=$?
    kill "$watchdog_pid" 2>/dev/null || true
    wait "$watchdog_pid" 2>/dev/null || true
    if [[ "$layout_status" -ne 0 ]]; then
        echo "警告: Finder でのアイコン配置に失敗した（終了コード ${layout_status}）。配置なしの DMG になる" >&2
    fi
    sync
fi

run_hdiutil detach "$mount_point"
attached=0

run_hdiutil convert "$rw_dmg" -ov -format UDZO -imagekey zlib-level=9 -o "$SNIPDIFF_DMG_PATH"
echo "作った: $SNIPDIFF_DMG_PATH"
