#!/usr/bin/env bash
# Electron 版からの移行と Sparkle による更新に必要な性質を、機械で検査する（設計書 13 章）。
#
# 使い方:
#   scripts/verify-migration.sh [オプション]
#     --app PATH                 検査する .app（既定: config.sh の出力先）
#     --zip PATH                 最終の zip（既定: 同上）
#     --dmg PATH                 最終の DMG（既定: 存在すれば検査する）
#     --yml PATH                 latest-mac.yml
#     --appcast PATH             appcast.xml
#     --old-dr-file FILE         旧版の designated requirement を書いたファイル
#                                （`codesign -d -r- 旧.app` の出力でよい）
#     --old-dr STRING            同じものを文字列で渡す
#     --no-old-dr                旧版の DR での検証を明示して飛ばす（ad-hoc 以外では、飛ばしたと失敗でなく
#                                警告にするためのもの。本番の検査では使わない）
#     --prev-bundle-version VER  比べる版の CFBundleVersion。これより大きいことを確かめる。リリースでは、配信先にある
#                                最も大きい版（プレリリースを含む。scripts/release/next-version.sh の previous）を渡す
#     --arm64-only               arm64 だけのビルドを許す（動作確認用。配布物では使わない）
#     --strict                   SKIP も失敗に数える（リリース用。飛ばした検査があると、本番の保証にならないため）
#   環境変数:
#     SPARKLE_ED_KEY_FILE        EdDSA 秘密鍵のファイル。あれば署名を再計算して比べる
#
# 結果は 1 件ずつ PASS / FAIL / SKIP で出し、最後に件数を出す。FAIL が 1 件でもあれば終了コードは 1。
# 1 件の失敗で全体を止めない（原因を一度に見られるように）。
# ad-hoc 署名の .app では、意味を持たない検査（spctl・ステープル・旧版の DR）を SKIP と明示して飛ばす。
# ad-hoc は Team ID を持たないので、これらは成功しても本番の保証にならず、失敗しても本番の問題を示さない。
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

app="$SNIPDIFF_APP_PATH"
zip="$SNIPDIFF_ZIP_PATH"
dmg="$SNIPDIFF_DMG_PATH"
yml="$SNIPDIFF_LATEST_YML_PATH"
appcast="$SNIPDIFF_APPCAST_PATH"
old_dr=""
no_old_dr=0
prev_bundle_version=""
expected_archs="arm64 x86_64"
strict=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --app) app="$2"; shift 2 ;;
        --zip) zip="$2"; shift 2 ;;
        --dmg) dmg="$2"; shift 2 ;;
        --yml) yml="$2"; shift 2 ;;
        --appcast) appcast="$2"; shift 2 ;;
        --old-dr-file)
            old_dr="$(cat "$2")"
            shift 2
            ;;
        --old-dr) old_dr="$2"; shift 2 ;;
        --no-old-dr) no_old_dr=1; shift ;;
        --prev-bundle-version) prev_bundle_version="$2"; shift 2 ;;
        --arm64-only) expected_archs="arm64"; shift ;;
        --strict) strict=1; shift ;;
        *)
            echo "不明な引数: $1" >&2
            exit 2
            ;;
    esac
done
# `codesign -d -r-` の出力（"designated => ..."）をそのまま渡されても使えるようにする。
old_dr="${old_dr#designated => }"

pass_count=0
fail_count=0
skip_count=0
pass() {
    pass_count=$((pass_count + 1))
    echo "PASS $1"
}
fail() {
    fail_count=$((fail_count + 1))
    echo "FAIL $1"
}
skip() {
    if [[ "$strict" -eq 1 ]]; then
        fail "飛ばした（--strict では失敗）: $1"
        return
    fi
    skip_count=$((skip_count + 1))
    echo "SKIP $1"
}
# 値の一致を検査する。
expect_equal() {
    local name="$1" expected="$2" actual="$3"
    if [[ "$expected" == "$actual" ]]; then
        pass "${name}（${actual}）"
    else
        fail "$name: 期待 [$expected] / 実際 [$actual]"
    fi
}

plist_get() {
    /usr/libexec/PlistBuddy -c "Print :$2" "$1" 2>/dev/null || true
}

xpath() {
    xmllint --xpath "$2" "$1" 2>/dev/null || true
}

