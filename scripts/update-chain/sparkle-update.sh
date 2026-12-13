#!/usr/bin/env bash
# /Applications で動いている Rust 版の 1 つ目から、Sparkle の標準の画面で 2 つ目へ更新する（設計書 13 章）。
#
# 使い方: scripts/update-chain/sparkle-update.sh [--no-welcome] [--to 版]
#   --no-welcome  Electron 版から上がっていない起動（案内のシートが出ない）。DMG から入れた利用者と同じ
#   --to 版       上がる先の版（既定は RUST_V2）。鍵の交換の予行で、3 つ目と 4 つ目へ上げるときに使う
# 前提: 今の版が /Applications で起動していて、上がる先の版を指す appcast.xml が最新のリリースにある。
#
# 利用者と同じ操作をする: SnipDiff > 更新を確認… → 「アップデートをインストール」→「インストールして再起動」。
# Electron 版から上がった起動では、案内のシートを開いたままにして、Sparkle が遅らせる上限（5 分）の後の
# 自動の確認で出す更新の画面から上げる。シートを開いている間は AppKit が終了の Apple Event を断るので、
# 再起動の直前にシートを閉じられることを確かめるため（設計書 9 章）。閉じたことは記録しないので、上がった版で
# シートがもう一度出る。それを OK で閉じ、閉じたことが記録されるのを確かめる。
# Info.plist で自動の更新を許していない（SUAllowsAutomaticUpdates が false）ので、画面の操作なしには
# 更新されない。操作は System Events で行う（GitHub のランナーは osascript にアクセシビリティの許可を
# 与えている）。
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

# dismiss_alert <文言>|<文言>... <ボタン>...: 文言のどれかを含む文があるウィンドウ（Sparkle の知らせ）で、
# ボタンのどれかを押す。押したら "clicked <ボタン>"、なければ "not-found" を出す。
dismiss_alert() {
    osascript - "$@" <<'APPLESCRIPT'
on run argv
    set AppleScript's text item delimiters to "|"
    set wantedTexts to text items of (item 1 of argv)
    set AppleScript's text item delimiters to ""
    set buttonNames to rest of argv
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
                set found to false
                try
                    repeat with e in (static texts of t)
                        repeat with wanted in wantedTexts
                            if ((value of e) as text) contains (wanted as text) then set found to true
                        end repeat
                    end repeat
                end try
                if found then
                    repeat with b in buttonNames
                        try
                            click button (b as text) of t
                            return "clicked " & (b as text)
                        end try
                    end repeat
                end if
            end repeat
        end tell
    end tell
    return "not-found"
end run
APPLESCRIPT
}

# install_update <秒>: 「アップデートをインストール」を押す。appcast を読み違えた知らせが出たら閉じ、待ってから
# 確認し直す。GitHub は公開したリリースの反映がサーバーごとにずれるので、公開の直後の確認が、待ちの処理が
# 新しい appcast を受け取った 1 秒後でも、古い最新のリリースを読むことがある。その appcast を読めば
# 「最新版を使用しています」、消したリリースを指せば 404 で「アップデート情報の取得中にエラー」になる。
# 利用者が時間をおいて確かめ直すのと同じ操作で待つ。appcast の item が本当に外されているなら、期限で失敗する。
# ダウンロードの後の検証の失敗（署名の誤りなど）は別の知らせで、この関数の後に出るので、ここでは拾わない。
install_update() {
    local limit="$1" deadline result retries=0 reason
    deadline=$((SECONDS + limit))
    while true; do
        result="$(click_button "アップデートをインストール" "Install Update" 2>&1 || true)"
        if [[ "$result" == clicked* ]]; then
            echo "アップデートをインストールを押す: ${result}（確認し直した回数: ${retries}）"
            return 0
        fi
        reason=""
        if [[ "$(dismiss_alert "最新版|up-to-date" "OK" 2>&1 || true)" == clicked* ]]; then
            reason="最新版と表示された"
        elif [[ "$(dismiss_alert "取得中にエラー|retrieving update information" "アップデートを中止" "Cancel Update" 2>&1 || true)" == clicked* ]]; then
            reason="appcast を取れなかった"
        fi
        if [[ -n "$reason" ]]; then
            retries=$((retries + 1))
            echo "${reason}（${retries} 回目）。閉じて、待ってから確認し直す"
            screenshot "sparkle-retry-$retries"
            sleep 20
            until_clicked 60 "更新を確認…を押し直す" click_app_menu_item "更新を確認…"
            continue
        fi
        if ((SECONDS > deadline)); then
            fail "${limit} 秒たってもアップデートをインストールを押すができない（最後の結果: ${result}、確認し直した回数: ${retries}）"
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
    # Electron 版から上がった最初の起動なので、案内のシートが出る。開いたままにすると、Sparkle は 5 分後に
    # 始まり、自動の確認で更新の画面を出す。
    wait_defaults MigrationFromElectron 1 60
    screenshot "sparkle-0-welcome-open"
    install_update 480
    [[ "$(defaults_value MigrationWelcomed)" != 1 ]] || fail "案内のシートが、更新の前に閉じられた"
else
    # Sparkle が始まるまで、更新を確認… は押せない。
    until_clicked 120 "更新を確認…を押す" click_app_menu_item "更新を確認…"
    install_update 300
fi
screenshot "sparkle-1-install-clicked"
# ダウンロードと展開・検証の後に、再起動のボタンが出る。
until_clicked 300 "インストールして再起動を押す" click_button "インストールして再起動" "Install and Relaunch"

wait_installed "$to_version" 300
screenshot "sparkle-2-relaunched"

if [[ "$welcome" -eq 1 ]]; then
    # 再起動のために閉じたシートは、閉じたことを記録しないので、上がった版でもう一度出る。
    [[ "$(defaults_value MigrationWelcomed)" != 1 ]] || fail "再起動のために閉じたシートが、閉じたと記録された"
    until_clicked 90 "上がった版で案内のシートを閉じる" click_button "OK"
    wait_defaults MigrationWelcomed 1 10
    screenshot "sparkle-3-welcome-closed"
fi
