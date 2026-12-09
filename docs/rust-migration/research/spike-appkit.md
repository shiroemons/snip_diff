# 試作: 純 AppKit（objc2 + NSTextView、TextKit 1）の報告要約（Opus 担当）

- 依存: objc2 0.6.5、objc2-foundation 0.3.2、objc2-app-kit 0.3.2（default-features=false で使うクラスだけ有効化: Foundation 15、AppKit 28）、similar 3.2.1。間接依存は objc2-encode、objc2-core-foundation、bitflags だけ。
- clean release ビルド 14.8 秒（features を絞らないと 27.0 秒）。実行ファイル 784,544 バイト、Spike.app 772KB。リンク先は AppKit / Foundation / CoreFoundation / libobjc / libSystem のみ。
- コード: main.rs 671 行、diff.rs 214 行（単体テスト 5 件、日本語・絵文字の UTF-16 位置ずれを確認）。unsafe ブロック 14 個（すべて SAFETY コメント付き）。
- 担当者の動作確認: DIFF_MS 73〜77ms、READY_MS 150〜280ms。ps の RSS は計測モード約 128MB、空のウィンドウ約 93MB（正式値はハーネスで測る）。
  - DIFF_MS の内訳: NSString → Rust String の取り出し 9ms、差分（similar の行 + 文字）2.6ms、一時属性の適用 62ms（一時属性の追加が文書全体のグリフ生成を誘発。事前にグリフを作ると適用は 1.1ms）。
  - 編集後の再計算: 15〜21ms（取り出し 9〜13ms、差分 3ms、適用 4〜5ms）+ 150ms のデバウンス。
- 構成: NSTextStorage → NSLayoutManager → NSTextContainer を手で組み、TextKit 2 を作らせない（textLayoutManager が nil であることを確認）。allowsNonContiguousLayout = true。差分ビューはエディタと同じ NSTextStorage を共有し、レイアウトマネージャーだけを別にした（テキストの複製なし）。
- 自己テスト（SNIPDIFF_SELFTEST_EDIT）: insertText:replacementRange: で挿入 → textDidChange → 再計算 → 強調 → undo で元に戻る、を確認。画像確認はオフスクリーン描画（cacheDisplayInRect）で行い、画面収録の権限は使っていない。

## 機能ごとの難易度（担当者の評価）
| 機能 | 難易度 | 根拠・方法 |
|---|---|---|
| 編集・取り消し | 簡単 | NSTextView の設定だけ。スペルチェック・置換・リンク検出は 2 万行で重いので必ず止める |
| 日本語 IME | 簡単 | アプリ側のコード不要（NSTextView が NSTextInputClient）。変換中（hasMarkedText）は再計算を飛ばすだけ。実機未確認 |
| 行背景 | 簡単 | 一時属性の背景色を改行まで付けると行の右端まで塗られる |
| 文字範囲の強調 | 簡単〜普通 | 一時属性。UTF-16 位置の変換が手間 |
| 行番号 | 普通（未実装） | NSRulerView のサブクラス、約 150 行の見込み |
| 空白表示 | 普通（未実装） | NSLayoutManager のサブクラスで drawGlyphsForGlyphRange 後に「·」「→」を描く。表示範囲だけ。約 100 行 |
| 折り返し | 簡単 | widthTracksTextView などの切り替え |
| ホバー | 普通（未検証） | 一時属性のツールチップは効かない見込み。addToolTipRect + view:stringForToolTip:point:userData: で文字位置から引く |
| スクロール同期 | 簡単（実装済み、約 30 行） | NSViewBoundsDidChangeNotification。行対応で揃えるのは普通 |
| Unified / Compact | 普通 | 差分から Unified 用の NSTextStorage を別に作り、行の種類と新旧行番号は Rust 側で持つ。折りたたみは「⋯ N 行」行 + リンクで展開 |
| 左右の行揃え | 普通 | NSLayoutManagerDelegate の paragraphSpacingBefore で、レイアウトマネージャーごとに余白を入れる |
| syntect の色付け | 少量なら普通、2 万行は難しい | 一時属性で文字色を重ねる。バックグラウンドで解析し、行ごとの状態をキャッシュし、表示範囲だけに適用 |

## 気になる点・本番での対策（担当者の提案）
- 4 つのレイアウトマネージャーが裏でレイアウトを進めるときの CPU とメモリ。
- 編集ごとの全文取り出し（9〜13ms）→ Rust 側にテキストの写しを持ち、NSTextStorage のデリゲートで差分更新する。
- 初回のグリフ生成 → 強調を表示範囲だけに適用するか、背景を自前で描く。
- 差分計算をバックグラウンドへ移し、similar に期限を付ける。
- 完全な Xcode がないので XCTest の UI テストは使えない。ロジックは純 Rust でテストできる。
- バイナリの minos が rustc 既定の 11.0（MACOSX_DEPLOYMENT_TARGET=13.0 で揃えるべき）。
