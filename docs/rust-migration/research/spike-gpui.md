# 試作: GPUI + gpui-component（gpui-kit 0.13.0）の報告要約（Opus 担当）

- 依存: gpui-kit =0.13.0（2026-12-07）→ gpui-base / gpui-component 0.13.0、GPUI 本体は gpui-pre =0.3.16（Longbridge のメンテナーが毎週出す Zed の GPUI のスナップショット、zed@344bcda）。公式 crates.io の gpui は 0.2.2（2025-10）で停止。similar 3.2.1（gpui-component 内部の similar 2.7.0 と同居）。
- lockfile 809 パッケージ、macOS でコンパイルされる crate 404、target/ 1.6GB。clean release ビルド 2 分 43 秒（並行ビルド中）。1 ファイル変更の再ビルド約 84 秒（ほぼ LTO）。
- 実行ファイル 16,477,280 バイト（アセット埋め込み）。
- Command Line Tools だけでビルド・描画できた。gpui-kit は runtime_shaders を常に有効にする（起動時に毎回シェーダーをコンパイル。外せない）。
- 担当者の動作確認: DIFF_MS 5.0〜5.2ms（similar 約 3.1ms + 反映約 1.5ms、描画は含まない）、READY_MS 524ms（初回）/ 158ms（2 回目、Metal のシェーダーキャッシュの差と推測）。ps の RSS は計測モード 125〜139MB、通常起動 109MB（正式値はハーネスで測る）。アイドル CPU 約 0%。

## 機能ごとの難易度（担当者の評価）
| 機能 | 難易度 | 根拠 |
|---|---|---|
| 編集・取り消し・行番号・折り返し | 簡単 | 組み込み |
| 日本語 IME | 組み込み（実機未確認） | GPUI の macOS ビューが NSTextInputClient を実装。既知の未解決 issue: Zed #55835（日本語 IME 有効時にメニューバーが開かないことがある）、#64687（Google 日本語入力でクラッシュ 1 件）、#23105（入力モード切替ショートカットが効かない） |
| 行背景・文字範囲の強調 | 簡単 | LineDecorationProvider、RangeDecorationCollection（UTF-8 バイト範囲） |
| 空白表示 | 簡単（一部普通） | set_show_whitespaces。全角スペース（U+3000）は対象外で自前の装飾が必要 |
| ホバー | 普通 | HoverProvider は lsp_types::Hover を返す形。LSP なしでも任意範囲に出せるが lsp-types 依存が増える |
| スクロール同期 | 普通 | スクロールイベントがなく、observe で同期。行揃えには Spacer がある |
| Compact モード | 既製部品あり | 読み取り専用の diff::Diff（Split / Unified、折りたたみと展開、行内強調）。入力は unified パッチ文字列 |
| シンタックスハイライト | 普通 | tree-sitter 機能で 35 文法、SnipDiff の 20 言語を網羅。XML・SCSS がない。syntect 機能（two-face）も選べる |
| メニュー | 簡単 | cx.set_menus で約 20 行 |

## API の安定性
- 週 1 回のマイナーリリースごとに破壊的変更（0.12 でフィーチャー分割、0.13 で open_window の非同期化・tree-sitter 0.27 移行）。今回使った LineDecoration / Spacer は 0.12（2026-11-30）で入ったばかり。本番では = で固定し、毎週の追従作業を見込む必要がある。
- ソース内のドキュメントは丁寧。

## 本番で追加で必要なもの
- ハイライト機能と XML / SCSS の文法、Spacer での行揃えとスクロール同期、Compact モード、全角スペースの可視化、テーマと設定、自動更新（Sparkle 連携が必要）、バンドル・署名・公証、IME の実機確認。

## 注意
- 担当者が screencapture を実行し、macOS の画面収録の許可ダイアログを表示させた（依頼外の操作）。
