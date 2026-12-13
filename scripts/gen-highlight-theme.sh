#!/bin/bash
# ハイライトの色の規則（crates/snipdiff-core/src/highlight/theme_vs.rs）を、VS Code の既定テーマ
# light_vs・dark_vs（MIT）から作り直す（設計書 5 章「ハイライトの色」）。
# 使い方: scripts/gen-highlight-theme.sh [VS Code のコミット]
#   コミットを省くと、生成済みのファイルに書いてあるコミットを使う（同じ内容を作り直す）。
#
# 取り出すのは tokenColors のうち文字色（foreground）を持つ規則と、editor.foreground だけ。
# 太字・斜体（fontStyle）は使わない（行の高さと幅を揺らすため。計画書の段階 1）。
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
out="$repo/crates/snipdiff-core/src/highlight/theme_vs.rs"
commit=${1:-$(sed -n 's|^//! 元のコミット: \([0-9a-f]\{40\}\)$|\1|p' "$out" 2>/dev/null || true)}
if [ -z "$commit" ]; then
  echo "VS Code のコミットを指定する（例: scripts/gen-highlight-theme.sh <40 桁のコミット>）" >&2
  exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
base="https://raw.githubusercontent.com/microsoft/vscode/$commit"
for theme in light_vs dark_vs; do
  curl -fsSL -o "$work/$theme.json" "$base/extensions/theme-defaults/themes/$theme.json"
done
curl -fsSL -o "$work/LICENSE.txt" "$base/LICENSE.txt"

# テーマのファイルは JSONC（行コメントと末尾のカンマがある）なので、jq に渡す前に外す。
strict_json() {
  sed -E 's#^[[:space:]]*//.*$##' "$1" | tr -d '\n\t' | sed -E 's/,[[:space:]]*([]}])/\1/g'
}

# "#rgb"・"#rrggbb"・"#rrggbbaa" を 0xrrggbb にする。不透明でない色は規則にない前提で、
# 不透明度が ff 以外なら止める（黙って捨てると色が変わるため）。
color_expr='
  def hex6:
    ltrimstr("#") | ascii_downcase
    | if length == 3 then (split("") | map(. + .) | join(""))
      elif length == 8 then
        (if .[6:8] == "ff" then .[0:6] else error("不透明でない色: " + .) end)
      else . end;
  def rust_hex: hex6 | "0x" + .[0:2] + "_" + .[2:6];
'

rules() {
  strict_json "$work/$1.json" | jq -r "$color_expr"'
    .tokenColors[]
    | select(.settings.foreground != null)
    | "    Rule {\n        scopes: \"\((.scope | if type == "array" then join(", ") else . end))\",\n        foreground: \(.settings.foreground | rust_hex),\n    },"
  '
}

default_foreground() {
  strict_json "$work/$1.json" | jq -r "$color_expr"'.colors["editor.foreground"] | rust_hex'
}

{
  echo '//! VS Code の既定テーマ `light_vs`・`dark_vs`（Light / Dark (Visual Studio)）の文字色の規則。'
  echo "//!"
  echo "//! scripts/gen-highlight-theme.sh で生成した。手で書き換えない。"
  echo "//! 元のファイル: microsoft/vscode の extensions/theme-defaults/themes/light_vs.json・dark_vs.json"
  echo "//! 元のコミット: $commit"
  echo "//!"
  echo "//! 元のファイルの使用許諾（MIT）:"
  echo "//!"
  sed -e 's|^|//! |' -e 's| *$||' "$work/LICENSE.txt"
  echo
  echo "use super::theme::{Rule, ThemeRules};"
  echo
  echo "/// Light (Visual Studio)。"
  echo "pub(super) const LIGHT: ThemeRules = ThemeRules {"
  echo "    default_foreground: $(default_foreground light_vs),"
  echo "    rules: &["
  rules light_vs | sed 's/^/    /'
  echo "    ],"
  echo "};"
  echo
  echo "/// Dark (Visual Studio)。"
  echo "pub(super) const DARK: ThemeRules = ThemeRules {"
  echo "    default_foreground: $(default_foreground dark_vs),"
  echo "    rules: &["
  rules dark_vs | sed 's/^/    /'
  echo "    ],"
  echo "};"
} > "$work/theme_vs.rs"

mkdir -p "$(dirname "$out")"
mv "$work/theme_vs.rs" "$out"
# cargo fmt --check に通る形にそろえる（ワークスペースの rustfmt.toml に従う）。
rustfmt --edition 2024 --config-path "$repo/rustfmt.toml" "$out"
echo "作った: ${out#"$repo"/}（ライト $(rules light_vs | grep -c 'Rule {') 件、ダーク $(rules dark_vs | grep -c 'Rule {') 件）"
