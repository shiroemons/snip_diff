#!/usr/bin/env bash
# 旧テストの対応表（tests/migration-map.tsv）を、凍結した旧テスト名の一覧（tests/migration-old-tests.tsv）と
# 突き合わせる（設計書 15 章）。台帳が古くならないように、切り替えのリリースまで scripts/check-rust.sh から回す。
# その後は止める（回し続けると、Rust のテスト名を変えるたびに台帳を直すことになるため）。
#
# 使い方: scripts/check-migration-map.sh [--complete]
#   --complete  core・scenario・render の行に、新テスト名がすべて入っていることも求める。切り替えのリリースの前に使う
#
# 検査すること:
#   1. 対応表の旧テスト（種類・ファイル・名前）が、一覧と過不足なく 1 行ずつ対応する
#   2. 分類が core・scenario・render・drop・out-of-scope のどれか
#   3. drop と out-of-scope には理由（note）があり、新テスト名がない
#   4. 新テスト名（`<crate>::<テストのパス>`。例: snipdiff_core::text::tests::the_majority_eol_matches_monaco）が、
#      その crate の `cargo test -- --list` に実在する
#   5. 台本の手の名前（`e2e::<台本名>::<手の名前>`。例: e2e::menus::MENUS_KEY_SWAP）の台本が SNIPDIFF_E2E で
#      選べ、その手が台本のソース（crates/snipdiff-mac/src/e2e.rs か e2e/<台本名>.rs）にある
# 失敗しても最後まで検査し、見つけた食い違いをすべて出してから 0 以外で終わる。
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
# sort と comm の順序を、ロケールによらずそろえる。
export LC_ALL=C

old=tests/migration-old-tests.tsv
map=tests/migration-map.tsv
complete=0
case "${1:-}" in
    "") ;;
    --complete) complete=1 ;;
    *)
        echo "使い方: $0 [--complete]" >&2
        exit 2
        ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

errors=0
fail() {
    echo "$*" >&2
    errors=$((errors + 1))
}

if [[ $(head -n 1 "$old") != $'kind\tfile\tname' ]]; then
    fail "$old の見出しの行が「kind file name」でない"
fi
if [[ $(head -n 1 "$map") != $'kind\told_file\told_name\tclass\tnew_test\tnote' ]]; then
    fail "$map の見出しの行が「kind old_file old_name class new_test note」でない"
fi

tail -n +2 "$map" > "$work/map"
awk -F'\t' 'NF != 6 { printf "%s の %d 行目: 列が 6 つでない（%d 列）\n", FILENAME, NR + 1, NF }' "$work/map" > "$work/columns"
if [[ -s $work/columns ]]; then
    sed "s|$work/map|$map|" "$work/columns" >&2
    errors=$((errors + $(wc -l < "$work/columns")))
fi

# 1. 過不足と重複
tail -n +2 "$old" | sort > "$work/old-keys"
cut -f1-3 "$work/map" | sort > "$work/map-keys"
uniq -d "$work/map-keys" | sed 's/^/対応表に 2 回以上ある: /' > "$work/dup"
# 重複は上で出したので、過不足は重ねずに数える（重なった 2 行目を「一覧にない」と二重に出さない）。
uniq "$work/map-keys" > "$work/map-keys-unique"
comm -23 "$work/old-keys" "$work/map-keys-unique" | sed 's/^/対応表にない: /' > "$work/missing"
comm -13 "$work/old-keys" "$work/map-keys-unique" | sed 's/^/一覧にない旧テストが対応表にある: /' > "$work/extra"
for f in dup missing extra; do
    if [[ -s $work/$f ]]; then
        cat "$work/$f" >&2
        errors=$((errors + $(wc -l < "$work/$f")))
    fi
done

# 2〜3. 分類と、分類ごとの列の決まり
awk -F'\t' -v complete="$complete" '
    {
        line = NR + 1
        if ($4 !~ /^(core|scenario|render|drop|out-of-scope)$/) {
            printf "%d 行目: 分類「%s」は 5 つのどれでもない\n", line, $4
        } else if ($4 == "drop" || $4 == "out-of-scope") {
            if ($6 == "") printf "%d 行目: %s の理由（note）が空\n", line, $4
            if ($5 != "") printf "%d 行目: %s なのに新テスト名がある\n", line, $4
        } else if (complete && $5 == "") {
            printf "%d 行目: %s の新テスト名が空\n", line, $4
        }
    }' "$work/map" > "$work/classes"
if [[ -s $work/classes ]]; then
    sed "s|^|$map の |" "$work/classes" >&2
    errors=$((errors + $(wc -l < "$work/classes")))
fi

# 4. 新テスト名の実在。名前が 1 つもなければ、テストのビルドを省く。
cut -f5 "$work/map" | sed -e '/^$/d' -e '/^e2e::/d' | sort -u > "$work/new-names"
if [[ -s $work/new-names ]]; then
    : > "$work/listed"
    cut -d: -f1 "$work/new-names" | sort -u > "$work/crates"
    while IFS= read -r crate; do
        package=${crate//_/-}
        # 製品の構成にない（feature で入る）テストも数えるため、--all-features で一覧にする。
        # cargo が標準入力を読まないよう閉じる（読むと、このループの残りの crate 名を食べてしまう）。
        if ! cargo test --locked -p "$package" --all-features -- --list --format terse < /dev/null > "$work/list-$crate" 2> "$work/list-$crate.err"; then
            cat "$work/list-$crate.err" >&2
            fail "$package のテストを一覧にできなかった"
            continue
        fi
        sed -n "s/^\(.*\): test\$/$crate::\1/p" "$work/list-$crate" >> "$work/listed"
    done < "$work/crates"
    sort -u "$work/listed" -o "$work/listed"
    comm -23 "$work/new-names" "$work/listed" | sed 's/^/cargo test に見つからない新テスト名: /' > "$work/unknown"
    if [[ -s $work/unknown ]]; then
        cat "$work/unknown" >&2
        errors=$((errors + $(wc -l < "$work/unknown")))
    fi
fi

# 5. 台本の手。台本は画面を使うので走らせず、ソースに手の名前があるかだけを見る。
cut -f5 "$work/map" | sed -n '/^e2e::/p' | sort -u > "$work/e2e-names"
while IFS= read -r name; do
    rest=${name#e2e::}
    scenario=${rest%%::*}
    step=${rest#*::}
    if [[ $rest == "$scenario" || -z $step || $step == *::* ]]; then
        fail "台本の手の名前が「e2e::<台本名>::<手の名前>」でない: $name"
        continue
    fi
    # SNIPDIFF_E2E の値から台本を選ぶ Scenario::named の腕。
    if ! grep -qF "\"$scenario\" => Self::" crates/snipdiff-mac/src/e2e.rs; then
        fail "SNIPDIFF_E2E で選べない台本: $name"
        continue
    fi
    sources=(crates/snipdiff-mac/src/e2e.rs)
    if [[ -f crates/snipdiff-mac/src/e2e/$scenario.rs ]]; then
        sources+=("crates/snipdiff-mac/src/e2e/$scenario.rs")
    fi
    if ! grep -qF "\"$step\"" "${sources[@]}"; then
        fail "台本のソースに見つからない手: $name"
    fi
done < "$work/e2e-names"

if [[ $errors -ne 0 ]]; then
    echo "対応表の食い違い: $errors 件" >&2
    exit 1
fi
rows=$(wc -l < "$work/map" | tr -d ' ')
echo "対応表は一覧と一致した（$rows 件）"
