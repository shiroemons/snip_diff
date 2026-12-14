# SnipDiff

未保存テキスト差分ビューア - GitHub-like diff viewer for unsaved text

<div align="center">

![Version](https://img.shields.io/github/v/release/shiroemons/snip_diff?label=version)
![Platform](https://img.shields.io/badge/platform-macOS%2013%2B-lightgrey.svg)
![License](https://img.shields.io/badge/license-MIT-green.svg)

</div>

## 概要

SnipDiff は、保存していないテキスト同士の差分を、GitHub の diff に近い表示で確かめる macOS のアプリです。コードレビュー、文書の比較、設定ファイルの見比べなど、ファイルに保存する前に差分を見たいときに使います。更新の確認を除き、ネットワークにはつなぎません。

v2026.12.2 から、Rust と AppKit で作り直した版になりました。Electron 版から更新した場合は、[Electron 版からの移行](#electron-版からの移行)を読んでください。

作り直した版は、Electron 版より速く、使うメモリも少なくなりました。値は、同じ Mac で同じ回に測った中央値です（[計測の記録](docs/rust-migration/research/stage3-measurement.md)）。

| 項目 | Rust 版 | Electron 版 |
| --- | --- | --- |
| 起動からウィンドウの表示まで | 265ms | 355ms |
| 2 万行の貼り付けから差分の表示まで | 60ms | 287ms |
| 打鍵から差分の更新まで（p50） | 23.6ms | 246ms |
| アイドル時のメモリ（footprint） | 41.8 MiB | 237.2 MiB |
| 2 万行を読み込んだ後のメモリ | 112.5 MiB | 354.8 MiB |
| .app の大きさ | 約 11 MiB | 約 408 MiB |

## 主な機能

### 差分の表示

- 左の Before と右の After にテキストを入れると、下の差分パネルに差分を出します。入力を変えるたびに計算し直します。
- 表示の方式は Unified（1 列）と Side by Side（左右に並べる）です。差分パネルの幅が 900pt 以下のときは、Side by Side を選んでいても Unified で表示します。
- Compact は、行の背景色を消し、変わった文字だけを強調します。
- 差分の計算は、Monaco Editor（VS Code）の差分のアルゴリズムを Rust に移したものです。Electron 版と同じ結果を出します。
- 変更のない範囲は「⋯ N 行を非表示」に折りたたみます。表示メニューで展開できます。
- 次の変更・前の変更へ順に移れます（F7 / ⇧F7）。VoiceOver は「変更 2/5: 削除 2 行、追加 3 行」のように読み上げます。
- 追加行・削除行・hunk の数を、git と同じ数え方で出します。
- 通常の表示では、行番号の横に + と − の印を出します。色の区別が難しい場合も、変更の向きが分かります。

### 入力と編集

- シンタックスハイライトは 22 言語と Plain Text に対応します。
  - JavaScript、TypeScript、Python、Java、C#、C++、C、Go、Rust、PHP、Ruby、Swift、Kotlin
  - HTML、CSS、SCSS、JSON、XML、YAML、Markdown、SQL、Shell
- 改行コードは、左右それぞれ LF / CRLF / Auto から選びます。入力の中は LF にそろえ、コピーのときに選んだ改行コードにします。
- 貼り付けて置換（⌃⌘V）、クリア（⌘K）、左右の入れ替え（⇧⌘K）は、1 回の取り消しで戻せます。
- Tab と ⇧Tab で複数行の字下げを変えられます。Enter では、前の行の字下げを引き継ぎます。
- 検索（⌘F）は、入力と差分の両方で使えます。正規表現には対応しません。
- ツールバーで、空白の違いの無視と、入力側の折り返しを切り替えられます。

### 文字の確認

- 空白文字の表示は、表示しない / 単語間の 1 個以外 / 選択範囲だけ / 行末だけ / すべて から選びます。
- NUL や BEL などの制御文字は、記号で示します。
- 見えない文字（ゼロ幅スペースや双方向の制御文字など）と、紛らわしい文字（ラテン文字に似たキリル文字など）は、枠で囲みます。
- 枠の文字にマウスを置くと、日本語の説明を出します。キーボードでは、表示メニューの「カーソル位置の文字の説明を表示」で同じ説明を出せます。

### 外観と設定

- テーマは、ライト / ダーク / システム から選びます。
- 文字の大きさは 10〜36pt です（⌘+ / ⌘- / ⌘0）。
- 設定は、変えるとすぐに反映します。保存のボタンはありません。
- 設定は `~/Library/Application Support/SnipDiff/config.json` に保存します。Electron 版と同じファイルで、キーも同じです。

### 自動更新

- 新しい版を 12 時間ごとに確かめ、見つかったら macOS の標準の画面で知らせます。ダウンロードとインストールは、知らせた画面から始めます。
- **SnipDiff > 更新を確認…** で、いつでも確かめられます。
- 自動の確認は、設定の「一般」の「新しいバージョンを自動で確認」で止められます。

## スクリーンショット

<div align="center">

| Side by Side | Unified | Compact |
| :---: | :---: | :---: |
| <img src=".github/images/main.png" alt="Side by Side で差分を表示した画面" width="300"><br>*左右に並べた差分* | <img src=".github/images/unified.png" alt="Unified で差分を表示した画面" width="300"><br>*1 列にまとめた差分* | <img src=".github/images/compact.png" alt="Compact で差分を表示した画面" width="300"><br>*変わった文字だけを強調* |

</div>

## インストール

動作環境は macOS 13 以上です。Apple Silicon と Intel の両方で動きます（universal）。

### Homebrew（推奨）

```bash
brew install shiroemons/tap/snip-diff
```

### DMG から

1. [Releases](../../releases) から、最新の `SnipDiff-<版>-universal.dmg` を取ります。
2. DMG を開き、`SnipDiff.app` を Applications のフォルダにドラッグします。
3. SnipDiff を起動します。

公式のリリース（GitHub Releases と Homebrew）は、Developer ID で署名し、Apple の公証を通しています。通常は警告なしで開けます。開けないときは、**システム設定 > プライバシーとセキュリティ** の下に出る「このまま開く」を押してください。

## アップデート

自動更新を使っていれば、手で上げる必要はありません。

### Homebrew で入れた場合

```bash
brew upgrade shiroemons/tap/snip-diff
```

cask に `auto_updates true` を付けているため、名前を付けない `brew upgrade` では SnipDiff を上げません。

### DMG で入れた場合

1. [Releases](../../releases) から、最新の DMG を取ります。
2. 今の `SnipDiff.app` を終了し、新しい `SnipDiff.app` で置き換えます。

## Electron 版からの移行

Electron 版を使っていた場合は、Electron 版の自動更新（**SnipDiff > 更新を確認…**）で Rust 版に上がります。Electron 版の最後の版 v2026.10.1 から上がれることは、確かめてあります。

- 設定は、そのまま引き継ぎます。
- 最初の起動で、「新しい SnipDiff になりました」の案内を 1 回だけ出します。
- 2 回目の起動で、Electron 版が残したキャッシュなどを消します。`config.json` は消しません。
- 変わったことの一覧は、**ヘルプ > このバージョンの変更点** にあります。

次の機能はなくなりました。

- ミニマップ、単語補完、入力側のコードの折りたたみ
- 括弧の対応の強調と自動で閉じる機能、同じ語の強調、現在行の強調
- 複数カーソル、行の移動・複製・削除
- 括弧の後の Enter で字下げを深くする機能
- 検索の正規表現
- Unicode の文字の説明の「この文字を除外 / 無効化」
- アクセントカラーの設定（システムのアクセントカラーに従います）
- 構文の色つきのコピー

## 使い方

### 基本の流れ

1. 左の Before と右の After に、比べるテキストを貼ります。
2. 下の差分パネルに差分が出ます。
3. ⌘1 で Unified、⌘2 で Side by Side に切り替えます。⌘3 で Compact を切り替えます。
4. F7 で次の変更、⇧F7 で前の変更に移ります。

### 今の比較と次からの初期値

- ステータスバーで変えた文字の大きさ・空白文字の表示・インデントは、今の比較だけに効きます。設定ファイルには書きません。
- 次からの初期値は、設定ウィンドウ（⌘,）で変えます。変えた値は、今の比較にもすぐ反映します。
- 設定ウィンドウのタブは次の 2 つです。開発中のビルドだけ、「開発者向け」のタブも出ます。
  - 一般: テーマ、更新の自動確認
  - デフォルト: 文字の大きさ、空白文字の表示、インデント、改行コード、言語、比較の方式、Compact
- 各タブの「デフォルトに戻す…」で、そのタブの項目を最初の値に戻せます。

### キーボードショートカット

| キー | 操作 |
| --- | --- |
| `⌘,` | 設定を開く |
| `⌘K` | 両方の入力をクリア |
| `⇧⌘K` | 左右を入れ替え |
| `⌃⌘V` | フォーカス中の入力を、クリップボードの内容で置き換え |
| `⌘1` | Unified に切り替え |
| `⌘2` | Side by Side に切り替え |
| `⌘3` | Compact の切り替え |
| `F7` / `⌥⌘↓` | 次の変更 |
| `⇧F7` / `⌥⌘↑` | 前の変更 |
| `⌘+` | 文字を大きく |
| `⌘-` | 文字を小さく |
| `⌘0` | 文字を標準の大きさに |
| `⌥⌘1` | Before へ移動 |
| `⌥⌘2` | After へ移動 |
| `⌥⌘3` | 差分へ移動 |
| `⌘F` | 検索 |

すべての一覧は、**ヘルプ > キーボードショートカット一覧** にあります。

## 開発

### 必要なもの

- macOS と Xcode の Command Line Tools
- Rust（rustup で入れます）。版（1.100.1）と、universal のビルドに要る 2 つのターゲットは、`rust-toolchain.toml` で指定しています。
- cargo-deny（検査のスクリプトが使います）: `cargo install --locked cargo-deny`
- Node.js は、差分などの正解データ（`tests/fixtures/`）を `tools/diff-oracle/` で作り直すときだけ要ります。

### 起動とビルド

```bash
# 開発中の起動。Sparkle を含まないので、更新機能は使えない
cargo run -p snipdiff-mac

# .app を組み立てる（target/package/SnipDiff.app。署名はしない）
scripts/build-app.sh

# 動作確認用に ad-hoc で署名する（CODESIGN_IDENTITY を指定すると、その ID で署名する）
scripts/sign-notarize.sh app

# DMG を作る
scripts/make-dmg.sh
```

### 検査

```bash
# 整形・lint・テスト・ドキュメント・依存の検査（CI と同じ）
scripts/check-rust.sh

# 画面の台本（E2E）。台本ごとにアプリが起動し、Dock にアイコンが出る
scripts/bench/scenarios.sh
```

Rust のコードの書き方は [docs/rust-style.md](docs/rust-style.md)、性能の計測は [scripts/bench/README.md](scripts/bench/README.md) にあります。

### 構成

```text
crates/
  snipdiff-core/     GUI に依存しないロジック（差分・表示モデル・ハイライト・Unicode・設定）
  snipdiff-mac/      AppKit のアプリ本体（実行ファイルは SnipDiff）
packaging/           Info.plist のひな形と entitlements
scripts/             ビルド・署名・DMG・appcast などの配布のスクリプト
scripts/bench/       性能の計測と画面の台本
tests/fixtures/      差分・Compact・Unicode の正解データ
tools/diff-oracle/   正解データを作る Node のツール
docs/rust-migration/ 設計書・移行の計画・リリースの手順
```

`app/` などに残っている Electron 版のコードは、製品には含みません。後で消します。

### 技術スタック

| 分類 | 技術 |
| --- | --- |
| 言語 | Rust 1.100（edition 2024） |
| UI | AppKit（objc2・objc2-app-kit）、NSTextView |
| 差分 | Monaco Editor の差分のアルゴリズムの移植 |
| Compact の差分 | jsdiff の diffChars の移植 |
| シンタックスハイライト | syntect、two-face |
| 自動更新 | Sparkle 2 |
| lint・整形 | clippy、rustfmt、cargo-deny |
| パッケージング | シェルのスクリプト（`scripts/`） |

## トラブルシューティング

### 起動しない

- 初めて開くときは、[DMG から](#dmg-から)の最後の段落を読んでください。
- 直らないときは、アプリを入れ直すか、[Issues](../../issues) で知らせてください。

### 設定が初期値に戻った

`config.json` を読めなかったときは、`config.json.bak` に退避してから初期値で起動します。退避したファイルは `~/Library/Application Support/SnipDiff/` にあります。

### 「更新を確認…」が選べない

更新機能を読み込めなかった起動では選べません。設定の「一般」に「この起動では更新機能が使えません」と出ます。`cargo run` で起動した場合は、Sparkle を含まないため常に選べません。

## リリース

リリースは、GitHub Actions の `release.yml` を手で起動して出します。タグの push では動きません。

- 版番号は、0 埋めなしの CalVer（年.月.その月の連番。例: `2026.12.3`）です。
- 版を空にすると、日本時間の今日の年と月から作ります。
- 本番に出すには、environment `release` の承認が要ります。
- 正式版を出すと、Homebrew の cask も更新します。

手順は [Rust 版のリリースの運用手順](docs/rust-migration/release-operations.md)にあります。

## コントリビューション

バグの報告と機能の提案は、[Issues](../../issues) にお願いします。保守者は [shiroemons](https://github.com/shiroemons) です。

プルリクエストも歓迎します。

1. このリポジトリをフォークします。
2. 作業用のブランチを作ります（`git checkout -b feature/amazing-feature`）。
3. 変更をコミットします（`git commit -m 'feat: add amazing feature'`）。
4. ブランチを push します（`git push origin feature/amazing-feature`）。
5. プルリクエストを作ります。

### コミット規約

[Conventional Commits](https://www.conventionalcommits.org/) を使います。

- `feat:` 新機能
- `fix:` バグ修正
- `refactor:` リファクタリング
- `chore:` ビルド・設定の変更
- `docs:` ドキュメント
- `test:` テスト

## ライセンス

[MIT License](./LICENSE)

## 関連リンク

- [設計書](docs/rust-migration/design.md)
- [移行の計画](docs/rust-migration/plan.md)
- [リリースの運用手順](docs/rust-migration/release-operations.md)
- [手動確認の手順](docs/rust-migration/manual-checks.md)

---

<div align="center">

Made with ❤️ for developers who love clean diffs

</div>
