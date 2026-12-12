#!/usr/bin/env bash
# /Applications で動いている Rust 版の 1 つ目から、Sparkle の標準の画面で 2 つ目へ更新する（設計書 13 章）。
#
# 使い方: scripts/update-chain/sparkle-update.sh [--no-welcome] [--to 版]
#   --no-welcome  Electron 版から上がっていない起動（案内のシートが出ない）。DMG から入れた利用者と同じ
#   --to 版       上がる先の版（既定は RUST_V2）。鍵の交換の予行で、3 つ目と 4 つ目へ上げるときに使う
# 前提: 今の版が /Applications で起動していて、上がる先の版を指す appcast.xml が最新のリリースにある。
#
# 利用者と同じ操作をする: 案内のシートを閉じる → SnipDiff > 更新を確認… → 「アップデートをインストール」→
# 「インストールして再起動」。Info.plist で自動の更新を許していない（SUAllowsAutomaticUpdates が false）ので、
# 画面の操作なしには更新されない。操作は System Events で行う（GitHub のランナーは osascript に
# アクセシビリティの許可を与えている）。
# ボタンの名前は、日本語と英語の両方で探す。Sparkle の表示の言語は、システムの言語とアプリの対応言語の
# 組み合わせで決まるため。
set -euo pipefail

# shellcheck source=scripts/update-chain/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

# click_button <名前>...: SnipDiff のウィンドウかシートから、名前のどれかのボタンを探して押す。
# 押したら "clicked <名前>"、なければ "not-found" を出す。ウィンドウの直下で見つからなければ、
# 入れ子の中まで探す。
click_button() {
    osascript - "$@" <<'APPLESCRIPT'
on run argv
    tell application "System Events"
        if not (exists process "SnipDiff") then return "no-process"
        tell process "SnipDiff"
            set targets to {}
            repeat with w in windows
                set end of targets to w
                try
                    repeat with s in sheets of w
                        set end of targets to s
                    end repeat
                end try
            end repeat
            repeat with t in targets
                repeat with wanted in argv
                    try
                        click button (wanted as text) of t
                        return "clicked " & (wanted as text)
                    end try
                end repeat
            end repeat
            repeat with t in targets
                try
                    repeat with e in (entire contents of t)
                        try
                            if (role of e) is "AXButton" and (name of e as text) is in argv then
                                click e
                                return "clicked " & (name of e as text)
                            end if
                        end try
                    end repeat
                end try
            end repeat
        end tell
    end tell
    return "not-found"
end run
APPLESCRIPT
}

# click_app_menu_item <名前>: アプリのメニュー（SnipDiff）の項目を押す。押せたら "clicked"、
# 項目がない・押せない状態なら "no-item" か "disabled" を出す。メニューバーの 1 番目はアップルメニューで、
# 2 番目がアプリのメニュー。
# AppleScript の本文は ASCII だけで書き、日本語は引数で渡す（標準入力から読む本文の文字コードに頼らないため）。
click_app_menu_item() {
    osascript - "$1" <<'APPLESCRIPT'
on run argv
    set itemName to item 1 of argv
    tell application "System Events"
        if not (exists process "SnipDiff") then return "no-process"
        tell process "SnipDiff"
            set frontmost to true
            set appMenu to menu 1 of menu bar item 2 of menu bar 1
            if not (exists menu item itemName of appMenu) then return "no-item"
            if not (enabled of menu item itemName of appMenu) then return "disabled"
            click menu item itemName of appMenu
            return "clicked"
        end tell
    end tell
end run
APPLESCRIPT
}

# until_clicked <秒> <説明> <コマンド>...: コマンドが "clicked" で始まる結果を出すまで繰り返す。
until_clicked() {
    local limit="$1" label="$2" deadline result
    shift 2
    deadline=$((SECONDS + limit))
    while true; do
        result="$("$@" 2>&1 || true)"
        if [[ "$result" == clicked* ]]; then
            echo "${label}: ${result}"
            return 0
        fi
        if ((SECONDS > deadline)); then
            fail "${limit} 秒たっても${label}ができない（最後の結果: ${result}）"
        fi
        sleep 2
    done
}

welcome=1
to_version="$RUST_V2"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-welcome) welcome=0; shift ;;
        --to) to_version="$2"; shift 2 ;;
        *)
            echo "不明な引数: $1" >&2
            exit 2
            ;;
    esac
done

if [[ "$welcome" -eq 1 ]]; then
    # Electron 版から上がった最初の起動なので、案内のシートが出る。閉じるまで Sparkle は始まらない。
    until_clicked 90 "案内のシートを閉じる" click_button "OK"
    wait_defaults MigrationWelcomed 1 10
    screenshot "sparkle-0-welcome-closed"
fi

# Sparkle が始まるまで、更新を確認… は押せない。
until_clicked 120 "更新を確認…を押す" click_app_menu_item "更新を確認…"
until_clicked 180 "アップデートをインストールを押す" click_button "アップデートをインストール" "Install Update"
screenshot "sparkle-1-install-clicked"
# ダウンロードと展開・検証の後に、再起動のボタンが出る。
until_clicked 300 "インストールして再起動を押す" click_button "インストールして再起動" "Install and Relaunch"

wait_installed "$to_version" 300
screenshot "sparkle-2-relaunched"
