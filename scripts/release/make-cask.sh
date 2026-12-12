#!/usr/bin/env bash
# Homebrew cask（shiroemons/homebrew-tap の Casks/snip-diff.rb）を作る（設計書 14 章）。
#
# Electron 版の release.yml が作っていた cask に、auto_updates true を足す。アプリが Sparkle で自分を
# 更新するので、brew upgrade が同じ更新を二重に行わないようにするため。zap の対象は Electron 版と同じ。
#
# 使い方: scripts/release/make-cask.sh
# 環境変数: SNIPDIFF_VERSION ほか（config.sh を参照）
# 出力: $SNIPDIFF_OUT_DIR/snip-diff.rb
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/../config.sh"

if [[ ! -f "$SNIPDIFF_DMG_PATH" ]]; then
    echo "ファイルがない: $SNIPDIFF_DMG_PATH" >&2
    exit 1
fi
sha256="$(shasum -a 256 "$SNIPDIFF_DMG_PATH" | awk '{ print $1 }')"
cask="$SNIPDIFF_OUT_DIR/snip-diff.rb"

# url は Homebrew の流儀どおり #{version} で書く（版を 1 か所にするため）。DMG の名前は config.sh と同じ形。
cat >"$cask" <<EOF
cask "snip-diff" do
  version "$SNIPDIFF_VERSION"
  sha256 "$sha256"

  url "https://github.com/shiroemons/snip_diff/releases/download/v#{version}/$SNIPDIFF_APP_NAME-#{version}-universal.dmg"
  name "$SNIPDIFF_APP_NAME"
  desc "GitHub-like diff viewer for unsaved text"
  homepage "https://github.com/shiroemons/snip_diff"

  livecheck do
    url :url
    strategy :github_latest
  end

  auto_updates true
  depends_on macos: :ventura

  app "$SNIPDIFF_APP_NAME.app"

  zap trash: [
    "~/Library/Application Support/SnipDiff",
    "~/Library/Preferences/com.snipdiff.app.plist",
    "~/Library/Saved Application State/com.snipdiff.app.savedState",
  ]
end
EOF
ruby -c "$cask" >/dev/null
echo "作った: $cask"
