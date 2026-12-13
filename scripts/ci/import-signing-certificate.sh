#!/usr/bin/env bash
# CI で、Electron 版のリリースと同じ Developer ID の証明書を、この実行だけの一時のキーチェーンに入れる。
#
# 使い方: scripts/ci/import-signing-certificate.sh
# 環境変数:
#   CSC_LINK          p12 を base64 にした値（electron-builder と同じ扱い。既存の secrets をそのまま使う）
#   CSC_KEY_PASSWORD  p12 のパスワード
#   APPLE_TEAM_ID     署名の ID を選ぶ Team ID
#   RUNNER_TEMP・GITHUB_ENV  GitHub Actions が渡す
# 結果: GITHUB_ENV に CODESIGN_IDENTITY（sign-notarize.sh が使う）と SIGNING_KEYCHAIN（後片付け用）を書く。
set -euo pipefail

: "${CSC_LINK:?CSC_LINK が未設定}"
: "${CSC_KEY_PASSWORD:?CSC_KEY_PASSWORD が未設定}"
: "${APPLE_TEAM_ID:?APPLE_TEAM_ID が未設定}"

keychain="$RUNNER_TEMP/signing.keychain-db"
password="$(uuidgen)"
cert="$RUNNER_TEMP/cert.p12"
printf '%s' "$CSC_LINK" | base64 --decode >"$cert"
security create-keychain -p "$password" "$keychain"
security set-keychain-settings -lut 21600 "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$cert" -k "$keychain" -P "$CSC_KEY_PASSWORD" -T /usr/bin/codesign
rm -f "$cert"
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null

# codesign が見つけられるよう、検索の一覧の先頭に足す。既定のキーチェーンは変えない
# （Sparkle の generate_keys は既定のキーチェーンに鍵を置くため）。
existing=()
while IFS= read -r line; do
    line="${line#"${line%%[![:space:]]*}"}"
    existing+=("${line//\"/}")
done < <(security list-keychains -d user)
security list-keychains -d user -s "$keychain" "${existing[@]}"

identity="$(security find-identity -v -p codesigning "$keychain" |
    awk -F'"' -v team="($APPLE_TEAM_ID)" '/Developer ID Application/ && index($2, team) { print $2; exit }')"
if [[ -z "$identity" ]]; then
    echo "Team ID ${APPLE_TEAM_ID} の Developer ID Application の証明書が見つからない" >&2
    exit 1
fi
echo "署名の ID: $identity"
echo "CODESIGN_IDENTITY=$identity" >>"$GITHUB_ENV"
echo "SIGNING_KEYCHAIN=$keychain" >>"$GITHUB_ENV"