# yml の files[] から、url に対応する sha512 と size を取り出す。
yml_file_field() {
    local url="$1" field="$2"
    awk -v url="$url" -v field="$field" '
        /^  - url:/ { current = $3; next }
        current == url && $1 == "sha512:" { want_hash = 1; next }
        want_hash && field == "sha512" { gsub(/^ +/, ""); print; exit }
        want_hash { want_hash = 0 }
        current == url && $1 == "size:" && field == "size" { print $2; exit }
    ' "$yml"
}
yml_top_field() {
    awk -v key="$1" '
        $1 == key ":" && $2 != ">-" { gsub(/^'"'"'|'"'"'$/, "", $2); print $2; exit }
        $1 == key ":" && $2 == ">-" { want = 1; next }
        want { gsub(/^ +/, ""); print; exit }
    ' "$yml"
}

echo "検査する .app: $app"
for path in "$app" "$zip" "$yml" "$appcast"; do
    if [[ ! -e "$path" ]]; then
        echo "対象がない: $path" >&2
        exit 2
    fi
done

signature_info="$(codesign -dv --verbose=4 "$app" 2>&1 || true)"
adhoc=0
if grep -q 'Signature=adhoc' <<<"$signature_info"; then
    adhoc=1
    echo "注意: ad-hoc 署名の .app。spctl・ステープル・旧版の DR の検査は意味がないので飛ばす"
fi

info="$app/Contents/Info.plist"
exe="$app/Contents/MacOS/$SNIPDIFF_APP_NAME"
framework="$app/Contents/Frameworks/Sparkle.framework"

echo "--- Info.plist"
expect_equal "CFBundleIdentifier" "$SNIPDIFF_BUNDLE_ID" "$(plist_get "$info" CFBundleIdentifier)"
expect_equal "CFBundleExecutable" "$SNIPDIFF_APP_NAME" "$(plist_get "$info" CFBundleExecutable)"
expect_equal "CFBundleShortVersionString" "$SNIPDIFF_VERSION" "$(plist_get "$info" CFBundleShortVersionString)"
expect_equal "CFBundleVersion" "$SNIPDIFF_BUNDLE_VERSION" "$(plist_get "$info" CFBundleVersion)"
expect_equal "LSMinimumSystemVersion" "$SNIPDIFF_MIN_MACOS" "$(plist_get "$info" LSMinimumSystemVersion)"
expect_equal "LSApplicationCategoryType" "public.app-category.developer-tools" "$(plist_get "$info" LSApplicationCategoryType)"
# 日本語を宣言しないと、AppKit の文言と Sparkle の画面が英語になる（.lproj を持たないため）。
expect_equal "CFBundleDevelopmentRegion" "ja" "$(plist_get "$info" CFBundleDevelopmentRegion)"
expect_equal "CFBundleLocalizations" "ja" "$(plist_get "$info" CFBundleLocalizations:0)"
expect_equal "SUEnableAutomaticChecks" "true" "$(plist_get "$info" SUEnableAutomaticChecks)"
expect_equal "SUScheduledCheckInterval" "43200" "$(plist_get "$info" SUScheduledCheckInterval)"
expect_equal "SUAllowsAutomaticUpdates" "false" "$(plist_get "$info" SUAllowsAutomaticUpdates)"
expect_equal "SUVerifyUpdateBeforeExtraction" "true" "$(plist_get "$info" SUVerifyUpdateBeforeExtraction)"
feed_url="$(plist_get "$info" SUFeedURL)"
public_key="$(plist_get "$info" SUPublicEDKey)"
if [[ -n "$feed_url" ]]; then pass "SUFeedURL（${feed_url}）"; else fail "SUFeedURL が空"; fi
if [[ -n "$public_key" ]]; then pass "SUPublicEDKey が入っている"; else fail "SUPublicEDKey が空"; fi
if [[ -f "$app/Contents/Resources/icon.icns" ]]; then pass "icon.icns がある"; else fail "icon.icns がない"; fi

echo "--- 実行ファイル"
archs="$(lipo -archs "$exe" | tr ' ' '\n' | sort | tr '\n' ' ' | sed 's/ $//')"
expected_sorted="$(tr ' ' '\n' <<<"$expected_archs" | sort | tr '\n' ' ' | sed 's/ $//')"
expect_equal "アーキテクチャ" "$expected_sorted" "$archs"
for arch in $archs; do
    minos="$(vtool -arch "$arch" -show-build "$exe" 2>/dev/null | awk '$1 == "minos" { print $2; exit }')"
    expect_equal "最小 OS（${arch}）" "$SNIPDIFF_MIN_MACOS" "$minos"
