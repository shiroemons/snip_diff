#!/bin/bash
# 台本のビルド（feature e2e-driver）の実行ファイルを、既存のアイコン（resources/icon.icns）付きの .app に
# 包む。Dock に出るアイコンを製品と同じにするため。製品と同じく Info.plist の CFBundleIconFile で指定する。
#
# 使い方: scripts/bench/e2e-app.sh <実行ファイル> [CFBundleName]
#   target/e2e/<CFBundleName>.app に包み、その中の実行ファイルのパスを出力する。そのパスで直接起動すると、
#   環境変数を渡したまま .app として動く（open は --env を付けたものしか渡さない）。
#   起動した .app は macOS にアプリとして登録されるので、毎回同じ場所に作り、登録が増えないようにする。
# 環境変数:
#   E2E_SPARKLE  1 なら Sparkle を入れる（既定は入れない）。Sparkle のありとなしで、起動とアイドルの時間と
#                メモリを比べるため（計画書の段階 0）。CFBundleName の既定は SnipDiffE2ESparkle になり、
#                識別子も分ける。製品の普段の起動と同じく、最後の確認から間がない状態にして、起動のたびの
#                確認を起こさない。配信先は手元の閉じたポートにし、外には問い合わせない。
#                Sparkle の記録は、この識別子の UserDefaults にだけ書かれる。
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
exe=$1
sparkle=${E2E_SPARKLE:-0}
if [ "$sparkle" = 1 ]; then
  name=${2:-SnipDiffE2ESparkle}
  identifier=dev.local.snipdiff-e2e-bench-sparkle
else
  name=${2:-SnipDiffE2E}
  identifier=dev.local.snipdiff-e2e-bench
fi
app=$repo/target/e2e/$name.app
inner=$app/Contents/MacOS/SnipDiff

# 動いている .app の実行ファイルを上書きすると、そのアプリが落ちることがある。同じ中身なら使い回し、
# 違う中身なら止める。
if pgrep -f -x -- "$inner" > /dev/null; then
  if cmp -s "$exe" "$inner"; then
    echo "$inner"
    exit 0
  fi
  echo "$app が動いているので、作り直せない。閉じてからもう一度実行する" >&2
  exit 1
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$exe" "$inner"
cp "$repo/resources/icon.icns" "$app/Contents/Resources/icon.icns"
# 版と言語（日本語）は製品と同じにする。アプリについてのパネルや、システムが足すメニューの項目を、
# 製品と同じ見え方で手動確認するため。
# shellcheck source=scripts/config.sh
. "$repo/scripts/config.sh"
sparkle_keys=""
if [ "$sparkle" = 1 ]; then
  "$repo/scripts/fetch-sparkle.sh" >&2
  mkdir -p "$app/Contents/Frameworks"
  ditto "$SPARKLE_DIR/Sparkle.framework" "$app/Contents/Frameworks/Sparkle.framework"
  # XPCServices を除いたので、元の署名は合わない。製品と同じ順（内側から）で ad-hoc に署名し直す。
  framework=$app/Contents/Frameworks/Sparkle.framework
  version_dir=$(sparkle_version_dir "$framework")
  codesign --force --sign - "$version_dir/Autoupdate" >&2
  codesign --force --sign - "$version_dir/Updater.app" >&2
  codesign --force --sign - "$framework" >&2
  # 鍵は形だけのもの。配信先に届かないので、検証に使われることはない。
  sparkle_keys="  <key>SUFeedURL</key><string>https://127.0.0.1:9/appcast.xml</string>
  <key>SUPublicEDKey</key><string>$(head -c 32 /dev/urandom | base64)</string>
  <key>SUEnableAutomaticChecks</key><true/>
  <key>SUScheduledCheckInterval</key><integer>43200</integer>
  <key>SUAllowsAutomaticUpdates</key><false/>"
  defaults write "$identifier" SUHasLaunchedBefore -bool true
  defaults write "$identifier" SULastCheckTime -date "$(date -u '+%Y-%m-%d %H:%M:%S +0000')"
fi
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>ja</string>
  <key>CFBundleLocalizations</key><array><string>ja</string></array>
  <key>CFBundleExecutable</key><string>SnipDiff</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundleIdentifier</key><string>$identifier</string>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$SNIPDIFF_VERSION</string>
  <key>CFBundleVersion</key><string>$SNIPDIFF_BUNDLE_VERSION</string>
  <key>NSHighResolutionCapable</key><true/>
$sparkle_keys
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist" > /dev/null
echo "$inner"
