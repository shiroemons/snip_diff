# 周辺 crate の実測（2026-12-09、Apple M4 Pro、試作 3 件のビルドと並行して計測したため絶対値は参考値）

計測プログラムはその場限りのもので、リポジトリには入れていない。release プロファイルは lto=fat、codegen-units=1、strip。

## 言語対応（syntect 5.3.0 + two-face 0.5.3）
- 23 言語すべてを拡張子から解決できた（plaintext、JavaScript、TypeScript、Python、Java、C#、C++、C、Go、Rust、PHP、Ruby、Swift、Kotlin、HTML、CSS、SCSS、JSON、XML、YAML、Markdown、SQL、Shell→Bash）。
- 構文セットの読み込み: 1.2〜1.4ms（遅延デシリアライズ）。構文数 221（fancy）/ 228（onig）。

## 行差分（データ: 各 20,000 行、100 行ごとに 1 行変更 = 200 ハンク）
| crate | アルゴリズム | 時間 |
|---|---|---|
| similar 3.2.1 | Myers（行） | 1.75〜2.11ms |
| imara-diff 0.2.0 | Histogram + postprocess_lines | 2.93〜3.12ms |

## シンタックスハイライト（実コード: react-dom-client.development.js の先頭 20,000 行、758KB）
| 方式 | 全行を先頭から一括処理 | 実行ファイル（確認プログラム全体） |
|---|---|---|
| syntect + two-face（fancy-regex、純 Rust） | 2,831ms | 3.2MB |
| syntect + two-face（Oniguruma、C） | 790ms | 2.4MB |
| tree-sitter 0.27.2 + tree-sitter-javascript 0.25.0 | 構文解析 44〜51ms + ハイライト 122〜171ms | 2.1MB（JS の文法 1 つだけ） |

所見:
- どの方式でも 2 万行の一括処理はキー入力の予算（16ms）を超える。表示範囲を先に、残りをバックグラウンドで処理する設計が必要（Monaco も表示範囲優先のトークン化をしている）。
- syntect は行ごとの解析状態を保存すれば途中から再開できる。tree-sitter は増分パースができる。
- 計測データ（"Line N: Original content ..."）を JavaScript として解析すると、`for` を文の開始と解釈して状態が崩れ、エンジンごとに結果が変わるため、ハイライトの比較には実コードを使った。
