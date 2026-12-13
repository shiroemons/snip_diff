#!/usr/bin/env bash
# 検証用の Electron ビルドが、配布中の 2026.10.1 と更新に効く性質で同じことを確かめる（設計書 13 章）。
# Squirrel は旧アプリの designated requirement で新しいアプリを検証するので、ここがずれると、
# 段階 0 が通っても本番で落ちる。
#
# 使い方: scripts/update-chain/compare-electron.sh <検証用の .app> <配布中の .app>
# 比べるもの: designated requirement、entitlements、Hardened Runtime のフラグ、Info.plist（ElectronAsarIntegrity
# を除く）。あわせて、検証用ビルドの更新先が検証用リポジトリを向いていることを確かめる。
set -euo pipefail

# shellcheck source=scripts/update-chain/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

test_app="${1:?検証用の .app を渡す}"
shipped_app="${2:?配布中の .app を渡す}"
work="$(mktemp -d)"
failed=0

compare() {
    local label="$1" left="$2" right="$3"
    if diff -u "$left" "$right"; then
        echo "PASS ${label}が同じ"
    else
        echo "FAIL ${label}が違う"
        failed=1
    fi
}

for side in test shipped; do
    if [[ "$side" == test ]]; then app="$test_app"; else app="$shipped_app"; fi
    codesign -d -r- "$app" 2>/dev/null >"$work/$side.dr"
    codesign -d --entitlements - --xml "$app" 2>/dev/null | plutil -convert xml1 -o "$work/$side.entitlements" -
    # flags=0x10000(runtime) の部分。Hardened Runtime の有無と種類を表す。
    codesign -dv "$app" 2>&1 | sed -n 's/.*\(flags=[^ ]*\).*/\1/p' >"$work/$side.flags"
    # asar の中身のハッシュは、同じコードでもビルドごとに変わりうるので比べない。
    plutil -convert xml1 -o "$work/$side.plist" "$app/Contents/Info.plist"
    plutil -remove ElectronAsarIntegrity "$work/$side.plist" >/dev/null 2>&1 || true
done

compare "designated requirement " "$work/shipped.dr" "$work/test.dr"
compare "entitlements " "$work/shipped.entitlements" "$work/test.entitlements"
compare "Hardened Runtime のフラグ " "$work/shipped.flags" "$work/test.flags"
compare "Info.plist " "$work/shipped.plist" "$work/test.plist"

update_yml="$test_app/Contents/Resources/app-update.yml"
if grep -qx "owner: ${TEST_REPO%%/*}" "$update_yml" && grep -qx "repo: ${TEST_REPO#*/}" "$update_yml"; then
    echo "PASS 更新先が ${TEST_REPO} を向いている"
else
    echo "FAIL 更新先が ${TEST_REPO} を向いていない"
    cat "$update_yml"
    failed=1
fi

rm -rf "$work"
exit "$failed"
