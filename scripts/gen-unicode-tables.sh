#!/bin/bash
# Unicode の検出と説明の表（crates/snipdiff-core/src/unicode/tables.rs・translations.rs）と、Unicode のフィクスチャ
# （tests/fixtures/unicode）を作り直す（設計書 8 章）。
# 使い方: scripts/gen-unicode-tables.sh
#
# 前提: tools/diff-oracle で `npm ci` を済ませておく（monaco-editor@0.54.0 を package-lock.json で固定）。
#
# 役割の分け方:
# - このスクリプトは、版を固定した UCD を取得してハッシュを確かめ、Node のスクリプトを呼ぶ。
# - 表を作るのは tools/diff-oracle/unicode-oracle.mjs。Monaco の表（InvisibleCharacters・AmbiguousCharacters）は
#   strings.js の中の JS の値なので、モジュールとして読み込むのが確実なため。
#
# UCD の版を上げるときは、UCD_VERSION と下の 3 つのハッシュを一緒に書き換える。
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
oracle="$repo/tools/diff-oracle"

# UCD 17.0.0（2025-09）。oracle を動かす Node（24.24）の Unicode の版と同じにする。版が同じなら、unicode-oracle.mjs が
# UCD から作った集合を Node（ICU）の文字の属性と突き合わせ、読み取りの誤りに気づける。
UCD_VERSION=17.0.0
ucd_files=(
  "UnicodeData.txt 2e1efc1dcb59c575eedf5ccae60f95229f706ee6d031835247d843c11d96470c"
  "PropList.txt 130dcddcaadaf071008bdfce1e7743e04fdfbc910886f017d9f9ac931d8c64dd"
  "DerivedCoreProperties.txt 24c7fed1195c482faaefd5c1e7eb821c5ee1fb6de07ecdbaa64b56a99da22c08"
)

if [ ! -d "$oracle/node_modules/monaco-editor" ]; then
  echo "tools/diff-oracle で npm ci を先に実行する" >&2
  exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/ucd"
for entry in "${ucd_files[@]}"; do
  file=${entry% *}
  expected=${entry#* }
  curl -fsSL -o "$work/ucd/$file" "https://www.unicode.org/Public/$UCD_VERSION/ucd/$file"
  echo "$expected  $work/ucd/$file" >> "$work/sha256"
done
# ハッシュが違えば止める（取得したファイルが固定した版と違うまま表を作らないため）。
shasum -a 256 -c "$work/sha256" > /dev/null

node "$oracle/unicode-oracle.mjs" tables "$work/ucd"
node "$oracle/unicode-oracle.mjs" fixtures "$repo/tests/fixtures/unicode"
# cargo fmt --check に通る形にそろえる（ワークスペースの rustfmt.toml に従う）。
rustfmt --edition 2024 --config-path "$repo/rustfmt.toml" \
  "$repo/crates/snipdiff-core/src/unicode/tables.rs" \
  "$repo/crates/snipdiff-core/src/unicode/translations.rs"
