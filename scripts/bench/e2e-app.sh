#!/bin/bash
# 台本のビルド（feature e2e-driver）の実行ファイルを、既存のアイコン（resources/icon.icns）付きの .app に
# 包む。Dock に出るアイコンを製品と同じにするため。アプリの中でアイコンを差し替えると、計測用のビルドだけ
# メモリの値が変わるので、製品と同じく Info.plist の CFBundleIconFile で指定する。
#
# 使い方: scripts/bench/e2e-app.sh <実行ファイル> <.app のパス> [CFBundleName]
#   包んだ .app の中の実行ファイルのパスを出力する。そのパスで直接起動すると、環境変数を渡したまま
#   .app として動く（open は環境変数を渡さない）。Sparkle は入れない。
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
exe=$1
app=$2
name=${3:-SnipDiffE2E}

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$exe" "$app/Contents/MacOS/SnipDiff"
cp "$repo/resources/icon.icns" "$app/Contents/Resources/icon.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>SnipDiff</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundleIdentifier</key><string>dev.local.snipdiff-e2e-bench</string>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist" > /dev/null
echo "$app/Contents/MacOS/SnipDiff"