done

# 台本実行機能（feature e2e-driver）は製品に入れない（設計書 15 章）。strip した実行ファイルではシンボルを
# 調べられないので、台本だけが読む環境変数の名前が実行ファイルの中にないことで確かめる。
if LC_ALL=C grep -a -q "SNIPDIFF_E2E" "$exe"; then
    fail "実行ファイルに台本実行機能が入っている（SNIPDIFF_E2E が見つかった）"
else
    pass "実行ファイルに台本実行機能が入っていない"
fi

echo "--- 署名"
if codesign --verify --strict --deep "$app" 2>&1; then
    pass "codesign --verify --strict --deep"
else
    fail "codesign --verify --strict --deep"
fi
# 入れ子の署名を個別にも確かめる（--deep の結果だけに頼らない）。
sparkle_dir="$(sparkle_version_dir "$framework")"
for nested in "$sparkle_dir/Autoupdate" "$sparkle_dir/Updater.app" "$framework"; do
    if codesign --verify --strict "$nested" 2>&1; then
        pass "codesign --verify --strict（${nested#"$app"/}）"
    else
        fail "codesign --verify --strict（${nested#"$app"/}）"
    fi
done
if [[ "$adhoc" -eq 1 ]]; then
    skip "Hardened Runtime の確認（ad-hoc 署名は runtime を付けない。sign-notarize.sh を参照）"
elif grep -qE 'flags=0x[0-9a-f]+\(.*runtime' <<<"$signature_info"; then
    pass "Hardened Runtime が有効"
else
    fail "Hardened Runtime が有効でない"
fi
entitlements="$(codesign -d --entitlements :- "$app" 2>/dev/null || true)"
if grep -q '<key>' <<<"$entitlements"; then
    fail "entitlements が空でない（ライブラリ検証が弱まる）"
else
    pass "entitlements が空"
fi

if [[ "$adhoc" -eq 1 ]]; then
    skip "spctl -a（ad-hoc）"
    skip "ステープルの検証（ad-hoc）"
else
    if spctl -a -t exec -vv "$app" 2>&1; then pass "spctl -a -t exec"; else fail "spctl -a -t exec"; fi
    if xcrun stapler validate "$app" 2>&1; then pass "stapler validate（.app）"; else fail "stapler validate（.app）"; fi
    if [[ -f "$dmg" ]]; then
        if xcrun stapler validate "$dmg" 2>&1; then pass "stapler validate（DMG）"; else fail "stapler validate（DMG）"; fi
    fi
fi

echo "--- 旧版の designated requirement"
if [[ "$adhoc" -eq 1 ]]; then
    skip "旧版の DR での検証（ad-hoc は Team ID を持たず、本番の DR を満たせない）"
elif [[ -n "$old_dr" ]]; then
    # Squirrel.Mac は旧アプリの DR で新アプリを検証する。ここがずれると本番で更新が落ちる。
    if codesign --verify -R="$old_dr" "$app" 2>&1; then
        pass "旧版の DR を新版が満たす"
    else
        fail "旧版の DR を新版が満たさない"
    fi
elif [[ "$no_old_dr" -eq 1 ]]; then
    skip "旧版の DR での検証（--no-old-dr で明示的に飛ばした）"
else
    fail "旧版の DR が渡されていない（--old-dr-file か --old-dr。飛ばすなら --no-old-dr）"
fi

echo "--- Sparkle.framework"
xpc_leftovers="$(find "$framework" \( -name '*.xpc' -o -name XPCServices \) 2>/dev/null || true)"
if [[ -z "$xpc_leftovers" ]]; then
    pass "XPCServices が残っていない"
else
    fail "XPCServices が残っている: $xpc_leftovers"
fi
for required in "$sparkle_dir/Autoupdate" "$sparkle_dir/Updater.app"; do
    if [[ -e "$required" ]]; then pass "存在する: ${required#"$app"/}"; else fail "ない: ${required#"$app"/}"; fi
done
if [[ -L "$framework/Versions/Current" ]]; then
    pass "Sparkle.framework のシンボリックリンクが保たれている（.app）"
else
    fail "Sparkle.framework/Versions/Current がシンボリックリンクでない（.app）"
fi

