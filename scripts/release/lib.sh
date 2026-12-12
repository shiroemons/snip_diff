#!/usr/bin/env bash
# shellcheck disable=SC2154  # repo は source する側で決める
# リリースのスクリプトの共通の関数。source して使う。呼び出し側で repo（OWNER/NAME）を決めておく。
# 読めなかったことを「なし」と取り違えて検査を素通りさせないよう、どの関数も、読めなければ失敗を返す。

release_production_repo="shiroemons/snip_diff"

# latest_tag: 最新のリリースのタグ。最新のリリースがなければ空を出す。
latest_tag() {
    local out status=0
    out="$(gh api "repos/$repo/releases/latest" -q .tag_name 2>&1)" || status=$?
    if [[ "$status" -eq 0 ]]; then
        printf '%s\n' "$out"
    elif [[ "$out" == *"HTTP 404"* ]]; then
        return 0
    else
        echo "最新のリリースを読めない: $out" >&2
        return 1
    fi
}

# stable_rust_tags: Rust 版の正式版を出したことのあるタグ（直前の Electron 版より大きい版で、公開済みで、
# latest-mac.yml を資産に持つもの）。ベータは latest-mac.yml を持たないので入らない。切り替えを戻して
# プレリリースにした正式版も、資産は残るので入る。
stable_rust_tags() {
    local tags tag version highest
    tags="$(gh api "repos/$repo/releases" --paginate \
        -q '.[] | select(.draft | not) | select(any(.assets[]; .name == "latest-mac.yml")) | .tag_name')" || return 1
    while IFS= read -r tag; do
        [[ -n "$tag" ]] || continue
        version="${tag#v}"
        highest="$(printf '%s\n%s\n' "$SNIPDIFF_ELECTRON_LAST_VERSION" "$version" | sort -V | tail -n 1)"
        if [[ "$version" != "$SNIPDIFF_ELECTRON_LAST_VERSION" && "$highest" == "$version" ]]; then
            printf '%s\n' "$tag"
        fi
    done <<<"$tags"
}

# delete_release <タグ>: そのタグのリリース（下書きを含む）とタグを消す。なければ何もしない。
# 本番のリポジトリでは使えない（公開した資産は差し替えも削除もしない。設計書 12 章）。
# 下書きはタグを持たず、gh release delete で引けないことがあるので、リリースの一覧から id で消す。
delete_release() {
    local tag="$1" ids id
    if [[ "$repo" == "$release_production_repo" ]]; then
        echo "本番のリポジトリのリリースは消さない" >&2
        return 2
    fi
    ids="$(gh api "repos/$repo/releases" --paginate -q ".[] | select(.tag_name == \"$tag\") | .id")"
    for id in $ids; do
        gh api -X DELETE "repos/$repo/releases/$id"
        echo "消した: ${repo} のリリース ${tag}（id ${id}）"
    done
    if gh api "repos/$repo/git/ref/tags/$tag" >/dev/null 2>&1; then
        gh api -X DELETE "repos/$repo/git/refs/tags/$tag"
        echo "消した: $repo のタグ $tag"
    fi
}
