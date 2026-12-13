# 周辺 crate と配布・更新経路の調査結果（2026-12-09 時点、Sonnet 調査）

出典は各項目の末尾、または調査報告の出典一覧（crates.io API、GitHub、Apple 文書）。「未検証」は調査者が一次情報で確認できなかったもの。

## 1. 差分アルゴリズム
- imara-diff 0.2.0（2025-06、Apache-2.0）: Myers / Histogram、インデントヒューリスティックあり。行内差分の層はない。
- similar 3.2.1（2026-10-24、Apache-2.0）: Myers / Patience / LCS。行・単語・文字・書記素単位のインライン差分（iter_inline_changes）あり。移動検出・インデントヒューリスティックはない（未検証）。
- Monaco の advanced（DefaultLinesDiffComputer）の Rust 移植は crates.io にない。VS Code は `@vscode/diff`（Rust/Wasm バックエンド、Insiders で A/B 中）へ移行中だが、単独の crate はなく、リポジトリも確認できなかった。
- ignoreTrimWhitespace（Monaco の既定は true）は「行を trim して比較し、trim 後に等しい変更を落とす」と対応づけられる（推測）。
- 推奨: similar で行差分 + 文字/単語差分。Monaco の文字単位の精緻化を必要な範囲で移植。

## 2. シンタックスハイライト
- tree-sitter / tree-sitter-highlight 0.27.2（2026-11、MIT）: 増分パース。文法 crate は言語ごとにばらつく（XML・SCSS は古い、Kotlin・SQL はフォーク乱立）。
- syntect 5.3.0（2025-09、MIT）: Sublime 構文。Oniguruma（C）か fancy-regex（純 Rust、約半分の速度）。ダンプ読み込み約 23ms。増分ではないが行単位でキャッシュ可能。
- two-face 0.5.3（2026-11-28、MIT/Apache-2.0）: bat の追加構文（TypeScript、Kotlin、SCSS など）を同梱。
- バイナリサイズ・メモリの公表値はない → 計測が必要。
- 推奨: syntect + two-face が低工数。

## 3. テキストバッファ
- ropey 1.x 安定、2.0.0-beta.1（2025-08）。crop 0.4.3。GUI のエディタ部品が持つバッファで足りる可能性が高い。

## 4. 自動更新
- Sparkle 2: 最新安定 2.10.1（2026-10-25）。macOS 12 以上。EdDSA 署名の appcast + Apple コード署名の照合。差分更新は未検証。
  - Rust バインディング `sparkle-updater` 0.2.0（2026-11-27、MIT、約 4.6k DL）は未成熟。objc2 で SPUStandardUpdaterController を直接呼ぶ方が確実。Sparkle.framework を同梱して署名する。
- Velopack 1.3.39（2026-10、MIT）: .pkg インストーラーを作るため配布形態が変わる。パッケージングに .NET の vpk が必要。
- cargo-packager-updater 0.2.3（2025-07）、self_update 1.3.4（2026-12-01）: .app の置き換えは弱い（未検証）。
- 推奨: Sparkle 2。

## 5. 既存ユーザーの移行（最重要）
- electron-updater の MacUpdater は latest-mac.yml から .zip を選び、Squirrel.Mac に渡す。
- Squirrel.Mac は、実行中アプリの designated requirement（SecCodeCopyDesignatedRequirement）に対して、更新物を `kSecCSCheckNestedCode | kSecCSStrictValidate | kSecCSCheckAllArchitectures` で検証する。zip 内の CFBundleIdentifier が一致する .app を選ぶ。
- 含意: 同じ Team ID・同じ署名識別子（com.snipdiff.app）で署名・公証した .app なら、Electron でなくても Squirrel.Mac 経由で入る見込み。`codesign -d -r-` で旧・新の DR を照合し、実際の旧 Electron ビルドから更新する試験が必須。
- GitHubProvider は /releases/latest のタグから latest-mac.yml を取得する。Electron 版の利用者がいる間は、最新リリースに latest-mac.yml（zip の sha512・サイズ付き）を載せ続ける必要がある。新アプリの更新は別の appcast を使える。
- 新しいバージョンは semver で大きい必要がある。

## 6. macOS 連携
- muda 0.22.2（メニュー）、arboard 3.7.0（クリップボード）、rfd 0.18.0（ファイルダイアログ）。
- dark-light 3.0.0 は macOS で 1 秒ごとにポーリングする → objc2 で effectiveAppearance を KVO 監視する方がよい。
- 旧設定は serde_json で `~/Library/Application Support/SnipDiff/config.json` を読む。

## 7. 紛らわしい Unicode
- unicode-security 0.1.3（TR39）は VS Code の方式（ASCII に似た文字の表 + 不可視文字の表）と異なる。VS Code の表（hediet/vscode-unicode-data 由来）の crate はない。現行アプリは translations.json の対象文字だけをツールチップに出しているので、その表を正とすればよい。

## 8. パッケージング・署名・公証
- apple-codesign（rcodesign）0.29.0（2024-11、MPL-2.0）: 更新が遅い。CI では macOS ランナーの codesign + notarytool が安全。
- cargo-packager 0.11.8（2025-11）: .app / .dmg を作れる。universal は aarch64 と x86_64 を lipo で結合。
