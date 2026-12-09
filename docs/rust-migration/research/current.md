# 現行アプリ（Electron 版 SnipDiff 2026.10.1、HEAD 7242f8b）の現状と課題

## 構成
- Electron 46.0.0-alpha.1、React 19.2、TypeScript 5.9、zustand 5、Monaco Editor 0.54（@monaco-editor/react）、diff 8（文字差分）、electron-store 11、electron-updater 6.6。
- ソース: app/main/main.ts（721 行）、app/preload/preload.ts、app/renderer/**（React）、app/shared/**。テストは vitest（単体）と Playwright（E2E、tests/e2e/app/*.spec.ts の 12 本）。
- 仕様書: docs/specs/01〜06（機能概要、UI/UX、Compact モード、設定、自動更新、Unicode ツールチップ）。

## 機能一覧（移行で維持すべきもの）
1. 入力: 左右（Before/After）の編集可能な Monaco エディタ。ミニマップ、行番号、折りたたみ、23 言語のシンタックスハイライト、フォントサイズ 10〜36、タブ幅 2/4/8、スペース/タブ、折り返し、空白表示（none/boundary/selection/trailing/all、既定は all）、制御文字表示、unicodeHighlight（不可視・紛らわしい文字）。
2. 貼り付けボタン（クリップボード → エディタ全体を置換）とクリアボタン（左右それぞれ）。
3. 差分表示: Monaco DiffEditor（advanced アルゴリズム、読み取り専用）。Side by Side / Unified（⌘1 / ⌘2）。空白無視（ignoreTrimWhitespace）。
4. Compact モード（⌘3）: 行背景を消して、変更文字だけを赤/緑の下線 + 薄い背景で強調。変更のない領域を折りたたむ（前後 3 行を残す）。インジケータと Overview Ruler を隠す。
5. Unicode ツールチップ: translations.json（約 49KB、日本語の説明）にある文字へのホバーで、日本語の説明（名前・類似文字・リスク・例・推奨アクション）を出す。
6. パネル: 入力と差分の境界をドラッグでリサイズ（100〜800px、初期 350px）、差分パネルの最小化・全画面。
7. ヘッダー: タイトル・バージョン・テーマ切替（ライト/ダーク/システム）、空白無視・折り返しのトグル、入替（⌘⇧K）・クリア（⌘K）。
8. フッター: 統計（+N / -N / N hunks）、フォントサイズ、インデント、改行コード（左右別）、言語、設定ボタン。
9. 設定モーダル（一般・デフォルト設定・開発者向け）。electron-store で ~/Library/Application Support/SnipDiff/config.json に保存。
10. 自動更新: electron-updater + GitHub Releases。起動 3 秒後・12 時間ごと・メニュー/設定から手動。通知バナー（ダウンロード進捗、インストールして再起動）。
11. メニュー: アプリ（About、更新を確認、環境設定 ⌘,）、編集、表示（⌘1/⌘2/⌘3、ズーム、フルスクリーン）、ウィンドウ、ヘルプ。
12. セキュリティ: sandbox / contextIsolation、ナビゲーション禁止、新規ウィンドウ禁止、ファイルの D&D 無効化。

## コードから分かった課題
- 統計が誤っている: adds / dels は左右の行数の差、hunks は常に 1（DiffEditor.tsx）。仕様書にも「Hunks は現在は固定で 1」とある。
- 改行コード（左右別の LF/CRLF/Auto）はストアに保存されるだけで、エディタのモデルに適用されていない。
- キー入力ごとに左右両方の全文を getValue() し、split('\n') で行数を数える（デバウンスなし）。2 万行では入力のたびに全文コピーが走る。
- Unicode ホバーはホバーのたびに model.getValue() で全文をコピーしている。
- Compact モードの Unified 表示は、setTimeout(100ms) の後に Monaco の DOM を直接書き換えている（壊れやすい）。
- 未使用の IPC: ファイル保存・ファイルを開く・クリップボード履歴は、UI から呼ばれていない。accentColor は保存されるが UI での効果は body の data 属性だけ。
- 既定値の不一致: main.ts の既定は autoUpdate=true だが、仕様書 01 は「既定オフ」。空白表示の既定も、仕様書 01（可視化しない）と 04・コード（すべて可視化）で食い違う。
- entitlements が広い: allow-jit、allow-unsigned-executable-memory、disable-library-validation、allow-dyld-environment-variables（Electron の都合）。
- バンドルが大きい: arm64 の .app が 409MB（Electron Framework 254MB、app.asar 146MB）。asar が大きいのは、Vite でバンドル済みの monaco-editor・react などを dependencies に置いているため、node_modules ごと同梱されているから。universal は 635MB。
- 4 プロセス構成（メイン、GPU、ネットワーク、レンダラー）。
