#!/usr/bin/env bash
# 本番の Sparkle の鍵を作り、秘密鍵を 1Password に控えてから、GitHub の environment release の secret に
# 登録する（release-operations.md の「本番の Sparkle の鍵を作る」）。
#
# 使い方: scripts/create-sparkle-key.sh [--replace] [キーチェーンのアカウント]
#   アカウントの既定は snipdiff-production。鍵を替えるときは、別のアカウント（snipdiff-production-2 など）と
#   --replace を渡す。--replace がなければ、登録済みの secret を上書きしない。
# 環境変数:
#   OP_VAULT  控えを置く 1Password の保管庫。省略時は op の既定（Private か Personal）。
# 結果: 公開鍵を表示する。scripts/config.sh の SNIPDIFF_SPARKLE_PUBLIC_KEY に入れてコミットする。
#
# 秘密鍵は、画面にもコマンドの引数（ほかのプロセスから見える）にも出さない。キーチェーンから書き出した
# ファイルは一時の置き場に作り、終わったら消す。1Password に入った値が書き出した鍵と同じことを確かめて
# から、secret に登録する。
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/config.sh"

repo=shiroemons/snip_diff
replace=0
if [[ "${1:-}" == --replace ]]; then
    replace=1
    shift
fi
account="${1:-snipdiff-production}"
title="SnipDiff Sparkle 秘密鍵（${account}）"
vault_args=()
if [[ -n "${OP_VAULT:-}" ]]; then
    vault_args=(--vault "$OP_VAULT")
fi

"$(dirname "${BASH_SOURCE[0]}")/fetch-sparkle.sh" >/dev/null
generate_keys="$SPARKLE_DIR/bin/generate_keys"

# 止まる理由を、鍵を作る前にすべて確かめる。鍵を作ってから止まると、キーチェーンにだけ鍵が残る。
# op vault list は、1Password のアプリと連携していれば、ここでロックの解除を求める。
if ! op vault list >/dev/null; then
    echo "1Password の CLI を使えない。1Password のアプリのロックを解除するか、op signin でサインインしてから実行し直す" >&2
    exit 1
fi
same_title="$(op item list ${vault_args[@]+"${vault_args[@]}"} --format json | jq --arg title "$title" '[.[] | select(.title == $title)] | length')"
if ((same_title > 0)); then
    echo "1Password に「${title}」がすでにある。同じアカウントの鍵を作り直すときは、その項目を消してから実行し直す" >&2
    exit 1
fi
if ! gh api "repos/$repo/environments/release" >/dev/null; then
    echo "environment release を読めない。release-operations.md の「environment を作る」で作ってから実行し直す" >&2
    exit 1
fi
registered="$(gh secret list --env release -R "$repo" --json name -q '.[].name')"
if grep -qx SPARKLE_ED_PRIVATE_KEY <<<"$registered" && ((!replace)); then
    echo "environment release に SPARKLE_ED_PRIVATE_KEY が登録済み。鍵を替えるときは --replace と新しいアカウントを渡す" >&2
    exit 1
fi
# generate_keys は、同じアカウントの鍵がキーチェーンにあれば、作らずにそれを使う。いつ誰が作ったか分からない
# 鍵を本番に使わないよう、あれば止める。
if "$generate_keys" --account "$account" -p >/dev/null 2>&1; then
    echo "キーチェーンに ${account} の Sparkle の鍵がすでにある。使わない鍵なら、次のコマンドで消してから実行し直す:" >&2
    echo "  security delete-generic-password -s https://sparkle-project.org -a ${account}" >&2
    exit 1
fi

# キーチェーンに鍵を作る。キーチェーンへのアクセスを求められたら許可する。
"$generate_keys" --account "$account" >/dev/null
public_key="$("$generate_keys" --account "$account" -p)"

umask 077
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
key_file="$work/private-key"
"$generate_keys" --account "$account" -x "$key_file" >/dev/null

# 控えは、秘密鍵を隠す欄に入れる。JSON の出力には隠す欄の値も入るので、項目と保管庫の ID だけを取り出す。
ids="$(jq -n \
    --rawfile key "$key_file" \
    --arg title "$title" \
    --arg public "$public_key" \
    --arg account "$account" \
    --arg note "SnipDiff（Rust 版）の更新を署名する Sparkle の EdDSA の秘密鍵。$(date +%Y-%m-%d) に作り、GitHub の $repo の environment release の secret SPARKLE_ED_PRIVATE_KEY に登録した。キーチェーンに戻すときは、この値をファイルに書き、generate_keys --account $account -f <ファイル> を実行する。" \
    '{
        title: $title,
        category: "API_CREDENTIAL",
        fields: [
            {id: "credential", type: "CONCEALED", label: "credential", value: ($key | rtrimstr("\n"))},
            {id: "public_key", type: "STRING", label: "公開鍵", value: $public},
            {id: "keychain_account", type: "STRING", label: "キーチェーンのアカウント", value: $account},
            {id: "notesPlain", type: "STRING", purpose: "NOTES", label: "notesPlain", value: $note}
        ]
    }' |
    op item create - ${vault_args[@]+"${vault_args[@]}"} --format json |
    jq -r '"\(.vault.id) \(.id)"')"
read -r vault_id item_id <<<"$ids"
reference="op://$vault_id/$item_id/credential"

if ! cmp -s <(op read --no-newline "$reference") <(tr -d '\n' <"$key_file"); then
    echo "1Password に入った値が、書き出した鍵と合わない。1Password の「${title}」を消してから実行し直す" >&2
    exit 1
fi
echo "1Password に保存した: $title"

# ワークフローは secret の値をそのままファイルに書いて使うので、改行を外して登録する。
if ! tr -d '\n' <"$key_file" | gh secret set SPARKLE_ED_PRIVATE_KEY --env release -R "$repo"; then
    echo "secret の登録に失敗した。原因を直してから、1Password の控えから登録する:" >&2
    echo "  op read --no-newline '$reference' | gh secret set SPARKLE_ED_PRIVATE_KEY --env release -R $repo" >&2
    exit 1
fi
echo "environment release に SPARKLE_ED_PRIVATE_KEY を登録した"
echo "公開鍵: $public_key"
echo "次に、公開鍵を scripts/config.sh の SNIPDIFF_SPARKLE_PUBLIC_KEY に入れてコミットする"
