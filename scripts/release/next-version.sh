#!/usr/bin/env bash
# リリースの版番号を決める（設計書 13 章・計画書の段階 4）。
#
# 版番号は 0 埋めなしの CalVer（年.月.その月の連番）。指定がなければ、日本時間の今日の年と月で、
# 配信先にあるどの版よりも大きい最小の版を作る。指定があれば、形と大きさを確かめる。
#
# 比べる相手は、配信先のリリース（プレリリースと下書きを含む）とタグの全部と、直前の Electron 版である。
# ベータも正式版も、それまでのどの版よりも大きくする。これで、ベータの中で版が単調に増え、ベータは
# 後から出す切り替えのリリースより必ず小さくなる。ベータの利用者は Sparkle で切り替えのリリースに上がれ、
# 切り替えを戻して最新のリリースが Electron 版に戻ったときも、そこに足したベータの appcast の item を
# Rust 版が更新の候補として扱わない（設計書 13 章）。
#
# 使い方: scripts/release/next-version.sh (--repo OWNER/NAME | --existing FILE) [--version VER] [--today YYYY.M]
#   --repo      配信先のリポジトリ。リリースとタグを gh で読む
#   --existing  既存の版の一覧（1 行に 1 つ。v はあってもなくてもよい）。リポジトリを読まずに試すためのもの
#   --version   使う版（省略すると作る）。年と月は、今日の翌月までにする
#   --today     今日の年と月（試験用。省略すると日本時間の今日）
# 環境変数: GH_TOKEN（--repo のときに配信先を読めるトークン。下書きは書き込み権限がないと見えない）
# 出力: 標準出力に version=<版> と previous=<比べた中で最も大きい版> の 2 行
#       （GitHub Actions の GITHUB_OUTPUT にそのまま足せる形）
set -euo pipefail

# shellcheck source=scripts/config.sh
source "$(dirname "${BASH_SOURCE[0]}")/../config.sh"

repo=""
existing_file=""
version=""
today=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --repo) repo="$2"; shift 2 ;;
        --existing) existing_file="$2"; shift 2 ;;
        --version) version="$2"; shift 2 ;;
        --today) today="$2"; shift 2 ;;
        *)
            echo "不明な引数: $1" >&2
            exit 2
            ;;
    esac
done
if [[ -z "$repo" && -z "$existing_file" ]]; then
    echo "--repo か --existing を渡す" >&2
    exit 2
fi

calver_pattern='^[0-9]{4}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)$'

# 既存の版を集める。形の合わないタグ（v を付けない名前や接尾辞つき）は比べない。
if [[ -n "$repo" ]]; then
    # 失敗を set -e で止めるため、パイプに入れずに変数で受ける。
    release_tags="$(gh release list -R "$repo" --limit 1000 --json tagName -q '.[].tagName')"
    git_tags="$(gh api "repos/$repo/tags" --paginate -q '.[].name')"
    raw="$(printf '%s\n%s\n' "$release_tags" "$git_tags")"
else
    raw="$(cat "$existing_file")"
fi
existing=()
while IFS= read -r tag; do
    candidate="${tag#v}"
    if [[ "$candidate" =~ $calver_pattern ]]; then
        existing+=("$candidate")
    fi
done <<<"$raw"

# 空の配列を set -u の下で展開すると、macOS 標準の bash 3.2 は止まるので、+ で守る。
previous="$(printf '%s\n' "$SNIPDIFF_ELECTRON_LAST_VERSION" ${existing[@]+"${existing[@]}"} | sort -V | tail -n 1)"

if [[ -z "$today" ]]; then
    read -r year month < <(TZ=Asia/Tokyo date '+%Y %m')
    today="${year}.$((10#$month))"
fi
if [[ ! "$today.0" =~ $calver_pattern ]]; then
    echo "今日の年と月の形が違う: $today" >&2
    exit 2
fi
IFS=. read -r today_year today_month <<<"$today"

if [[ -n "$version" ]]; then
    if [[ ! "$version" =~ $calver_pattern ]]; then
        echo "版の形が違う（0 埋めなしの 年.月.連番）: $version" >&2
        exit 1
    fi
    # 公開した版は消せないので、打ち間違えた先の版（2062.12.0 など）を出すと、以後の版はすべてそれより
    # 大きくしなければならない。指定できるのは、今日の翌月までにする。
    IFS=. read -r version_year version_month _ <<<"$version"
    if ((version_year * 12 + version_month > today_year * 12 + today_month + 1)); then
        echo "版 ${version} の年と月が、今日（${today}）の翌月より先" >&2
        exit 1
    fi
else
    IFS=. read -r prev_year prev_month prev_patch <<<"$previous"
    if ((today_year * 100 + today_month > prev_year * 100 + prev_month)); then
        version="${today_year}.${today_month}.0"
    else
        # 同じ月か、先の月の版がすでにある。その月の連番を 1 つ進めて、単調に増やす。
        version="${prev_year}.${prev_month}.$((prev_patch + 1))"
    fi
fi

highest="$(printf '%s\n%s\n' "$previous" "$version" | sort -V | tail -n 1)"
if [[ "$version" == "$previous" || "$highest" != "$version" ]]; then
    echo "版 ${version} が、配信先にある最も大きい版 ${previous} より大きくない" >&2
    exit 1
fi

echo "version=$version"
echo "previous=$previous"
