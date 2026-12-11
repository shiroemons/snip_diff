#!/bin/bash
# 台本のビルド（feature e2e-driver）の実行ファイルを、既存のアイコン（resources/icon.icns）付きの .app に
# 包む。Dock に出るアイコンを製品と同じにするため。製品と同じく Info.plist の CFBundleIconFile で指定する。
#
# 使い方: scripts/bench/e2e-app.sh <実行ファイル> [CFBundleName]
#   target/e2e/<CFBundleName>.app に包み、その中の実行ファイルのパスを出力する。そのパスで直接起動すると、
#   環境変数を渡したまま .app として動く（open は --env を付けたものしか渡さない）。Sparkle は入れない。
#   起動した .app は macOS にアプリとして登録されるので、毎回同じ場所に作り、登録が増えないようにする。
set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
exe=$1
name=${2:-SnipDiffE2E}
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
echo "$inner"