# check_shipit_shim <.app> <どこの .app か>: Electron 版の Squirrel が置き換えの後にアプリの起動を任せる
# ファイルが、実行できる形であるか。ないと、更新の後にアプリが起動し直さない（packaging/squirrel-shim/ShipIt）。
check_shipit_shim() {
    local shim="$1/Contents/Frameworks/Squirrel.framework/Resources/ShipIt"
    if [[ -f "$shim" && -x "$shim" ]]; then
        pass "Squirrel の起動の代わり（ShipIt）が実行できる（$2）"
    else
        fail "Squirrel の起動の代わり（ShipIt）がないか、実行できない（$2）"
    fi
}

echo "--- Squirrel の起動の代わり"
check_shipit_shim "$app" ".app"

echo "--- zip"
zip_tmp="$(mktemp -d)"
trap 'rm -rf "$zip_tmp"' EXIT
if ditto -x -k "$zip" "$zip_tmp"; then
    top_level="$(ls -A "$zip_tmp")"
    expect_equal "zip の直下" "$SNIPDIFF_APP_NAME.app" "$top_level"
    unzipped="$zip_tmp/$SNIPDIFF_APP_NAME.app"
    if [[ -L "$unzipped/Contents/Frameworks/Sparkle.framework/Versions/Current" ]]; then
        pass "Sparkle.framework のシンボリックリンクが保たれている（zip）"
    else
        fail "Sparkle.framework/Versions/Current がシンボリックリンクでない（zip）"
    fi
    check_shipit_shim "$unzipped" "zip"
    if codesign --verify --strict --deep "$unzipped" 2>&1; then
        pass "zip を展開した .app の署名"
    else
        fail "zip を展開した .app の署名"
    fi
    expect_equal "zip 内の CFBundleShortVersionString" "$SNIPDIFF_VERSION" \
        "$(plist_get "$unzipped/Contents/Info.plist" CFBundleShortVersionString)"
else
    fail "zip を展開できない"
fi
expect_equal "zip の名前" "$SNIPDIFF_ZIP_NAME" "$(basename "$zip")"

echo "--- latest-mac.yml"
zip_name="$(basename "$zip")"
zip_sha512="$(sha512_base64 "$zip")"
zip_size="$(file_size "$zip")"
expect_equal "yml の version" "$SNIPDIFF_VERSION" "$(yml_top_field version)"
expect_equal "yml の path" "$zip_name" "$(yml_top_field path)"
expect_equal "yml の sha512（トップ）と zip の再計算" "$zip_sha512" "$(yml_top_field sha512)"
expect_equal "yml の sha512（files の zip）と zip の再計算" "$zip_sha512" "$(yml_file_field "$zip_name" sha512)"
expect_equal "yml の size（files の zip）" "$zip_size" "$(yml_file_field "$zip_name" size)"
expect_equal "yml の minimumSystemVersion" "$SNIPDIFF_MIN_DARWIN" "$(yml_top_field minimumSystemVersion)"
if [[ -n "$(yml_top_field releaseDate)" ]]; then pass "yml の releaseDate がある"; else fail "yml の releaseDate がない"; fi
if [[ -f "$dmg" ]]; then
    dmg_name="$(basename "$dmg")"
    expect_equal "yml の sha512（files の DMG）と DMG の再計算" "$(sha512_base64 "$dmg")" "$(yml_file_field "$dmg_name" sha512)"
    expect_equal "yml の size（files の DMG）" "$(file_size "$dmg")" "$(yml_file_field "$dmg_name" size)"
else
    skip "DMG がないので yml の DMG の検査を飛ばした"
fi

echo "--- appcast.xml"
enclosure_url="$(xpath "$appcast" 'string(//enclosure/@url)')"
enclosure_length="$(xpath "$appcast" 'string(//enclosure/@length)')"
enclosure_signature="$(xpath "$appcast" 'string(//enclosure/@*[local-name()="edSignature"])')"
expect_equal "appcast の sparkle:version と CFBundleVersion" "$(plist_get "$info" CFBundleVersion)" \
    "$(xpath "$appcast" 'string(//*[local-name()="version"])')"
expect_equal "appcast の sparkle:shortVersionString と yml の version" "$(yml_top_field version)" \
    "$(xpath "$appcast" 'string(//*[local-name()="shortVersionString"])')"
