# Rust ネイティブ GUI の候補（Tauri 以外、2026-12-09 時点、Sonnet 調査）

出典: crates.io API、GitHub API・README・CHANGELOG。「未検証」は一次情報で確認できなかったもの。

## 横断的な所見
- SnipDiff に必要な部品（23 言語のハイライト、範囲ごとの背景、ホバー、日本語 IME を備えた 2 ペインのエディタと、独自の差分ビュー）をそのまま持つ候補はない。
- メモリ・サイズの比較できる公表値はほぼない（逸話のみ。GPUI のアイドル約 88MB と Electron の約 150MB を比べた記事があるが、方法は不明）。→ 試作して footprint で実測する。
- ネイティブのメニューバーは muda 0.22.2 が標準。

## 候補ごとの要点
| 候補 | 最新版・状況・ライセンス | エディタ機能 | macOS の日本語 IME | メニュー | アクセシビリティ | 描画・アイドル |
|---|---|---|---|---|---|---|
| GPUI + gpui-component（リポジトリは longbridge/gpui-kit に改名） | gpui 0.2.2（crates.io は 2025-10 で古い。gpui-kit は gpui-pre / gpui-fast のフォークを固定）。gpui-component 0.13.0（2026-12-07、毎週リリース、Apache-2.0）。1.0 前で破壊的変更が多い | 最も揃っている。tree-sitter ハイライト、20 万行対応をうたう仮想化、折り返し、折りたたみ、行番号、RangeDecoration（バイト範囲の塗り）、LineDecoration（行背景）、ホバー（LSP 経路） | NSTextInputClient 実装あり。未解決: Zed #64687（Google 日本語入力で NSTextInputContext がクラッシュ）、#64389（変換中の選択範囲の扱い）。実機での IME 試験が必須 | 組み込み | AccessKit | Metal。ビルドに完全な Xcode が必要（runtime_shaders 機能で回避できる可能性） |
| Iced 0.14.0（2025-12、MIT） | 1 年リリースなし | text_editor + syntect。行番号・範囲背景・ホバーなし | 0.14 で IME 対応 | muda が必要 | 弱い（#552 未解決） | wgpu / tiny-skia |
| egui 0.38.0（2026-12-01） | 活発 | TextEdit。行番号・範囲背景なし。巨大テキストは全体をレイアウトするため遅い（未検証） | 0.35 で大幅改善 | ウィンドウ内メニューのみ | AccessKit | wgpu / glow |
| Slint 1.19.1（GPL-3.0 / ロイヤリティフリー / 商用の三択） | 活発 | TextEdit はプレーンテキストのみ | winit の preedit | MenuBar（macOS では muda でネイティブ） | AccessKit | ソフトウェア描画も可。最小フットプリント（約 30MB の逸話のみ） |
| Floem 0.2.0（2024-11） | crates.io で停滞 | エディタビューあり | IME の未解決課題あり | なし | 弱い | wgpu |
| Makepad 1.0.0 | 独自 DSL | code_editor は未完成 | 未検証 | 未検証 | 未検証 | Metal |
| Freya 0.5.4 | API 変動大 | code-editor 機能あり。範囲背景・ホバーの記載なし | 未成熟（#2248） | 未検証 | AccessKit | Skia（バイナリが重い） |
| Xilem / Masonry 0.5.0 | 実験的 | 基本的な TextArea のみ | 未成熟 | なし | AccessKit | Vello |
| Dioxus Native（Blitz） | ベータ | コードエディタなし | 弱い | muda | AccessKit | Vello |
| Dioxus Desktop / wry + tao（Monaco 維持） | wry 0.58.2、tao 0.38.0 | Monaco そのまま | WKWebView のネイティブ IME | muda | WebKit | WKWebView（Monaco と React は WebKit の WebContent プロセスで動き続ける） |
| 純 AppKit（objc2 + NSTextView） | objc2-app-kit 0.3.2（2025-10） | NSTextView が IME・取り消し・検索・アクセシビリティを提供。ハイライトと差分背景は一時属性で可能。ツールチップは NSToolTipAttributeName。行番号・空白表示は自作 | 最良（Apple 純正） | NSMenu | 最良（VoiceOver） | Core Animation |

## 調査者の上位 3 候補
1. GPUI + gpui-component: 既製のエディタが最も揃う。リスクは 1.0 前の API 変動、git 依存・フォーク依存、完全な Xcode が必要、日本語 IME の未解決課題、メモリ未計測。
2. wry + tao + muda（Monaco 維持）: 移行コスト最小。ただし WebKit プロセスに Monaco と React が残るため、省メモリの効果は限定的。
3. 純 AppKit（objc2 + NSTextView）: IME・アクセシビリティ・macOS 連携が最良で、フットプリントも最小と見込まれる。ただし差分ビュー・ハイライト・行番号は自作。

不採用: Slint（TextEdit が弱い）、egui（巨大テキストを仮想化しない）、Iced（装飾・行番号・アクセシビリティがない）、Floem（停滞）、Makepad / Freya / Xilem（IME が未成熟）、Blitz（ベータ）。
