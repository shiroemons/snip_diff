#!/usr/bin/env bash
# shellcheck disable=SC2034  # source される側の変数なので、このファイル内では未使用に見える
# 更新の連鎖の試験（設計書 13 章）の共通の設定と関数。source して使う。
#
# 試験の流れ: 直前の Electron 版（配信先だけを検証用リポジトリに向けたビルド）→ Squirrel で Rust 版の
# 1 つ目 → Sparkle で Rust 版の 2 つ目。本物の利用者の環境を書き換えるので、まっさらな CI のランナーで
# だけ動かす（手元の Mac では動かさない）。

UPDATE_CHAIN_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# 試験用のリリースを置く公開リポジトリ。本番の snip_diff に置くと、利用者に更新が届いてしまう。
TEST_REPO="${TEST_REPO:-shiroemons/snipdiff-update-test}"
# 試験の版は、直前の Electron 版（2026.10.1）より大きく、本番に使う版より小さくする（設計書 13 章）。
ELECTRON_LAST_VERSION="${ELECTRON_LAST_VERSION:-2026.10.1}"
RUST_V1="${RUST_V1:-2026.10.100}"
RUST_V2="${RUST_V2:-2026.10.101}"
# 鍵の交換の予行の版。3 つ目は 2 つ目の鍵と別の公開鍵を持ち、DMG を指す appcast で配る。4 つ目は 3 つ目と同じ
# 鍵で、同じく DMG を指す appcast で配る（鍵を替えた後は、ずっと DMG で配るため）。
RUST_V3="${RUST_V3:-2026.10.102}"
RUST_V4="${RUST_V4:-2026.10.103}"
INSTALLED_APP="/Applications/SnipDiff.app"
# 失敗したときの画面とログの置き場。
UPDATE_CHAIN_OUT="${UPDATE_CHAIN_OUT:-$UPDATE_CHAIN_ROOT/target/chain/report}"
mkdir -p "$UPDATE_CHAIN_OUT"

# screenshot <名前>: 画面を撮る。失敗の理由を、ログだけでなく画面の状態からも追えるようにする。
screenshot() {
    screencapture -x "$UPDATE_CHAIN_OUT/$1.png" 2>/dev/null || true
}

# fail <理由>: 画面を撮ってから終わる。
fail() {
    echo "失敗: $1" >&2
    screenshot "failure-$(date +%H%M%S)"
    exit 1
}

# retry_on_stale_latest <失敗の理由> <コマンド>...: コマンドが 75 で終わったら、待ってから最大 4 回まで
# やり直す。75 は、アプリの更新の確認が最新のリリースを読めなかったこと（electron-update.mjs・
# electron-no-update.mjs）。GitHub は公開したリリースの反映がサーバーごとにずれ、待ちの処理が新しい
# リリースを受け取った後でも、アプリの確認が古い応答に当たることがある。ほかの終わり方は、すぐ失敗にする。
retry_on_stale_latest() {
    local reason="$1" attempt=1 status
    shift
    while true; do
        status=0
        "$@" || status=$?
        if [[ "$status" -eq 0 ]]; then
            return 0
        fi
        if [[ "$status" -ne 75 || "$attempt" -ge 4 ]]; then
            fail "${reason}（終了コード ${status}、${attempt} 回目）"
        fi
        echo "更新の確認が最新のリリースを読めなかった（${attempt} 回目）。待ってから起動し直す"
        attempt=$((attempt + 1))
        sleep 20
    done
}

# reset_installed_state: 動いている SnipDiff を止め、両方のアプリが使う場所を消す。古いキャッシュや設定で
# 偽の成功にならないように、各試験の前に呼ぶ（設計書 13 章）。ランナーは毎回まっさらだが、同じジョブの中で
# 試験を続けるので、前の試験の残りを消す。
reset_installed_state() {
    local deadline=$((SECONDS + 30))
    pkill -f "^$INSTALLED_APP/Contents/MacOS/SnipDiff" 2>/dev/null || true
    while app_running; do
        if ((SECONDS > deadline)); then
            fail "30 秒たっても SnipDiff が終わらない"
        fi
        sleep 1
    done
    rm -rf "$INSTALLED_APP" \
        "$HOME/Library/Application Support/SnipDiff" \
        "$HOME/Library/Caches/snipdiff-updater" \
        "$HOME/Library/Caches/com.snipdiff.app.ShipIt" \
        "$HOME/Library/Caches/com.snipdiff.app"
    defaults delete com.snipdiff.app >/dev/null 2>&1 || true
}

# installed_version: /Applications の SnipDiff の版。なければ空。
installed_version() {
    plutil -extract CFBundleShortVersionString raw "$INSTALLED_APP/Contents/Info.plist" 2>/dev/null || true
}

# app_running: /Applications の SnipDiff の本体が動いているか。
app_running() {
    pgrep -f "^$INSTALLED_APP/Contents/MacOS/SnipDiff" >/dev/null
}

# wait_installed <版> <秒>: 置き換えが終わり、その版が起動するまで待つ。
# 置き換えは、古いアプリが終わってから行われる（Squirrel も Sparkle も）。そのため、版が変わった後に
# 同じパスで動いているプロセスは、新しい版のもの。
wait_installed() {
    local version="$1" limit="$2" deadline=$((SECONDS + $2))
    until [[ "$(installed_version)" == "$version" ]] && app_running; do
        if ((SECONDS > deadline)); then
            fail "${limit} 秒たっても ${version} が入って起動しない（今の版: $(installed_version)）"
        fi
        sleep 2
    done
    codesign --verify --strict "$INSTALLED_APP" || fail "置き換えた後の ${version} の署名が検証できない"
    echo "${version} が入って起動した"
}

# defaults_value <キー>: SnipDiff の UserDefaults の値。なければ空。
defaults_value() {
    defaults read com.snipdiff.app "$1" 2>/dev/null || true
}

# wait_defaults <キー> <値> <秒>: アプリが移行の記録などを UserDefaults に書くまで待つ。
wait_defaults() {
    local key="$1" expected="$2" limit="$3" deadline=$((SECONDS + $3))
    until [[ "$(defaults_value "$key")" == "$expected" ]]; do
        if ((SECONDS > deadline)); then
            fail "${limit} 秒たっても ${key} が ${expected} にならない（今: $(defaults_value "$key")）"
        fi
        sleep 1
    done
    echo "${key} = ${expected}"
}