expect_equal "appcast の sparkle:shortVersionString と CFBundleShortVersionString" \
    "$(plist_get "$info" CFBundleShortVersionString)" \
    "$(xpath "$appcast" 'string(//*[local-name()="shortVersionString"])')"
expect_equal "appcast の sparkle:minimumSystemVersion" "$SNIPDIFF_MIN_MACOS" \
    "$(xpath "$appcast" 'string(//*[local-name()="minimumSystemVersion"])')"
# enclosure は通常は最終 zip。Sparkle の鍵を替えた版から後は DMG を指す（config.sh の SNIPDIFF_APPCAST_ENCLOSURE）。
case "$SNIPDIFF_APPCAST_ENCLOSURE" in
    dmg) archive="$dmg" ;;
    *) archive="$zip" ;;
esac
archive_name="$(basename "$archive")"
if [[ -f "$archive" ]]; then
    expect_equal "appcast の enclosure の長さ" "$(file_size "$archive")" "$enclosure_length"
else
    fail "appcast の enclosure の資産がない: $archive"
fi
if [[ "$enclosure_url" == */"$archive_name" ]]; then
    pass "appcast の enclosure が最終の ${SNIPDIFF_APPCAST_ENCLOSURE} を指す（${enclosure_url}）"
else
    fail "appcast の enclosure が最終の ${SNIPDIFF_APPCAST_ENCLOSURE}（${archive_name}）を指さない: $enclosure_url"
fi

echo "--- EdDSA 署名"
sig_file="$zip_tmp/appcast.sig"
printf '%s' "$enclosure_signature" | base64 -D >"$sig_file" 2>/dev/null || true
public_key_der="$zip_tmp/public.der"
# Ed25519 の公開鍵（生の 32 バイト）に SubjectPublicKeyInfo の接頭辞を付けて DER にする。
{
    printf '\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00'
    printf '%s' "$public_key" | base64 -D
} >"$public_key_der" 2>/dev/null || true
# クライアントと同じ向きの検証: Info.plist の公開鍵で、appcast の署名が enclosure の資産に対して正しいか。
openssl_status=0
openssl_output="$(openssl pkeyutl -verify -pubin -inkey "$public_key_der" -keyform DER -rawin \
    -in "$archive" -sigfile "$sig_file" 2>&1)" || openssl_status=$?
if [[ "$openssl_status" -eq 0 ]]; then
    pass "Info.plist の SUPublicEDKey で appcast の署名が ${archive_name} に対して正しい"
elif grep -qi 'failure' <<<"$openssl_output"; then
    fail "Info.plist の SUPublicEDKey で appcast の署名を検証できない"
else
    skip "openssl が Ed25519 の検証に対応していない、または鍵・署名の形式が読めない: $openssl_output"
fi
if [[ -n "${SPARKLE_ED_KEY_FILE:-}" ]]; then
    "$SNIPDIFF_REPO_ROOT/scripts/fetch-sparkle.sh" >/dev/null
    recomputed="$("$SPARKLE_DIR/bin/sign_update" -p --ed-key-file "$SPARKLE_ED_KEY_FILE" "$archive" 2>/dev/null || true)"
    # Ed25519 の署名は決定的なので、同じ鍵と同じ資産からは同じ署名になる。
    expect_equal "sign_update の再計算と appcast の署名" "$recomputed" "$enclosure_signature"
else
    skip "秘密鍵（SPARKLE_ED_KEY_FILE）がないので、署名の再計算を飛ばした"
fi

echo "--- 版番号の整合"
if [[ -n "$prev_bundle_version" ]]; then
    current_bundle_version="$(plist_get "$info" CFBundleVersion)"
    highest="$(printf '%s\n%s\n' "$prev_bundle_version" "$current_bundle_version" | sort -V | tail -n 1)"
    if [[ "$highest" == "$current_bundle_version" && "$prev_bundle_version" != "$current_bundle_version" ]]; then
        pass "CFBundleVersion（${current_bundle_version}）が直前の版（${prev_bundle_version}）より大きい"
    else
        fail "CFBundleVersion（${current_bundle_version}）が直前の版（${prev_bundle_version}）より大きくない"
    fi
else
    skip "直前の版が渡されていない（--prev-bundle-version）ので、増加の検査を飛ばした"
fi

echo
echo "Summary: $pass_count passed, $fail_count failed, $skip_count skipped"
if [[ "$fail_count" -gt 0 ]]; then
    exit 1
fi
