# 試作: wry + tao + muda（現行の React + Monaco をそのまま WKWebView に載せる）の報告要約（Sonnet 担当）

- 依存: wry 0.58.2、tao 0.38.0、muda 0.22.2、serde_json。clean release ビルド約 13 秒。
- 実行ファイル 1,157,776 バイト。Spike.app は 22MB（うち約 21MB が現行のレンダラー資産 dist/renderer）。
- レンダラーは `snipdiff://localhost/...` のカスタムプロトコルで配信（MIME 付き、パストラバーサル拒否、ポートなし）。Monaco のワーカーは動作（差分が約 0.3 秒で出るため。Web Inspector での直接確認はしていない）。
- 担当者の動作確認: READY_MS 505〜686ms（main() から Monaco 4 つが揃うまで）、DIFF_MS 237〜314ms（貼り付けイベントで 2 万行を注入してから差分の強調が出るまで、JS で計測）。
- 注入方法の問題: E2E と同じ「textarea に値を入れて input イベント」は WKWebView では極端に遅い（200 行で約 2 秒、1000 行で 39.7 秒、2 万行は 120 秒超で WebContent が CPU 100%）。合成の paste イベントに切り替えた。Chromium では起きない、Monaco の非 Chromium 経路の問題と推測。
- WebKit の XPC プロセスが 3 つ増える（WebContent、GPU、Networking。いずれも ppid 1 でアプリの子ではない）。2 万行読み込み時の WebContent の RSS は約 420MB。
- IME: WKWebView の NSTextInputClient が Monaco の隠し textarea に変換イベントを渡す（実機未確認）。
- 本番で必要なもの: window.electron の代わりの IPC ブリッジ、メニュー、設定、更新（Sparkle など）、署名・公証、資産の埋め込み、onMount を待つ正しい合図。
- 副作用: ~/Library/Caches/com.snipdiff.spike.wry などの WebKit のデータが作られる（後で削除する）。
