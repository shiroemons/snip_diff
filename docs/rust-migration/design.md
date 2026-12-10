# SnipDiff Rust 移行 設計書

SnipDiff を Electron から Rust（純 AppKit）に移すための設計である。方式の選定理由、core と GUI の構成、差分・描画・入力・ハイライト・更新・移行・テスト・性能の予算を定める。段階ごとの作業と判断点は plan.md、調査と計測の記録は research/ にある。

## 0. 結論
- GUI は **純 AppKit（objc2 + objc2-app-kit、NSTextView / TextKit 1）**。
- ロジックは GUI 非依存の `snipdiff-core` に集める。差分は **Monaco の advanced アルゴリズム（DefaultLinesDiffComputer、MIT）を Rust に移植**し、現行と同じ結果を出す。ハイライトは syntect + two-face（純 Rust の fancy-regex）、更新は Sparkle 2。
- 次点は GPUI + gpui-component。wry + Monaco 維持は採らない。
- 根拠は research/baseline.md（同じハーネスでの実測）と research/spike-*.md。AppKit 試作はアイドル時のメモリが Electron 版の約 12%（26.9 MiB 対 227.5 MiB）、2 万行で約 19%（68.1 MiB 対 355.5 MiB）、ウィンドウ表示が約半分（183ms 対 351ms）。GPUI 試作も速いが、メモリは AppKit の約 2 倍で、日本語 IME とアクセシビリティに不安が残る。wry 試作は WebKit のプロセスでメモリが Electron 版より大きく、目的に合わない。

## 1. 候補の比較
| 観点 | 純 AppKit | GPUI + gpui-component | wry + Monaco 維持 | 現行 Electron |
|---|---|---|---|---|
| 実行ファイル / .app（試作、arm64） | 0.78MB / 0.77MB | 16.5MB / 16MB | 1.2MB / 22MB | - / 409MB |
| .app の見込み（製品、universal） | 10MB 前後（syntect と構文データ、Sparkle、2 スライス。推測） | 40MB 前後（推測） | 25MB 前後（推測） | 635MB（実測） |
| 依存（試作） | objc2 系 4 crate + similar | 404 crate | wry / tao / muda + WebKit | Electron + npm |
| clean ビルド（試作） | 15 秒（製品は 1 分前後の見込み） | 2 分 43 秒 | 13 秒 | - |
| ウィンドウ表示（実測、中央値） | 183ms | 194ms | 224ms | 351ms |
| アイドル時の footprint（実測） | 26.9 MiB（1 プロセス） | 59.2 MiB（1 プロセス） | 269.2 MiB（4 プロセス） | 227.5 MiB（4 プロセス） |
| 2 万行読み込み後の footprint（実測） | 68.1 MiB | 82.8 MiB | 553.0 MiB | 355.5 MiB |
| 2 万行の差分（試作の DIFF_MS） | 73.6ms（一時属性 62ms を含む） | 5.0ms（表示範囲だけ描く方式） | 303ms | （貼り付けから差分の一致まで 291ms。起点が違う） |
| 読み込み後の CPU（30 秒） | 0.01 秒 | 0.00 秒 | 1.22 秒 | - |
| 日本語 IME | Apple 純正（NSTextView） | 自前 NSTextInputClient、未解決 issue あり | WKWebView 経由 | Chromium |
| アクセシビリティ | VoiceOver 標準 | AccessKit（部分的） | WebKit | Chromium |
| API の安定性 | 安定 | 毎週の破壊的変更 | 安定 | - |

## 2. 構成
```
Cargo.toml（ワークスペース、Cargo.lock をコミット）
crates/
  snipdiff-core/   GUI 非依存のロジック
  snipdiff-mac/    AppKit のアプリ本体（bin）。unsafe は ffi/ 以下に集める
  xtask/           開発用の生成・検査（Unicode の表の取り込み、バンドル組み立て）
tools/diff-oracle/ 正解の出力を作る Node のツール。monaco-editor@0.54.0 と diff@8.0.2 を package.json とロックファイルで固定する（Electron 版を消した後も動く）
packaging/         Info.plist.in、Credits.rtf、空の entitlements、icon.icns
scripts/           sign-notarize.sh、make-latest-mac-yml.sh、make-appcast.sh、verify-migration.sh、bench/
tests/fixtures/    diff-oracle で作った差分・Compact・Unicode のフィクスチャ（JSON）
```
- 移行が終わるまで Electron 版（app/、package.json）は残し、CI も両方回す。切り替えのリリースで Electron 版を削除する。
- 併存の間、Electron 版のリリース（`v*.*.*` のタグで動く release.yml）は今のまま。Rust 版のリリースのワークフローは別のトリガー（手動実行）で動かし、同じリリースに 2 つの latest-mac.yml が付かないようにする。切り替えのリリースで、`v*.*.*` を Rust 版のワークフローに移す。

### 2.1 snipdiff-core のモジュール
| モジュール | 役割 |
|---|---|
| text | 改行の正規化（内部は常に LF）、改行コードの検出（多い方）とコピー時の変換、行分割、行頭位置の索引、UTF-16 の列の計算 |
| diff | Monaco の advanced の移植と、Compact 用の jsdiff の diffChars の移植（3 章） |
| stats | 追加行・削除行・ハンク数（ハンク = 差分の変更ブロック 1 つ） |
| view | 差分を「見える行 + すき間」の表示モデルに射影（4 章）、表示モデルどうしの差分（4 章）、空白表示の 5 モードの判定、折りたたみ、表示モデルから描画命令（行・列の範囲・種類・色の役割）を作る純関数。描画命令には RGBA の値でなく色の役割（追加行の背景など）を入れ、外観や色の調整でスナップショットが揺れないようにする |
| session | 状態遷移の純関数: コマンド（貼り付け、入替、クリア、表示切替、設定変更など）と現在の状態から、次の状態と副作用（再計算の依頼、設定の保存など）を返す。diffStore のテストはここへ移す |
| engine | ワーカーの取り決め: 最新の入力だけを持つ枠、世代番号、panic の捕捉（catch_unwind。捕まえたらエラーとして返し、ワーカーは止めない）。結果をメインスレッドへ渡す口は外から注入する（テストでは同期的に呼べる） |
| compute | 差分の計算の 3 段（行の索引・差分・Side by Side の射影）を 1 つの関数にし、段ごとの時間を返す。アプリのワーカーと core のベンチ（examples/diff_bench.rs）の両方から呼び、ベンチが測る範囲をアプリの core の部分とそろえる（6 章の 3） |
| unicode | 不可視・紛らわしい文字の検出と説明文（8 章） |
| highlight | syntect + two-face。左右それぞれの解析、解析状態の保存（数十行ごと）、結果の表（左右, 元の行, 入力の版）、行ごとの中断（7 章） |
| text の LineIndex | 行頭位置の索引。入力側の行番号は、ワーカーの結果を待たずにメインスレッドでこれを使う（変換中の文字もワーカーには送らないため。変換中の文字も行数に入れる）。まずは全文から作り直す（2 万行で 1ms 未満の見込み）。didProcessEditing で「古い」印を付け、ルーラーが描く直前など最初に索引を読むときに 1 回だけ作り直す（タイマーで次のランループに回すと、最初のフレームのコミットの後になり、Enter の直後に 1 フレームだけ古い行番号が出るため）。段階 1 の内訳で作り直しが 1ms を超えたときだけ、`apply_edit(editedRange, changeInLength, 編集後の editedRange の中身 &[u16])` の差分更新にする（差分更新は行番号がずれる不具合の元になるため、必要が測れてから入れる）。切り替えるときは「ランダムな編集の後で、apply_edit の結果が全文から作り直した結果と一致する」性質テストを一緒に入れる |
| settings | config.json の読み書きと検証（11 章） |
| constants | パネルの上下限、折りたたみの行数、言語一覧など |

- テキストの正本は UTF-16 のコードユニット列（`Vec<u16>`）、位置の正本は（行, UTF-16 の列）。NSString（NSRange）と Monaco（差分の文字範囲・フィクスチャ）がどちらも UTF-16 なので、境界での変換をなくす。NSString からは getCharacters:range: で写すだけ（memcpy 相当。試作の to_string は 9〜13ms かかった）。UTF-8 の文字列は syntect に渡す行の分だけ作り、結果の範囲を行の中で UTF-16 に変換する。行分割と trim は JS と同じ動きで自作し、孤立サロゲートもテストに入れる。サロゲートペア・結合文字の境界をテストで固める。Monaco はサロゲートペアの途中で範囲を切ることがあるので、その位置も表せる。
- テキストは内部で常に LF（CRLF と CR は入力の時点で LF にする）。改行の違いは差分に出ない（現行の normalizeEOL=true と同じ）。
- 行の区切りは LF だけ（Monaco と同じ）。TextKit は U+2028・U+2029・U+0085 でも改行するため、入力側・差分側とも NSLayoutManagerDelegate（shouldUseAction:forControlCharacterAtIndex:）で改行させず、記号として描く。行番号は TextKit の段落ではなく core の行の索引から出す。
- 文字列の trim は JS の String.prototype.trim と同じ文字集合で書く（Rust の trim とは U+FEFF と U+0085 の扱いが逆なので、そのまま使わない）。
- core が返す範囲は、release ビルドでも行数・列数の内側にあるかを確かめてから NSRange にする（Monaco の validatePosition に当たる処理。範囲外の NSRange は例外で落ちるため）。

### 2.2 状態の正本表
| 状態 | Rust 版の正本 | 現行の挙動 | 扱い |
|---|---|---|---|
| 入力テキスト（左右） | 各入力の NSTextStorage。差分計算には `Vec<u16>` の写しを渡す | Monaco のモデル。store の buffer.content は使われていない | 維持 |
| 言語 | セッションに 1 つ（左右共通） | left.lang を左右に適用 | 維持 |
| 改行コード（左右） | セッションの左右別の値（LF / CRLF）。テキストは LF で持ち、コピー時にこの値で変換する | ラベルとして保存されるだけ。Monaco のモデルの改行は setValue で多い方に揃う | 修正（18 章） |
| 表示オプション | セッションの DiffOptions | store の options | 維持 |
| 統計 | 差分結果から導出（保存しない） | 行数の差と固定 1 | 修正 |
| テーマ・既定値・devMode | settings（config.json） | electron-store | 維持 |
| accentColor | config.json に保持するだけ | 設定画面で青 / 緑を選び、ボタンなどの色が変わる | 削除（システムのアクセント色に従う。キーは保持） |
| 更新の状態 | Sparkle | isUpdateAvailable と独自バナー | 置き換え |
| 最終確認時刻 | Sparkle（UserDefaults の SULastCheckTime） | localStorage の lastUpdateCheck | 置き換え |
| パネルの高さ・最小化・最大化 | ウィンドウの状態 | usePanelResize | 維持（数値は 9 章） |
| 折りたたみの展開状態 | 射影の状態。再計算のときは古い領域をずらして引き継ぐ（4 章） | Monaco 内部 | 維持 |

session のコマンドが改行コードと文字の大きさをどう変えるかは、次のとおり。現行の画面の入替とクリアは文字だけを動かし、store の swapBuffers と clearBuffers は使われていない。

- 入替では、改行コードもテキストと一緒に入れ替える。改行コードはコピー時の変換に使う、テキストの持ち物だからである。
- クリアでは、改行コードを変えない。
- 設定の既定値を反映するとき、defaultEOL が auto なら左右の改行コードを変えない。テキストは LF で持つので検出し直せず、今の値が貼り付けのときの検出の結果である。
- 文字の大きさの ⌘+ と ⌘- は、10〜36 の偶数（現行の選択肢）を 1 つずつ動き、端で止まる。

## 3. 差分エンジン
- Monaco 0.54 の `vs/editor/common/diff/defaultLinesDiffComputer/` を移植する（computeMovedLines を除いて約 1,270 行。範囲の型の rangeMapping・lineRange などを足すと 1,500〜2,000 行を見込む）。行の対応づけ（DP と Myers、タイムアウト付き）、文字単位の精緻化、単語境界への拡張、短い一致の結合（removeShortMatches、removeVeryShortMatchingTextBetweenLongDiffs など）、ignoreTrimWhitespace を含める。移動検出（computeMovedLines）は現行が使っていないので移植しない。
- ignoreTrimWhitespace の定義は Monaco に従う: 行の前後の空白を除いて比較し、それで等しい行は変更にしない。行の中の空白の変化は変更として残す。
- 文字単位の処理は Monaco と同じく UTF-16 のコードユニット列で行う（単語境界や短い一致の判定を Monaco と一致させるため）。
- Compact の文字範囲: 現行は Monaco の文字単位の変更（charChanges）ごとに、jsdiff 8 の diffChars（コードポイント単位、Array.from で分割）で計算し直している（useCompactMode.ts の 83 行・232 行）。Rust 版も同じにするため、jsdiff の base.js（約 250 行、BSD-3-Clause）の Myers を移植する。
  - 移植するのは「charChange ごとに diffChars で計算する」部分だけ。現行の DOM の照合（.char-delete の span を textContent で探す処理）は移植しない。
  - 分割は Array.from と同じく、UTF-16 を decode_utf16 でコードポイントに分け、孤立サロゲートは 1 要素とする。結果のコードポイントの位置は UTF-16 の列に直してから、charChange の開始位置に足す。絵文字を含む charChange をフィクスチャに入れる。
  - 現行の diffChars には上限がない（maxEditLength も timeout も渡していない）。Monaco が時間切れで範囲全体を 1 つの変更にした後に全文を比べると O(N·D) になる。実際に現行の Electron 版で、2 万行の全面置換の後に Compact をオンにすると、3 回とも 60 秒以上固まった（research/baseline.md）。
  - 移植版には上限を付ける。主な上限は、実行時間に左右されない作業量にする: 1 回の diffChars の maxEditLength は 4,096、Compact の再計算全体の作業量（jsdiff の編集距離の探索の歩数の合計）にも上限を置き、200 個の charChange で共有する。壁時計の上限を主にすると、遅い機械（x86_64 の古い Mac など）やハイライトの計算中に、後ろの charChange だけが粗くなり、同じ入力でも見た目が揺れてシナリオテストも不安定になるため。壁時計の期限は保険として、再計算全体で 1 つ（Monaco の DateTimeout と同じ形）を大きめ（500ms）に置く。jsdiff の timeout は diffChars 1 回ごとの期限（base.js の 38・39 行）なので、そのままでは charChange の数だけ延びるため、使わない。6 章の 2 の取り消しも同じ判定の場所で行う。上限を超えた charChange は Monaco の文字範囲をそのまま塗る。作業量の上限の値は段階 2 の計測で、対応する最も遅い機械でも 16 章の 150ms に収まるように決める。この経路もフィクスチャと engine のテストに入れる。
  - jsdiff も、1 歩進むたびに経路の部品を作り、要らなくなった部品の片付けは GC に任せている（base.js の addToPath、138〜151 行）。maxEditLength 4,096 では 1 回で最大で約 1,700 万個になりうるので、Myers と同じ経路の表に置く（下のメモリの項）。jsdiff 用の操作（枠ごとの oldPos、枠を空にする、先頭の部品の置き換え）は、段階 2 で表に足す。
  - 上限に当たったときの結果は現行と変わる（現行は固まる）。これは現行の不備を直すもので、18 章の表に書く。jsdiff との一致を確かめるフィクスチャは、上限に当たらない入力を対象にする。
- 正しさの基準: tools/diff-oracle で入力の組から Monaco（maxComputationTimeMs=0、時間切れなし）と jsdiff の出力を JSON にしてフィクスチャとし、Rust の出力が行範囲・文字範囲（UTF-16 の列）とも一致することを確かめる。入力は、日本語、絵文字（サロゲートペア。上位サロゲートが同じ絵文字の置換を含む）、結合文字、U+2028・U+2029・U+0085・U+FEFF、空白のみの変更、大きな置換、差分 0 件、先頭・末尾の変更、2 万行を含める。
- 固定のフィクスチャに加えて、小さいランダムな入力を作って diff-oracle と Rust の出力を突き合わせる試験を CI で回す（Node が要るので、core の通常のテストとは別のジョブ）。
- 計算時間の上限は Monaco と同じ 5 秒。超えた段階は Monaco と同じく「その範囲全体を 1 つの置換」とし、「簡易表示」と示す（6 章）。時間に依存する結果はフィクスチャにできないので、テストでは時計を差し替えて時間切れを決定的に起こす。同じ判定で、新しい世代が来たら計算を取り消す（6 章の 2）。engine のテストに「全面置換の計算中に次の入力が来たら、古い計算が止まり、新しい結果だけが届く」を入れる。
- Rust の移植は JS より速いので、5 秒の上限に当たる入力は現行より減る（現行で簡易表示になる入力でも、細かい差分が出ることがある）。改善だが、簡易表示の出る条件が現行と変わるので 18 章に書く。フィクスチャは時間切れなしで作るので、比較には影響しない。
- メモリ: Monaco は行の対応づけの後に残った範囲全体を文字単位の Myers にかけ（defaultLinesDiffComputer.js の 159〜166 行）、その範囲の大きさに上限はない。Myers は進むたびに経路（SnakePath）を作り、要らなくなった経路は GC が片付ける（myersDiffAlgorithm.js の 59 行）。移植では、経路を持ち分の数を数える表（core の diff/path_pool.rs）に置く。段は 1 本の Vec に並べ（1 段 20 バイト）、届かなくなった段はその場で空きの一覧に戻して使い回すので、メモリは生きている段の数で決まる（段を消さずに Vec の arena にまとめると、計算の間は解放されず、全面置換で大きく膨らむおそれがある）。計算の終わり（完了・時間切れ・取り消し）には段を 1 つずつ手放さず、表ごと捨てる。全面置換のピークの footprint を 16 章の予算で確かめる。
- 経路を Rc で持つと、2 つの問題が出る。既定の Drop は prev を再帰でたどるので、数万〜十万段の経路でワーカーのスタックがあふれる（panic ではないので engine の catch_unwind でも止まらず、アプリごと落ちる）。再帰しない Drop にしても、計算を止めるときに生きている段（2 万行の全面置換で約 80 万段）を 1 つずつ解放するので、取り消しが約 70ms 遅れた（16 章の予算は 10ms）。表なら、手放すのはループで再帰せず、計算の終わりは Vec の解放だけで済む。
  - 持ち分の数え間違いは、使っている段を使い回して差分を黙って壊す。そこで数える処理は表のモジュールの中に閉じ込め、外には対角線を指す操作（share・extend・walk）だけを出す。段を指す値は Clone も Copy も持たず、0 の段を手放したら release ビルドでも panic にする（engine が JobPanic として届ける）。
  - core のテスト: 100 万段のつながりを 256 KiB のスタックで手放してもあふれない。表の操作を Rc の模型と乱択で突き合わせる。Rc で持っていた版を凍結した参照実装として残し、乱択の入力で出力を突き合わせる（正しさの基準は Monaco のフィクスチャ）。
  - ワーカーのスタックの大きさは thread::Builder::stack_size で明示する。
- similar は製品に入れない（依存が 1 つ減る）。段階 1 で GUI の判定を先に出すためだけに、core の仮の feature で使ってよい。段階 2 の完了条件で、cargo-deny の bans により similar を禁止する。

## 4. 表示モデル（view）
- 差分ビューは、左右それぞれ「見える行の並び」と、行の間の「すき間」で表す。
  - すき間の種類: 空き（相手側にしかない行の高さ分。行揃え用）、折りたたみ（N 行を非表示）。
  - すき間はテキストに入れず、NSLayoutManagerDelegate の段落前後の余白で確保し、余白に絵を描く（空きは斜線、折りたたみは「⋯ N 行を非表示」）。テキストは実際の行だけなので、コピー・選択・検索・読み上げに余計な行が混ざらない。
- 差分ビューのテキストは、入力の NSTextStorage と共有しない。射影から作った別の NSTextStorage に、テキストと装飾を同じ世代でまとめて入れる（共有すると、結果が届くまでの間に装飾の範囲がテキストとずれ、IME の変換中の文字も映るため）。
- 差し替えの取り決め: core に「古い表示モデル → 新しい表示モデル」の差分を出す純関数を置く。出すのはペインごとに、(1) テキストの置換（前後で一致する行を除いた範囲）、(2) すき間が変わった行、(3) 装飾が変わった行。mac 側はこれを replaceCharactersInRange・invalidateLayoutForCharacterRange（objc2 では NSRangePointer を取る unsafe なので、ffi/ で null を渡す安全な関数に包む）・setNeedsDisplayInRect に写すだけにする。setNeedsDisplayInRect は表示範囲と重なる行だけに出す（画面外の行の矩形を求めると、その範囲のレイアウトが走るため）。Side by Side で片側に行を足すと、もう片側はテキストが同じですき間だけが変わるので、(2) がないと行がずれる。この差分はスナップショットでテストする。
- 選択とスクロール位置、検索の状態は、射影を通して旧世代の位置を新世代の位置に写して保つ（写す関数も core の純関数）。検索で保つのが NSTextFinder のどの状態か（検索語だけか、今の一致の位置までか）は、段階 1 のシナリオで決める。
- 差分（入力の版）と射影（表示の版）を分ける。表示モードの切替、折りたたみの展開、幅による自動切替のときは、キャッシュした差分から射影だけをやり直す。ワーカーが返した射影は、表示の版が一致するときだけ使う。計算中に表示モードや展開を変えていたら、届いた差分からメインスレッドで射影し直す（届いた結果で利用者の操作が元に戻らないように）。射影は 2 万行でも数 ms の見込み（段階 1 で測る）。
- Side by Side: 左右の行数が違う箇所に空きを入れて揃える。差分ビューは折り返さず（現行も差分側は折り返していない）行の高さも固定なので、各行の y は「（行の番号 + それより上のすき間の行数）× 行の高さ」で計算できる。左右の同期は y の値ではなく、動かした側の表示先頭の行を射影で相手側の対応する行に写して合わせる。差分ペインは連続レイアウトにし、移動先で表示の下端に来る行までレイアウトしてからスクロールする。非連続レイアウトでは、まだレイアウトしていない行の位置と文書の高さが推定値になる。すき間の多い差分では推定が数千 pt ずれ、末尾へ飛ぶと相手のペインが推定の高さで止まって左右がそろわなかった（2 万行の計測）。連続レイアウトにしても、2 万行の末尾を表示したまま先頭近くを打鍵したときの遅れは変わらなかった。入力ペインは非連続レイアウトのままにする。
- Unified: Monaco の Inline 表示と同じく、ハンクごとに「削除側の全行 → 追加側の全行」の順に並べた表示用テキストを作る。削除行には旧行番号、追加行と変更なしの行には新行番号を出す。
- 幅による自動切替: Monaco の既定（useInlineViewWhenSpaceIsLimited、幅 900px 未満で Inline）を再現する。利用者の選択（Side by Side）は保持し、幅が戻れば戻す。自動で Unified になっている間は、セグメントで実際の表示（Unified）を示し、ツールチップとステータスバーに「幅が狭いため Unified で表示中」と出す。
- すき間の端のケース（文書の先頭の空き、末尾の空き、空きと折りたたみの連続）は、段落の前後の余白では取れない。TextKit 1 は、文書の先頭の段落の前の余白を捨て、文字のない最後の行（改行で終わる文書の extra line fragment）の後ろに余白を入れないため。
  - 1 行目の前の空きはテキストコンテナの原点を下げた上の余白（textContainerOrigin）で、空の最後の行の後ろの空きはビューの下の余白で取る。どちらもビューの高さに足し、テキストが変わらないときも高さを決め直す。sizeToFit は文書の全体をレイアウトする（2 万行で約 230ms）ので使わず、使用領域から求める。
  - 端の空きと、空の最後の行の前の空きは、グリフのある行の矩形の外にあるので、テキストビューの背景の描画で斜線を描く。空の最後の行の前後の位置は、末尾までレイアウトが済むまで決まらない。済む前は描かず、済んだ通知（layoutManager:didCompleteLayoutForTextContainer:atEnd:）で描き直す。空の文書はグリフがないので、行の背景も背景の描画で描く。
  - 空の最後の行の前の空きが変わっても、その行の範囲は長さ 0 なので、そのままではレイアウトが無効にならない。直前の改行からやり直す。片側だけを編集すると、もう片側はテキストが変わらずに空きだけが変わるので、この場合を画像の台本（`SNIPDIFF_SNAPSHOT_NEXT`）で確かめる。
  - 左右で先頭の余白の高さが違っても、行番号（NSRulerView）と左右の同期がずれないよう、行の位置は余白を含めて計算する。core の表示モデルのスナップショットに、これらと「先頭が空きのときの行番号の位置」を入れる。
- 折りたたみ（Compact または hideUnchangedRegions）: 変更の前後 3 行を残し、3 行未満の非表示は作らない。帯をクリックすると上下から 3 行ずつ展開、「すべて展開」もある。キーボードでは「カーソル位置の折りたたみを展開」「すべて展開」をメニューから実行できる。
- 差分を再計算したときの展開状態の引き継ぎは Monaco と同じ考え方にする: 古い非表示の領域を編集の分だけずらし、重なる新しい領域へ展開状態を移す。これを core の純関数にしてテストする。
- 差分ビューの更新時は、スクロール位置と選択を保つ。

## 5. 描画
- エディタと差分ビューに、自作の NSLayoutManager サブクラスを使う。描くのは表示範囲だけ。
  - 背景: 行背景、文字範囲の強調、空きの斜線、折りたたみの帯。Compact では行背景・斜線・印を描かず、文字範囲だけを角丸 2pt の背景で塗る（行をまたぐ範囲は行ごとの矩形に角丸を付ける。CSS のインラインの装飾と同じ）。空行の追加・削除は行全体を薄く塗る（現行の DiffEditor.css と同じ。仕様書 02・03 にある下線は現行コードにないので、コードに合わせる）。一時属性は使わない（試作で全文のグリフ生成を誘発し 62ms かかった）。
  - 前景: 空白（·）・タブ（→、次のタブ位置まで伸ばす）、制御文字（U+2400 台の記号、例 NUL は ␀。記号のフォントは固定して描く）、紛らわしい・不可視文字の枠。
- 空白の表示（renderWhitespace）の定義は Monaco に従い、core/view の関数としてテストする。対象は半角スペースとタブだけ（全角スペースなどは 8 章の Unicode の枠で扱う。扱いは Unicode のフィクスチャで Monaco と照合する）。
  | モード | 表示する空白 |
  |---|---|
  | none | なし |
  | boundary | 単語の間の 1 個だけのスペース以外（連続するスペース、タブ、行頭・行末の空白） |
  | selection | 選択範囲の中だけ（選択が変わるたびに該当行を再描画） |
  | trailing | 行末の空白だけ |
  | all | すべて（現行の既定） |
- 行番号と +/- の印は NSRulerView のサブクラスで描く（Compact では印を出さない。現行の renderIndicators と同じ）。Unified では新旧 2 列の行番号。
- 差分ビューの右端に、変更位置の印の細い帯（overview ruler 相当）を置く。Compact では隠す（現行と同じ）。
- 色は 1 枚の色表（ライト / ダーク）にまとめ、動的な NSColor にする。描画時は effectiveAppearance.performAsCurrentDrawingAppearance の中で CGColor に解決する。
  | 用途 | ライト | ダーク | 出典 |
  |---|---|---|---|
  | 追加行 | rgba(155,185,85,0.2) | rgba(155,185,85,0.2) | Monaco 0.54 の diffEditor.insertedLineBackground |
  | 削除行 | rgba(255,0,0,0.2) | rgba(255,0,0,0.2) | diffEditor.removedLineBackground |
  | 追加文字 | #9ccc2c40 | #9ccc2c33 | diffEditor.insertedTextBackground |
  | 削除文字 | #ff000033 | #ff000033 | diffEditor.removedTextBackground |
  | 空きの斜線 | #22222233 | #cccccc33 | diffEditor.diagonalFill |
  | Compact 追加文字 | #3fb95080 | #3fb95080 | 現行の DiffEditor.css（.compact-diff-insert、.char-insert） |
  | Compact 削除文字 | #f8514980 | #f8514980 | 現行の DiffEditor.css（.compact-diff-delete、.char-delete） |
  | Compact の空行（追加 / 削除） | #3fb95040 / #f8514940 | #3fb95040 / #f8514940 | 現行の DiffEditor.css（.compact-diff-empty-line-*） |
  - 残りの色（行番号、折りたたみの帯、選択、枠）は、実装時に Monaco の vs / vs-dark と現行の CSS から同じ方法で表に足す。表は core の constants に置き、出典を併記する。
- フォント: NSFont.monospacedSystemFont（SF Mono）を基準に、日本語は cascade list でヒラギノ角ゴを指定する。行の高さはフォントサイズ × 1.5 を整数に丸めた値（Monaco の macOS の既定と同じ）に段落スタイルの最小・最大で固定し、ベースラインの位置を補正して文字を行の中央に置く。全ペインで同じ値にする。10〜36 の全サイズで確認する。
- ハイライトの色: 解析の結果は、スコープの並びをライト・ダークの両テーマで解決した「（ライトのスタイル, ダークのスタイル）の組」を intern した ID で持つ（決まった列挙にすると、light_vs と dark_vs の規則が 1 対 1 に対応していない場合に、片方のテーマで色の区別が消えるため。組で持てば区別は消えず、ID の数は数十で済み、属性の区切りもまとまる）。ID ごとに、外観で色を返す動的な NSColor（colorWithName:dynamicProvider:）を 1 つ作ってキャッシュし、属性にはこれを付ける。外観を切り替えると AppKit が描画のたびに色を解決するので、属性の付け直しは要らず、再描画の要求だけで済む。描画中の色の解決は performAsCurrentDrawingAppearance の中で行う。2 テーマ分の属性を持たないので、メモリも増えない。
  - objc2 では colorWithName_dynamicProvider が unsafe で、ブロックは +0 の NonNull<NSColor> を返すので ffi/ に置く。ブロックの中で色を作って返すと Retained が捨てられて dangling になるため、ライト用とダーク用の 2 色を先に作ってクロージャに持たせ、そのポインタを返す。provider は描画のたびに呼ばれるので軽くし、外観名の配列は作り置きにする。スクロールの予算（16 章）を超えるときだけ、解決した色を外観ごとにキャッシュする（まず測る）。テーマは Monaco の vs / vs-dark に合わせ、VS Code の light_vs / dark_vs（MIT）の文字色の規則を、コミットを固定して scripts/gen-highlight-theme.sh で core の表（highlight/theme_vs.rs。元のコミットと使用許諾を併記）に生成し、実行時に syntect のテーマにする（two-face 0.5.3 の同梱テーマに Visual Studio 系はない。生成は jq で足り、xtask は要らない）。
- 外観が変わったとき（viewDidChangeEffectiveAppearance）は、テキスト・ルーラー・ステータスバー・すき間の再描画を 1 つの経路で要求する（色はすべて動的な NSColor なので、付け直しはしない）。
- 色の役割と NSColor（ライト / ダーク）の対応表は 1 か所に置き、単体テストで上の表の値（Monaco 0.54 の既定値と現行の CSS）と比べる。描画命令のスナップショットは役割しか見ないので、役割と色の対応のずれはこのテストで見つける。
- アイコンは SF Symbols（lucide との対応表を作る: Clipboard→doc.on.clipboard、Trash2→trash、ChevronDown/Up→chevron.down/up、Maximize2/Minimize2→arrow.up.left.and.arrow.down.right / arrow.down.right.and.arrow.up.left、Settings→gearshape、Sun/Moon→sun.max/moon、入替→arrow.left.arrow.right）。
- 起動時の白い一瞬を避けるため、ウィンドウの背景色を外観に合わせて先に設定する。

## 6. 入力とスレッド
1. 入力の NSTextStorage のデリゲートで変更を受ける。文字の変更（editedMask に characters を含む）のときだけ扱い、属性だけの変更は無視する（再計算の繰り返しを防ぐ）。変更の通知はまとめて、利用者の 1 回の操作を終えたとき（NSTextDelegate の textDidChange:）に hasMarkedText を見る。変換中なら送らずステータスバーに「変換中…」を出し、変換中でなければ（確定の直後を含む）テキストを `Vec<u16>` に写してワーカーへ送る。この受け取りにはサブクラスは要らない。
   - textDidChange: が届かない編集や、そこで変換中と報告された編集は、次のランループで同じように扱う。どちらかで送ったら、もう一方では送らない（同じ入力を 2 回送ると、新しい世代が計算中の差分を取り消す）。
   - 次のランループだけで送っていたときは、その前に入力ペインの描画が入り、差分の計算の始まりが描画の分（前面の 2 万行で p50 約 2ms）遅れていた。打鍵から差分の一致までの p50 は、前面で 24.0〜25.1ms（3 回）から 23.0ms（1 回）になった。
   - 打鍵から送るまでの残り（前面の p50 5.9ms）の多くは NSTextView の中にある。背面のサンプリング（keyDown: の 166 サンプル）では、カーソルの位置のグリフを作るときのフォントの属性の確認（fixFontAttributeInRange）が 64、テキストビューの大きさの計算し直しが 33、送るための全文の写しが 26 だった。予算に入っているので、今は手を入れない。
   - 変換中の文字を送らないこと、確定をその操作の中で 1 回だけ送ることは、計測の台本 `SNIPDIFF_E2E=ime` で確かめる（インプットメソッドと同じ setMarkedText: と insertText: をテキストビューに送る）。
   - 入力の NSTextView は書式なしにする（isRichText = false、importsGraphics = false）。typingAttributes は入力のたびに、等幅フォント・段落スタイル（固定の行の高さ）・動的なテキストの色に戻す。ほかのアプリから書式付きの文字列を貼ると、固定した行の高さと動的な色が壊れるため（ペーストボードに文字列だけを書くのはコピー側の話なので、貼り付け側はここで決める）。
   - objc2 の NSString は Send でないので、ワーカーは Objective-C のオブジェクトに一切触らない。写すのは ffi/ の 1 つの関数（getCharacters:range:）だけ。結果は dispatch2 のメインキュー（exec_async）でメインスレッドに戻し、メインスレッド専用の値は MainThreadBound で持つ。
   - 再入の決まり: AppKit はその場でコールバックを返す（ensureLayoutForBoundingRect は余白のデリゲートを、replaceCharactersInRange は didProcessEditing を同期で呼ぶ）。そのため、AppKit を呼んでいる間は RefCell の借用を持たない。表示モデルは世代ごとに `Rc<Projection>` を丸ごと差し替え、読む側は Rc を複製して使う。踏み台の catch_unwind で panic を捕まえたら、core から射影を作り直す（RefCell には汚染の仕組みがないため）。dist プロファイルに `panic = "abort"` を入れない（入れると catch_unwind が効かない）。
2. ワーカー（core の engine）は「最新だけを処理する」。計算中に次の変更が来たら、今の計算を取り消して、最新の入力で計算し直す。取り消しは、移植する Monaco の時間上限の判定（timeout の isValid()）に「新しい世代が来ていないか」を足して行う（時計の差し替え口と同じ場所で、原子変数を 1 つ読むだけ）。jsdiff の移植も同じ判定を使う。取り消した結果は捨て、「簡易表示」にはしない。全面置換のように数秒かかる計算の途中でも、次の入力の結果が古い計算の終わりを待たないようにするため（現行の Electron 版の全面置換は、Monaco の 5 秒の上限に当たって 5.2 秒かかった。research/baseline.md）。計算が打鍵の間隔より長いときは、打つのを止めた後に結果が出る（重いときだけ、デバウンスと同じ振る舞いになる。通常の 2 万行の差分は数 ms の見込みなので、打鍵ごとに結果が出る）。固定の待ち時間（デバウンス）は入れない（試作は 150ms 待っていた。現行の打鍵から差分ビューのテキストまでは 23ms なので、待つと遅くなる）。ちらつきは、差分ビューで変わった行だけを差し替えることで防ぐ。
3. ワーカーは差分・統計・表示モデルを作り、世代番号を付けて返す。メインスレッドは「表示中より新しい世代」なら受け取って差し替える（2 の取り消しは計算の途中で新しい世代が来たときだけで、計算が終わった結果は最新でなくても受け取る。打ち続けている間も表示が進むように）。
   - 内訳（core の部分: 行の索引・差分・射影。GUI の部分: 入力を送るまで・差分ビューの差し替え・レイアウト・描画）を、試作の RECOMPUTE_MS と同じ形で e2e-driver の出力に出す。次のフレームまでの待ちは、どちらにも入れない。段階 1 の撤退の判断は、この GUI の部分で行う（17 章）。getCharacters:range: による全文の写しは、入力を送るまでの中にあって分けて取れないので、GUI の部分に入れる。core に使える残りが小さく出る、安全側の定義である。
4. 最後に差し替えた結果が今の入力より古いまま 300ms たったら、ステータスバーに「差分を更新中…」とインジケータを出す（1 回の計算の長さで判定すると、取り消しが続く間は 1 回が 300ms に達しないまま古い表示が続き、利用者が古い差分を最新と取り違えるため）。時間上限で粗い結果になったら「簡易表示」と出し、ツールチップで「大きな入力のため、変更範囲をまとめて表示しています」と説明する。簡易表示は次の編集まで続く（Monaco と同じ。自動の再計算はしない）。
5. 貼り付け（ボタン・メニュー・⌘V）は、テキストが 10MB を超えたら確認する（2 万行の試験データは約 1MB）。
6. ドラッグ＆ドロップは文字列だけを受け付け、ファイルは受け付けない（テキストビューの受け入れ型を文字列だけにする）。現行もファイルを開かせないために D&D を止めている。選択した文字列のドラッグはできる。
7. 改行: 入力（貼り付け・ドロップ・IME の確定を含む）に含まれる CRLF と CR は、テキストビューに入る前に LF にする。貼り付けボタンで全文を置き換えるときは、貼り付けた文字列の多い方の改行コードをその側の改行コードにする（改行がなければ変えない）。現行の setValue と同じ結果になる。改行コードの「混在」の表示は廃止する（内部は常に LF なので、混在の状態がなくなる）。
   - 置き換え方: NSTextViewDelegate の複数形の textView:shouldChangeTextInRanges:replacementStrings: で CR を含む文字列を見つけたら false を返し、自分で書き直す（複数形を実装すると、AppKit は単数形の代わりにこちらを呼ぶため、書き直しもここに置く）。範囲は後ろから置き換え、shouldChangeTextInRanges と didChangeText は 1 回ずつにまとめる。NSTextStorage の replaceCharactersInRange で置き換え、insertText は打鍵扱いで前後の入力とまとめられるので使わない。前後で breakUndoCoalescing を呼び、取り消しの操作名（ペースト）を付け直す。自分で置き換えると選択が挿入した文字列の後ろに移らないので、setSelectedRange で末尾に置いて scrollRangeToVisible する。変換中（hasMarkedText）と、置き換え文字列がないときは触らない。挿入する文字列の末尾が CR で、直後の文字が LF なら、改行 1 つにまとめる（Monaco と同じ）。
   - 改行コードの設定を変えるのは貼り付けボタン（とメニューの「貼り付けて置換」）だけ。⌘V とドロップは CR を LF に直すだけで、設定は変えない。session のテストに入れる。「多い方」の判定は手で規則を書かず、tools/diff-oracle で Monaco の setValue の後の getEOL() を出してフィクスチャにし、それに合わせる（CR だけ、CRLF と LF が同数、CR と CRLF の混在などのケース）。
   - 利用者に見えるように、変更点のヘルプと改行コードのポップアップのツールチップに「貼り付けのときに改行を LF にそろえ、コピーのときにこの改行コードにします。貼り付けボタンと『貼り付けて置換』は、貼った文章の改行コードにこの設定を合わせます。⌘V は設定を変えません。Unified のコピーは After の設定に従います」と書く。
   - 段階 1 のシナリオに「CRLF を貼り付け → ⌘Z 1 回で元どおり」「その後の打鍵は別の取り消しの単位」を入れる。デリゲートの中での編集の入れ子が問題になったら、NSTextView のサブクラス（8 に書くもの）で readSelectionFromPasteboard:type: を上書きし、正規化した一時のペーストボードで super を呼ぶ方式に切り替える。
8. コピー時の改行コード: ⌘C のコピーはメニューから copy: が直接届き、デリゲートを通らない。そこで ffi/ に NSTextView のサブクラスを 1 つ作り、writeSelectionToPasteboard:types: を上書きして、文字列を書く前に LF をその側の改行コードに変える。super は呼ばず、文字列の型だけを宣言して変換した文字列を書く（super に任せると RTF などほかの型に LF のまま載り、型の間で改行が食い違うため。属性付きのコピーは差分ツールには要らない）。コピー・カット・ドラッグ・サービスがすべてここを通る。どの改行コードを使うか: 入力ペインと Side by Side の差分ペインはその側、Unified の差分ビューは After 側。
9. 設定の書き込み: 即時反映で頻繁に変わる（フォントサイズの連続変更など）ので、session が返す「保存の依頼」を 300ms まとめてから書き、アプリの終了時にも書き出す。

## 7. シンタックスハイライト
- 既定は Plain Text なのでコストがない。
- 2 万行の全文の解析は約 2.8 秒かかる（research/measure-crates.md、fancy-regex で 2,831ms）。差分と同じ「最新だけを持つ枠」に並べると差分が待たされるので、ハイライトは差分より優先度の低い別のスレッドで動かす。dispatch2 の `DispatchQueue::new_with_target`（DispatchQueueAttr::SERIAL、的は QoS Utility の global_queue）で直列のキューを作って使う（unsafe も libc も要らない。global_queue をそのまま使うと並列なので、世代の違うハイライトの仕事が同時に走り、結果の表や解析状態を取り合うため。Background にすると Apple Silicon では効率コアだけで動き、全文の予算を外しやすいため Utility にする。Background とは比べていないが、Utility で 16 章の予算に収まった。計測はこの章の末尾）。
- syntect の構文データは起動時に読まない。言語を初めて選んだときにハイライトのスレッドで読む（読み込みは 1.2〜1.4ms。research/measure-crates.md）。
- 言語を選ぶと、表示範囲を先にハイライトし、残りは先頭から後ろで進める。syntect は先頭から順に解析するので、ファイルの途中を表示しているときは正しい開始状態がまだない。そこで Monaco と同じ推定をする（textModelTokens.js の tokenizeHeuristically と guessStartState: 表示範囲の先頭の行から上へ、字下げが浅くなる行だけを集め、それらを初期状態から解析した状態を仮の開始状態にする）。仮の色は、先頭からの解析が届いたら正しい色で塗り直す。
- 解析は左右の入力ごとに 1 回で、結果は行ごとの（長さ, 文字色の組の ID）の短い列として core に置く。入力が変わったら、変わった行の手前の保存点から解析し直し、解析し直した行の状態が前と一致した所で止める（収束。2 万行の先頭近くに 1 行足して 3.0〜3.1ms）。
- 左右で同じ内容の行が続く範囲は、先に解析した側の結果を借りる。差分ツールの左右はほとんど同じ内容なので、借りれば全行の解析は片側分に近づく。
  - 対応づけ: 前後の一致する行を除いた残りで、左右に 1 回ずつしか出ない行を目印にし、目印の前後へ一致を広げる（patience diff と同じ考え方。crates/snipdiff-core/src/highlight/align.rs）。差分の計算（Monaco の移植）は文字の単位まで比べ、全面置換では時間の上限まで回るので使わない。2 万行で 0.1〜2.7ms。解析の残りが多いときだけ求め、打鍵のたびには求めない。
  - 借り方: 範囲の中で行頭の状態が相手の保存点の状態と一致したら、相手の結果と保存点を写し、範囲の中の相手の最後の保存点まで飛ぶ。行の結果と行末の状態は、行頭の状態と行の中身だけで決まるため。状態が一致しない範囲（閉じないコメントを足したなど）は、借りずに解析する。
  - 左右は交互に少しずつ進めるので、先に進んだ側の結果を、遅れている側が借りる。後から入れた側も、先に解析し終えた側から借りる。
  - 2 万行の JS の全行の解析（左右）は、左右が同じとき 5.0〜5.2 秒から 2.5〜2.6 秒に、100 行ごとに 1 行を変えた右で 4.9〜5.1 秒から 2.9 秒になった（core 単体のベンチ。CPU の時間も同じ割合で減る）。全面置換は借りられないので、次の並行で速くする。
- 借りられる行が少ないとき（全面置換など）は、左右を別のスレッドで並行して解析する。
  - 選び方: 短い側の解析の残りが 1 万行を超え、借りられる行が短い側の残りの半分に満たないとき。並行のときは借りずに解析するので、借りられる行が多いときは交互に進める方が CPU の時間が少ない。
  - 1 万行の理由: 並行にすると右側の構文の正規表現をもう 1 組コンパイルするので、footprint が 10〜14 MiB 増え、アプリを閉じるまで残る。左右とも全行が異なる JS で、300 行は速くならず、5,000 行は 1.17 秒から 0.74 秒、1 万行は 3.59 秒から 2.59 秒、2 万行は 7.6 秒から 5.2 秒になった。1 万行以下は並行しなくても 3.6 秒ほどで解析し終えるので、依頼者の判断でメモリを増やさない方を選んだ（research/highlight-parallel.md）。
  - スレッド: アプリは GCD の `dispatch_apply`（的は QoS Utility の global queue）で動かす。ハイライトのキューのスレッドから `std::thread` で作ったスレッドは、QoS が Utility を引き継がず Default になり、差分の計算と CPU を取り合うため（段階 1 で確かめた）。core は並行の口（`Parallel` の `join(original, modified)`）だけを持ち、テストとベンチは `std::thread::scope` で動かす。
  - スタック: テストの並行も、GCD のスレッドと同じ 512 KiB で動かす。対応する言語の構文の正規表現を、このスタックで全部コンパイルして解析するテストを置く（正規表現のコンパイルは入れ子の深さだけ再帰する）。
  - panic: 側ごとに捕まえ、もう片側は最後まで進めてから、元の panic をジョブのスレッドで投げ直す。並行の口が片側を動かさなかったときも panic にする。アプリは panic の後に解析状態を捨てて作り直す。
  - 構文: 右側は構文の複製で解析する。regex-automata は照合の作業領域をプールで持ち、プールの持ち主の欄を照合のたびに書く。左右で同じ正規表現を使うと、その欄を CPU のキャッシュの間で取り合う。複製を使う前は、並行にしても全面置換が 6.9〜7.8 秒かかり、CPU の時間が 15 秒から 20 秒に増えた。複製は並行にするときに作り、並行の解析を終えたら捨てる。捨てても malloc が領域を OS に返さないので footprint はほとんど減らないが（0〜2.8 MiB）、増えることもない。取り消されたときは、次のジョブも並行にすれば続きで使うので残し、並行にしなければ（片側が解析し終えた、小さな入力に替わった、上限を超えた、言語を外した）そのジョブで捨てる。
  - 色の ID は左右で 1 つの表（`StylePalette`）から振る。並行のときは ID を振る順が決まらないので、テストは ID でなく色の組で比べる。
  - 2 万行の全面置換（左に react-dom、右に TypeScript の先頭 2 万行）の全行の解析は、7.6〜7.9 秒から 5.2〜5.3 秒になった（core 単体のベンチ）。長い側の TypeScript を片側だけ解析するのとほぼ同じ時間で、CPU の時間は変わらない。
- 結果を作った版と、いま表示しているテキストとの間の編集は、1 つの窓（`EditWindow`）にまとめる。窓の外は位置をずらして結果を引き、窓の中は直前の文字の色を延ばす（窓が 64 文字を超えたら延ばさず、既定の色にする）。入力ペインは、結果を頼んだ後の編集を NSTextStorage のデリゲートで窓に足す。差分ペインは、結果の版と表示のテキストを比べ、共通の前後を除いた残りを窓にする。打鍵の直後も、解析の結果を待たずにずれのない色で描ける。
- 色は NSTextStorage の属性にせず、描く直前に付ける。NSLayoutManager のデリゲートの `layoutManager:shouldUseTemporaryAttributes:forDrawingToScreen:atCharacterIndex:effectiveRange:` は、一時属性を付けていなくても描く範囲ごとに呼ばれ、返した辞書が文字の属性に重なる（段階 1 で確かめた。ウィンドウを PNG に書き出すときも効く）。ここで結果を引いて文字色を返し、同じ色が続く範囲を `effectiveRange` に書く。
  - 属性を付けないので、属性のメモリも、メインスレッドで属性を当てる時間も、レイアウトのやり直しもない。予定していた「全文に付けるか、表示範囲だけにするか」の計測は要らなくなった。
  - 結果が届いたら、表示範囲の行の結果が変わったペインだけを描き直す（行の結果は Arc で共有し、同じ Arc なら変わっていない）。
  - 色の範囲は、長さでなく行頭からの終わりの位置で持ち、描くときに二分探索で引く。長さで持つと、1 文字ごとに色が変わる 1 万文字の行で、1 回描くたびに約 5,000 万回足すことになった（research/long-lines.md）。
  - IME の変換中も止めない。一時属性は storage を変えないため。変換中の下線などほかの一時属性がある範囲は、その辞書に文字色を足す（同じ種類の属性はほかの一時属性を優先する）。変換中の見た目は 15 章の手動確認で確かめる。
  - 入力ペインは文章チェック（`enabledTextCheckingTypes`）を 0 にする。自動修正を止めても書かれた言語の判定が残り、編集のたびに裏で文字を調べて、結果の印（NSOrthography・NSTextChecked）を一時属性として付ける。使わない処理を省き、描くたびに文字色をほかの一時属性に足す手間もなくす。
- 構文の色は、現行の Monaco（Monarch の文法）と syntect（TextMate の文法）で、同じ言語でも一部違う。リリースノートに書く。
- 差分ビューには、射影の各行が持つ（左右, 元の行）の対応で、入力側の結果を写す（差分ビュー用に解析し直さない）。
- 解析状態は全行ではなく 16 行ごとに保存し、メモリを抑える。編集時は、変更行の手前の保存点から、状態が一致するまで解析し直す。間隔は 2 万行の JS で 32・16・8 を比べて決めた（100 行ごとに 1 行を変えた右の全行の解析が 3.4・2.9・2.7 秒。ピークのメモリは 32 と比べて、16 で約 1 MiB、8 で約 6 MiB 増える）。
- 大きな入力: どちらかの側が 30 万行か 20 MB を超えたら、両側ともハイライトしない（Monaco の textModel.js の `LARGE_FILE_LINE_COUNT_THRESHOLD` と `LARGE_FILE_SIZE_THRESHOLD`。現行版は `largeFileOptimizations` を既定のまま使っている）。解析状態・行の対応づけ・色の結果のメモリは行数に比例して増えるので、上限で抑える。Monaco は側ごとに止めるが、片側だけ色が付くと左右を見比べにくいので両側とも止める。
  - 上限ちょうどの 30 万行の JS（react-dom と TypeScript の 2 万行を並べたもの）で、core のベンチのピークは左右が同じなら 539 MiB、全面置換なら 657 MiB、全行の解析は 39 秒と 81〜87 秒（ほかのテストと同時に走らせた回を含む）だった。10 万行なら 158 MiB と 236 MiB、13 秒と 27 秒。表示範囲には 35〜59ms で色が付く。
  - 上限を 10 万行に下げる案もあったが、10 万〜30 万行の入力の色がなくなり現行版より機能が減るので、依頼者の判断で Monaco と同じ 30 万行にした。メモリと CPU を多く使うのは、巨大な入力のときだけ。
- 色の辞書（スコープの並びごとの色）は、入れ子が行ごとに深くなる入力（`{` だけの行など 7 種類）で、行数を 1 万・2 万・4 万と倍にしても、解析の時間とメモリはおよそ倍にしかならなかった（research/highlight-parallel.md）。
- 守り: 1 行が 10,000 文字を超える行はハイライトしない。ワーカーは 1 行ごとに世代を確かめ、古ければ必ずそこで中断する（1 回の正規表現の照合の途中では止められないため、止める単位は行）。1 行の最悪時間を、1 万文字の病的な行（深い入れ子、長い文字列、ミニファイされた JS）で計測し、10,000 文字の上限が妥当かを決める。syntect からは fancy-regex の backtrack_limit を指定できない（既定の 100 万回を超えると「一致しない」扱いになる）ので、守りの本体は行の長さの上限と、行ごとの中断にする。
  - 段階 1 で、上限ちょうどの 13 種類の行を実際のキュー（GCD、スタック 512KB）で解析した（research/long-lines.md）。13 種類とも解析し終え、スタックは足りた。閉じない入れ子が行をまたいで深くなっても、100 行でピークは 22 MiB ほどだった。
  - 1 行の最悪は約 270ms（閉じない長い文字列）。識別子を先読みする正規表現が、識別子に見える文字の長い並びで 2 乗の時間がかかり、バックトラックの上限に当たって打ち切られるため。1,000 文字の文字列でも約 240ms かかるので、上限を下げても最悪の時間はほとんど縮まない。
  - 上限をそのまま使うか、build.rs で先読みの正規表現を書き換えるかは、段階 3 で決める。
- syntect の機能は `parsing` と `regex-fancy` に絞る（試作の計測では既定の機能で plist や yaml-rust まで入っていた）。構文の読み込みに残る bincode は RUSTSEC-2025-0141（保守終了の告知）に当たるので、cargo-deny では理由を書いて無視する。fancy-regex の最適化レベルの上書きはワークスペースのルートの Cargo.toml に書く。
- Oniguruma（C）は速いが、信頼できない入力を C の正規表現で処理するのを避ける。
- 構文の正規表現の Unicode の文字種は、build.rs で小さな文字クラスに置き換えたダンプを作って埋め込む（crates/snipdiff-core/build/unicode_classes.rs）。
  - 理由: fancy-regex（中の regex-automata）は `\p{L}` などを UTF-8 の大きなオートマトンにする。JavaScript の構文の正規表現 403 個をコンパイルすると約 30 MiB になり、大半は識別子の判定に文字種を使う 199 個だった。2 万行の JS を左右に入れると footprint が 130〜134 MiB で、16 章の予算（120 MiB）を超えた。
  - 置き換え方: `L`・`Mc`・`Mn`・`Nl` は「ASCII の該当文字 ＋ ASCII 以外の全文字」、`Lu`・`Nd`・`Pc` は ASCII の該当文字だけにする。ASCII の範囲は元と同じで、日本語の識別子も識別子のまま扱う。元と違うのは、ASCII 以外の記号を識別子の文字とみなす点だけ（正しい JS のコードには出てこない）。表にない文字種は残す。段階 3 で全言語に広げるときに、使われ方を確かめて足す。
  - 結果: 403 個のコンパイル後の大きさは 29.7 MiB から 12.8 MiB に減り、footprint は 105〜108 MiB になった。react-dom の 2 万行で、解析の結果（スコープの操作）は全行で元と一致し、解析の時間も変わらない（片側約 2.5 秒）。日本語の識別子を含む JS で元と同じ色になることは、テストで確かめる。
  - 実行時に置き換えないのは、ダンプを作り直すために全構文を一度展開すると、一時的に約 36 MiB 使うため。two-face はビルド時の依存とテストだけで使い、アプリには入らない。
- 段階 1 の計測（左に 2 万行の JS、右に同じ JS か 100 行ごとに 1 行を変えた JS を入れ、アプリが背面のまま 3 回ずつ。`SNIPDIFF_E2E=highlight`）:

| 項目 | 結果 | 16 章の予算 |
|---|---|---|
| 言語を選んでから表示範囲に色が付いて描かれるまで（先頭） | 27〜42ms | 100ms 以下 |
| 同（入力と差分ペインを末尾までスクロールした状態） | 34〜77ms | 100ms 以下 |
| 全行の解析が終わるまで（左右が同じ） | 2.5〜2.8 秒 | 7 秒以下 |
| 同（100 行ごとに 1 行を変えた右） | 2.9〜3.3 秒 | 7 秒以下 |
| 結果を受け取って描き直しを頼むまでの、メインスレッドの処理の最長（描画の時間は含まない） | 0.2〜0.3ms | 16ms 以下 |
| 全行を解析した後の footprint | 106〜112 MiB（ハイライトなしは 84〜88 MiB） | 120 MiB 以下 |

  末尾の表示範囲は計測ごとのばらつきが大きい。同じ時間帯に交互に測った、借りる前のアプリも 35〜99ms だった（ほかの負荷で外れた 1 回の 567ms を除く）。全行の解析も、ほかの負荷で外れた回（借りる前 10.9 秒、借りた後 4.6 秒）を除いた。

- 全面置換の計測（右を TypeScript の先頭 2 万行にした。各 5 回を交互に測った中央値で、外れた回も除いていない。全部の値と条件は research/highlight-parallel.md）:

| 項目 | 並行しない | 並行する | 16 章の予算 |
|---|---|---|---|
| 全行の解析が終わるまで | 7,595ms | 5,234ms | 7 秒以下 |
| 全行を解析した後の footprint | 127.3 MiB | 138.8 MiB | 145 MiB 以下 |
| ピークの footprint | 164.7 MiB | 169.0 MiB | 200 MiB 以下 |

  - 「並行する」の時間は、複製を残す版で測った値。今の設定（並行の解析を終えたら複製を捨てる）でも解析の道は同じだが、ほかのアプリが CPU を使っている間に測ったので 6,061ms（5,353〜6,433ms）とばらついた。footprint とピークは今の設定の値。
  - 表示範囲に色が付くまでの時間（先頭 45〜54ms、末尾 63〜71ms）と、メインスレッドの処理の最長（0.2〜0.3ms）は、並行にしたときに 3 回測った値で、予算に収まった。
  - 全面置換は、ハイライトなしでも差分の計算の後に 100〜102 MiB 使う（左右がほぼ同じなら 84〜98 MiB）。そのため、解析後の footprint は並行しなくても、左右がほぼ同じ入力の予算（120 MiB）を超える。全面置換の解析後の予算は別の行にした（16 章）。
- 全面置換の後に、同じプロセスで操作を続けたときのメモリ（今の設定、5 回の中央値）:
  - 続けて 1% 変更の右を入れると、footprint は 153.8 MiB で、1% 変更だけを読み込んだとき（109.3 MiB）より多い。並行しなくても 145.0 MiB になる。ピークは 186.1 MiB で、5 回のうち 1 回は 201.6 MiB だった（並行しないと 5 回とも 188.9 MiB 以下）。並行で上乗せされる分がピークを 200 MiB の外に押し出すので、この操作のピークの予算は、依頼者の判断で 210 MiB にした（16 章）。
  - 続けて別の全面置換を入れると、footprint は 149.5 MiB、ピークは 183.5 MiB。
  - 増えた分は、解放されずに残ったデータではなく malloc の断片（解放したが OS に返していない領域）だった。今の設定で各 2 回、全行を解析し終えた後に `vmmap -summary` で比べると、malloc の使用中は 1% 変更だけなら 61.2 MiB、全面置換の後に 1% 変更を続けると 64.4〜64.5 MiB で、差は 3.3 MiB だけだった。断片は 2.1〜3.0 MiB（4〜5%）と 34.3〜34.4 MiB（35%）だった。`malloc_zone_pressure_relief` で返そうとしても 0 バイトで、効かなかった。断片を減らす方法は、まだ見つかっていない。

## 8. Unicode の検出と説明
- 検出は表引きの 74 文字に頼らず、次を対象にする。
  - 不可視: Monaco（VS Code）の InvisibleCharacters の表 + Unicode 属性（Cf、Default_Ignorable_Code_Point、Bidi_Control。Trojan Source の U+202A〜202E・U+2066〜2069 を含む）。属性の範囲表は、版を固定した UCD（Unicode Character Database）から xtask で生成する（unicode-properties は Default_Ignorable_Code_Point と Bidi_Control を持たず、icu_properties は依存が約 10 個増えるため、crate は使わない）。生成物に生成元の版とハッシュを書く。
  - 紛らわしい: Monaco の AmbiguousCharacters の表（_common と ja）。ロケールは ja に固定する（現行は OS の言語に依存する。利用者の大半である日本語環境の挙動に合わせ、環境による差をなくす。リリースノートに記載）。
  - 非 ASCII（nonBasicASCII、既定オフ）。
  - 表は tools/diff-oracle で版を固定した monaco-editor（MIT）から xtask で生成し、生成物をコミットする（出典とライセンスを記載）。
- 先頭の U+FEFF（BOM）は、Monaco がモデルを作るときに取り除くかを diff-oracle で確かめ、同じ扱いにする。
- 判定のロジックも Monaco の UnicodeTextModelHighlighter から移植する（表を引くだけでは、日本語の文中の全角記号の扱いなどが変わるため）。差分と同じく、Monaco が出す強調範囲のフィクスチャ（ja ロケール）を作って一致を確かめる。
- 説明: translations.json（74 文字）にある文字は現行の日本語の説明、ない文字は種類ごとの定型文（名前・コードポイント・注意点）。74 文字は core のパラメータ化テストで 1 文字ずつ、検出されることと説明が現行と同じことを確かめる。
- includeComments / includeStrings: Plain Text では常に対象。ハイライト中の言語では syntect のスコープでコメント・文字列を判定する。
- 表示: 文字に枠を描き（5 章）、マウスを置くと軽量な浮き窓（非アクティブの NSPanel、マウスが離れたら閉じる）で説明を出す。キーボードでは「カーソル位置の文字の説明を表示」をメニューから実行でき、VoiceOver でも読める。Monaco 標準ホバーの「この文字を除外 / 無効化」の操作は載せない（現行も説明表示が主目的）。

## 9. 画面と操作
- ウィンドウ: 1400x900、最小 800x600。タイトル「SnipDiff」。バージョンは About に移す。
- ツールバー（NSToolbar）: テーマ（ポップアップ: ライト / ダーク / システム。選択中の項目を表示）、空白無視、折り返し、入替、クリア。空白無視と折り返しはトグルで、オンのときは塗りつぶしの SF Symbol と選択状態で示す。幅が足りないときは NSToolbar の溢れに任せる。各ボタンのツールチップにショートカットを併記する。
- 入力ペインの上の細いバー（現行のラベル行を維持）: 見出し（Before / After）、改行コード（左右別）、貼り付け（全文を置換）、クリア（片側）。
- 入力と差分の分割: NSSplitView。差分パネルの高さは初期 350、最小 200、最大は（ウィンドウの高さ − 100）× 0.8（現行の usePanelResize と同じ）。最小化は差分パネルを畳み、復元で元の高さに戻す。「差分を最大化」は入力側を畳む（ウィンドウの全画面と用語を分ける）。
- 差分パネルのヘッダー: タイトル、Unified / Side by Side（NSSegmentedControl）、Compact（チェックボックス）、最小化・最大化。
- ステータスバー: 統計（+N / -N / N hunks）、状態（変換中・計算中・簡易表示）、フォントサイズ、インデント、言語、設定ボタン。
- 選択状態はシステムのアクセント色。ブランドの緑・赤は差分と統計だけに使う。
- メニュー（現行の main.ts を網羅）:
  - SnipDiff: SnipDiff について（Info.plist の NSHumanReadableCopyright と Credits.rtf）、更新を確認…、設定…（⌘,）、サービス、隠す / ほかを隠す / すべて表示、終了。
  - 編集: 取り消し / やり直し / カット / コピー / ペースト / すべて選択、検索（⌘F、find bar。差分ビューでも有効）、貼り付けて置換（⌃⌘V。フォーカス中の入力ペインの全文を置き換える）、Before に貼り付けて置換、After に貼り付けて置換、クリア（⌘K）、左右を入れ替え（⇧⌘K）。
  - 表示: Unified（⌘1）/ Side by Side（⌘2）/ Compact（⌘3）を状態のチェック付きで、テーマ、文字を大きく / 小さく / 標準（⌘+ / ⌘- / ⌘0 をフォントサイズに割り当て。現行の Chromium のズームの代わり）、次の変更 / 前の変更（F7 / ⇧F7。現行の Monaco の差分エディタと同じキー。F7 は fn が要るキーボードがあるので、⌥⌘↓ / ⌥⌘↑ も割り当てる）、折りたたみを展開 / すべて展開、差分パネルを最小化 / 差分を最大化、カーソル位置の文字の説明、全画面。
  - ウィンドウ: しまう、拡大縮小、Before へ移動（⌥⌘1）/ After へ移動（⌥⌘2）/ 差分へ移動（⌥⌘3）、すべてを手前に。
  - ヘルプ: キーボードショートカット一覧、このバージョンの変更点。
- 次の変更 / 前の変更は、差分ビューのカーソルをハンクの先頭へ移してスクロールし、VoiceOver に「変更 2/5: 削除 2 行、追加 3 行」のように読み上げさせる（アクセシビリティの通知）。
- 色だけに頼らない: 通常モードでは行番号の横に +/- の印を出す（コピーには入らない）。Compact は現行どおり色だけの最小の表示なので、印が要る利用者は通常モードを使う（F7 の読み上げはどちらのモードでも効く）。ヘルプの「変更点」と Compact の説明に「色の区別が難しい場合は通常モードを」と書く。
- 設定ウィンドウ（macOS 標準、⌘,）: NSTabViewController のツールバー式のタブ（一般 / デフォルト / 開発者向け。開発者向けは開発ビルドのみ）、中身は NSGridView のフォーム。変更は即時反映し、キャンセルは廃止する。各タブに「デフォルトに戻す」（確認付き）を置く。仕様書 04 と README にこの変更を書く。
- 初回起動（Electron 版からの移行時だけ）: 1 回だけ「新しい SnipDiff になりました」のシートを出す。変わったこと（ツールバー、設定は即時反映、更新の画面）と、なくなった機能（ミニマップ、単語補完、括弧の強調・自動で閉じる、複数カーソル、行の移動・複製、アクセントカラーの設定、構文の色つきのコピー）を数行で直接書き、詳しくはヘルプの「このバージョンの変更点」へ案内する。このシートを閉じるまで Sparkle の startUpdater を遅らせ、更新のダイアログと重ならないようにする（初回だけ。シートを開いたまま放置しても確認が止まらないよう、遅らせるのは最長 5 分）。
- About に、使っている crate（cargo-about で生成）と、移植したコード（Monaco の差分と Unicode の判定、jsdiff）、VS Code のテーマ、Sparkle、ハイライトの構文（two-face が bat から集めたもの。two-face の acknowledgement）のライセンスの告知を載せる（MIT と BSD-3-Clause は配布物に告知が要る）。two-face はビルド時の依存なので、cargo-about でビルド時の依存を外さない。

## 10. 編集機能の扱い
| 機能 | 扱い |
|---|---|
| 取り消し・単語移動（⌥←→）・ダブルクリック選択 | NSTextView 標準（日本語の単語境界はむしろ良くなる） |
| 検索（⌘F） | NSTextView の find bar（入力・差分の両方） |
| Tab / ⇧Tab の複数行インデント、insertSpaces（Tab → 空白、Backspace でインデント単位削除） | 実装する（優先） |
| Enter で前の行の字下げを引き継ぐ（Monaco はプレーンテキストでも引き継ぐ） | 実装する（textView:doCommandBySelector: で insertNewline: を受けて数行） |
| 折り返し（入力側のみ） | 実装する（折り返し行の字下げはなし） |
| 検索の正規表現 | なし（NSTextView の find bar は正規表現に対応しない。リリースノートに記載） |
| ミニマップ、単語補完、入力側のコード折りたたみ | 削除（理由: 差分確認の用途で効果が小さく、描画とメモリのコストが大きい）。設定項目もない |
| 括弧の対応強調・自動で閉じる、同じ語の強調、現在行の強調、複数カーソル、行の移動・複製・削除 | 削除（リリースノートに記載） |
| Unicode のホバーの「この文字を除外 / 無効化」 | 削除（リリースノートに記載） |
| アクセントカラーの設定（青 / 緑） | 削除。選択状態などはシステムのアクセント色（macOS の作法）。差分と統計の緑・赤は固定 |

## 11. 設定
- ~/Library/Application Support/SnipDiff/config.json を同じキーで使う（仕様書 04 の snip-diff/ は誤りなので直す）。
- 書式は electron-store に合わせる: タブ字下げ、末尾改行なし、キー順を保つ（serde_json の preserve_order）、一時ファイル + rename。
- 読み込み: サイズの上限（1MB）。項目ごとに型・範囲を検証し、不正な項目だけ既定値にする。defaultOptions は既定値と深いマージ。パースに失敗したら config.json.bak に退避して既定値で起動し、利用者が設定を変えるまで元のファイルを上書きしない。未知のキーは書き戻す。キー名は変えない（Electron 版に戻しても読める）。
- キーの扱い:
  | キー | 扱い |
  |---|---|
  | theme、defaultLanguage、defaultEOL、devMode | 維持 |
  | defaultOptions の ignoreWhitespace / viewMode / compactMode / wordWrap / tabSize / fontSize / insertSpaces / hideUnchangedRegions / renderWhitespace | 維持 |
  | defaultOptions の renderControlCharacters / unicodeHighlight.* | 値があれば従う。設定画面には出さない（現行も出していない）。既定は制御文字の表示オン、不可視・紛らわしい文字の検出オン、非 ASCII オフ、コメント・文字列も対象 |
  | autoUpdate | 維持（Sparkle と同期、12 章） |
  | defaultOptions.normalizeEOL、defaultOptions.diffAlgorithm | 保持のみ（意味は固定: 改行の違いは無視、advanced。現行も設定画面に項目がない） |
  | accentColor | 保持のみ。設定画面の「アクセントカラー」は削除し、システムのアクセント色に従う（リリースノートに記載） |
  | shortcuts、clipboardHistorySize、clipboardHistoryTTL、crashReport | 保持のみ（現行も未使用） |
- 設定の変更が現在のセッションに及ぶ範囲（現行は「保存」の時点で、options・言語・改行コードを現在のセッションにも適用している。即時反映でも同じ範囲にする）:
  | 設定 | 現在のセッションへの反映 |
  |---|---|
  | テーマ | 即座に反映 |
  | defaultOptions の各項目 | 即座に反映（現在のセッションの同じ項目を上書き） |
  | defaultLanguage | 即座に反映（左右の言語） |
  | defaultEOL | 即座に反映（左右の改行コード。テキストは LF のままなので、変わるのはコピー時の改行だけ） |
  | autoUpdate | Sparkle に即座に反映 |
- 「デフォルトに戻す」で戻すキー: 一般タブは theme と autoUpdate（true。コードの既定に合わせる。18 章の autoUpdate の行と同じ判断で、仕様書 04 の更新に含める）、デフォルトタブは defaultOptions・defaultLanguage・defaultEOL、開発者向けタブは devMode。accentColor と未使用のキー（shortcuts など）は書き換えない。

## 12. 自動更新（Sparkle 2）
- Info.plist: SUFeedURL=`https://github.com/shiroemons/snip_diff/releases/latest/download/appcast.xml`、SUPublicEDKey、SUEnableAutomaticChecks=YES（初回の許可ダイアログを出さない）、SUScheduledCheckInterval=43200（現行と同じ 12 時間）、SUAllowsAutomaticUpdates=NO（「自動でダウンロードしてインストール」の選択肢を出さず、切り替えを autoUpdate の 1 つに保つ。現行も自動ダウンロードはしない）、SUVerifyUpdateBeforeExtraction=YES。
- Sparkle は objc2 の extern_class! で宣言し、リンクしない。Contents/Frameworks/Sparkle.framework を NSBundle で読み込む（build.rs も rpath も要らず、cargo run やテストは Sparkle なしで動く）。
  - 読み込むパスは Bundle.main の Contents/Frameworks に固定し、環境変数や外部のパスは使わない。
  - entitlements が空なのでライブラリ検証が効き、読み込めるのは同じ Team ID で署名し直した Sparkle だけ（14 章で再署名する）。段階 0 で、実際に読み込めることを、製品と同じ署名の構成（Developer ID、entitlements なし、Hardened Runtime、timestamp）で確かめる。ad-hoc 署名では確かめられない。段階 0 の実測では、Hardened Runtime を付けた ad-hoc 署名の本体は、同じく ad-hoc 署名の Sparkle の読み込みを拒んだ（Team ID がないため）。Hardened Runtime を付けなければ読み込めるが、そのときはライブラリ検証が効いていない。そのため、配布スクリプトの ad-hoc 署名は Hardened Runtime を付けず、開発中の動作の確認だけに使う。
  - 読み込めないときは、起動は続けるが、ログに残し、設定の「一般」に「更新機能が使えません」と出す（黙って自動更新を失わないため）。CI のスモークテストで、署名後の .app を起動して Sparkle の読み込みの成功を確かめ、失敗したらリリースを止める。
  - 起動の経路に入れない: Sparkle の読み込みと startUpdater は、最初のフレームを描いた後に、performSelector:withObject:afterDelay: の遅延 0（ランループのタイマー）で行う。試作の READY の計測と同じ予約の仕方にする（dispatch のメインキューの非同期は、ランループが待機に入る前に処理され、最初のフレームのコミットより先に走ることがあるため。CF の実装からの推測なので、段階 0 で window_ms と READY で確かめる）。Electron 版からの移行の初回は、さらに初回のシートを閉じるまで遅らせる（9 章）。Sparkle と一緒に WebKit などが読み込まれるかもしれない（推測）ので、段階 0 で Sparkle のありなしの window_ms と footprint の差を測る。
  - Sparkle は cargo の管理外なので、版と sha256 をスクリプトで固定し、Renovate で更新を知らせる。extern_class! はメソッドの署名のずれを型で検出できないので、Sparkle を上げるたびに段階 0 の試験をやり直す。
- 起動の順: SPUStandardUpdaterController を startingUpdater:NO で作る → config.json の autoUpdate を automaticallyChecksForUpdates に反映 → startUpdater。autoUpdate=false の利用者に起動直後の確認が走らないようにするため。設定ウィンドウで変えたら両方に書く（正本は config.json）。
- 更新の UI は Sparkle 標準（現行の独自バナー・起動 3 秒後の確認・800ms の最低表示はこれに置き換える）。設定の「一般」とアプリメニューの両方に「今すぐ確認」を置く。
- 非サンドボックスなので、Sparkle.framework の XPCServices（Installer.xpc・Downloader.xpc）はすべて外す。Sparkle の公式ドキュメント（Sandboxing）に「サンドボックスでないアプリは XPC サービスを有効にせず、削除してよい」とある。残すのは Autoupdate と Updater.app。
- appcast の enclosure は、latest-mac.yml と同じ最終 zip（公証・ステープル後）を指す。EdDSA 署名（sign_update）も sha512 もこの 1 つのファイルから計算する。sparkle:minimumSystemVersion=13.0 を入れる。リリース資産は公開後に差し替えない。
- EdDSA 秘密鍵: オフラインの控えを持つ。GitHub の保護された environment（承認者あり）のリリースジョブだけに渡す。Developer ID の証明書も同じ environment に置き、同じ承認者の下で使う。鍵の交換手順（Developer ID が同じなら Sparkle は鍵の交換を許す）を運用文書に書く。
- ベータは GitHub のプレリリースの DMG を手動で配る（latest/download はプレリリースを返さないため。ベータの利用者は正式版の appcast でそのまま正式版へ上がる）。

## 13. 既存ユーザーの移行
- Rust 版も識別子 `com.snipdiff.app`、Team ID U4Y9MKZ4GZ の Developer ID で署名し、Electron 版の electron-updater（Squirrel.Mac）から更新できるようにする。
- Rust 版のリリースにも latest-mac.yml を載せ続ける。書式は現行に合わせる: version、files[]（url・sha512・size。zip と dmg）、path、sha512、releaseDate（ISO 8601）、minimumSystemVersion: 22.0.0。sha512 は `openssl dgst -sha512 -binary | base64`。ステープル後の最終 zip から計算する。
- zip は `ditto -c -k --keepParent` で作り、名前は SnipDiff-<ver>-universal-mac.zip。直下に .app、Sparkle.framework のシンボリックリンクを保つ。blockmap は作らない（なしで更新できることを試験で確認）。
- 機械検査（scripts/verify-migration.sh、CI で実行）:
  - 旧版（2026.10.1）の designated requirement で新版を検証する（`codesign --verify -R="<旧 DR>" SnipDiff.app`）。Squirrel.Mac の検証に最も近い。
  - codesign --verify --strict --deep、spctl -a。
  - Sparkle.framework に XPCServices が残っていないこと。
  - 最終 zip から sha512 と EdDSA 署名を再計算し、latest-mac.yml と appcast.xml の両方と一致すること。
  - CFBundleVersion が直前の版より大きいこと。latest-mac.yml の version、CFBundleShortVersionString、appcast の sparkle:shortVersionString が一致すること。
- 版番号（0 埋めなしの CalVer）と最小 OS（13.0 と、latest-mac.yml 用の Darwin 版 22.0.0）は、スクリプトの 1 つの変数から作る。
- 実機試験: 直前の Electron 版（いまは 2026.10.1）から Squirrel 経由で Rust 版に上がること、上がった Rust 版が Sparkle で次の版に上がれること。本番の配信先（latest）は公開するまで試せないので、配信先だけを検証用リポジトリに向けた同じコード・同じ証明書のビルドで試す（段階 0 と段階 4）。
- 段階 0 の試験の条件:
  - 検証用の Electron ビルドと配布版の 2026.10.1 で、designated requirement・Info.plist・entitlements・Hardened Runtime のフラグが同じことを `codesign -d -r-` と `codesign -d --entitlements -` で比べる（Squirrel が使うのは旧アプリの DR なので、ここがずれると段階 0 が通っても本番で落ちる）。
  - Sparkle は本番と同じ形式の鍵（同じ生成手順と sign_update）で試す。ただし鍵そのものは検証用に別に作り、本番の鍵と混ぜない。検証が終わったら、検証用リポジトリのリリースと資産を消すか、リポジトリを非公開に戻す。
  - 試験は新しい macOS のユーザーか VM で行う（両方のアプリが実物の Application Support と UserDefaults を使い、後始末で書き換わるため）。毎回、config.json、UserDefaults、~/Library/Caches/snipdiff-updater、ShipIt のキャッシュを消してから始める（古いキャッシュで偽の成功にならないように）。macOS 13 の動作もこの VM で確かめる。
  - アプリは /Applications に置いて起動する（DMG から直接起動すると App Translocation で Squirrel の置き換えが失敗する）。
  - 検証用リポジトリは公開リポジトリにし、タグは `v<version>`、draft やプレリリースにしない。まず Rust 版の 1 つ目だけを公開して Squirrel を確かめ、次に 2 つ目と appcast を公開して Sparkle を確かめる（最初から 2 つ置くと Electron が新しい方へ飛ぶ）。試験用の版は本番に使う版より小さくする。
  - electron-updater は macOS では sha512 の照合だけで、署名は Squirrel が検証する。ダウンロードした zip には検疫属性が付かないので、公証の問題は段階 0 では見つからない。公証は verify-migration.sh の spctl と stapler で別に確かめる。
- 切り替えのリリースの直後に、(1) 配布中の Electron 版の実機から更新できること、(2) 本番の appcast と本番の鍵で、Rust 版が次の版に上がれることを確かめる。(2) の次の版は利用者にも届くので、版番号だけを上げた同じ内容のビルドにし、リリースノートにもそう書く。切り替えの後に出す最初の修正版で確かめる場合は、切り替えから 7 日以内に出す（本番の appcast の URL や鍵に誤りがあると、Rust 版に上がった全員が自動で更新できず、DMG を入れ直すことになるため、長く放置しない）。
- (2) はできれば切り替えの前にも確かめる: 現行の最新リリース（Electron 版）に、Rust のベータ向けの appcast.xml を資産として足し、本番の SUFeedURL と本番の鍵を埋めた Rust のベータで、次のベータへ上がることを確かめる。electron-updater は appcast.xml を読まないので、Electron 版の利用者には影響がない（推測なので、段階 0 の別の試験として 1 度試す）。切り替えのリリースが latest になれば、この appcast.xml は置き換わる。(1) が失敗したら、そのリリースをプレリリースに変えて latest を直前の Electron 版に戻し（electron-updater はプレリリースを見ない）、直した版を出す。戻している間、すでに Rust 版に上がった利用者の Sparkle は appcast が見つからず静かに失敗するが、直した版を出すまでの間なので許容する。Electron 版に戻した利用者の Application Support からは許可リストの名前が消えているが、Electron 版が作り直すので害はない。この手順と注意を運用文書に書いておく。
- 初回起動の順: (1) Electron 版の残り（Application Support/SnipDiff/Local State など）の有無で「Electron 版からの移行」を判定し、(2) 結果を UserDefaults に記録し、(3) 後始末をし（2 回目の起動でもう一度行い、その後に完了を UserDefaults に記録する）、(4) 移行なら案内のシートを出す。記録は config.json に入れない（Electron 版に戻したときの互換のため）。
- 後始末（移行後の 1 回目と 2 回目の起動で行い、2 回目の後に完了を記録する。Squirrel の更新の直後は、終了中の旧 Electron のプロセスが Local State などを書き直すことがあるため（推測）、2 回目で残りを消す。削除は冪等）: ~/Library/Application Support/SnipDiff がシンボリックリンクなら何もしない。そうでなければ、直下の次の名前を完全一致で削除する。Cache、Code Cache、GPUCache、DawnCache、DawnGraphiteCache、DawnWebGPUCache、GraphiteDawnCache、GPUPersistentCache、Local Storage、Session Storage、blob_storage、Cookies、Cookies-journal、DIPS、DIPS-wal、SharedStorage、Shared Dictionary、Trust Tokens、Trust Tokens-journal、Network Persistent State、Local State、Preferences、declarative_performance_observer.db、declarative_performance_observer.db-journal、DevToolsActivePort。~/Library/Caches/snipdiff-updater と ~/Library/Caches/com.snipdiff.app.ShipIt は 2 回目以降の起動で削除する。削除はバックグラウンドのスレッドで行い、起動の経路に入れない（ファイルの削除だけで AppKit には触らない。完了の記録だけをメインスレッドに戻して書く）。
  - symlink_metadata で確認し、シンボリックリンクは辿らずリンク自体だけ消す。失敗はログに残して続行する。config.json とほかのファイルには触らない。
  - ~/Library/Preferences/com.snipdiff.app.plist は消さない（Rust 版の UserDefaults の領域そのもの）。~/Library/HTTPStorages/com.snipdiff.app（Sparkle の通信が使う）と ~/Library/Saved Application State/com.snipdiff.app.savedState（ウィンドウの復元が使う）も、Rust 版が使うので消さない。
- 版番号は CalVer（例 2027.1.0）を保ち、Electron 版より大きくする。

## 14. 配布・署名・CI
- GitHub Actions の macOS ランナーで aarch64 / x86_64 をビルドし lipo で universal にする。`cargo build --locked -p snipdiff-mac --profile dist`（fat LTO は配布用の dist プロファイルだけ）。
- MACOSX_DEPLOYMENT_TARGET=13.0 は `.cargo/config.toml` の `[env]` に書き、両方のスライスの最小 OS を `vtool -show-build` で CI が検査する。macOS 14 以降の API は `available!` で分岐する。macOS 13 のランナーは廃止済みなので、13 での動作は段階の終わりに VM で確かめる。
- x86_64 のスライスも CI でテストを動かす（macos-15-intel のランナー。2027 年 8 月まで使える）。
- ランナー（macos-latest でなく版を指定）と Xcode の版を固定する。SDK の版で AppKit の見た目と挙動が変わるため（SDK 26 以降で Liquid Glass の見た目になるなど）。上げるときは描画命令のテストと手動確認をやり直す。
- 署名は内側から外側へ個別に（Sparkle.framework の Autoupdate → Updater.app → Sparkle.framework → 本体。XPCServices は署名の前に取り除く）。`codesign -f -o runtime --timestamp`、entitlements なし。`--deep` は使わない（Sparkle の公式ドキュメントも禁止している）。
- DMG は hdiutil で作る（アプリ x130,y220、Applications のリンク x410,y220、現行と同じ配置）。名前は SnipDiff-<ver>-universal.dmg（現行と同じ）。公証（notarytool）してステープルする。
- latest-mac.yml と appcast.xml を生成して添付する。LSApplicationCategoryType=public.app-category.developer-tools、アイコンは resources/icon.icns を引き継ぐ。
- Homebrew cask（shiroemons/homebrew-tap の snip-diff）の更新は続ける。`auto_updates true` を足し（アプリが自分で更新するため、brew と二重にならないように）、zap の対象（Application Support/SnipDiff、Preferences の plist、Saved Application State）は維持する。HOMEBREW_TAP_TOKEN は tap リポジトリだけに書ける権限にする。
- ワークフローの `permissions: contents: write` はリリースのジョブだけに付け、ほかは read にする。
- CI: cargo fmt / clippy（-D warnings、unsafe_op_in_unsafe_fn、undocumented_unsafe_blocks）/ test、`cargo deny check advisories licenses bans sources`。Actions は commit SHA で固定する。既存のシークレットを再利用し、Sparkle の鍵を追加する。
- unsafe の閉じ込めは仕組みで守る: snipdiff-core は `#![forbid(unsafe_code)]`、snipdiff-mac は `#![deny(unsafe_code)]` で `mod ffi` だけ許可する。define_class! はすべて ffi/ に置き、薄い踏み台にして中身は安全な側の関数に渡す。NSLayoutManager は objc2 では AnyThread 扱いなので、サブクラスは thread_kind = MainThreadOnly にする。Tab・Backspace・Enter の処理は textView:doCommandBySelector: で行う（このためのサブクラスは要らない）。NSTextView のサブクラスは、コピー時の改行コード（6 章の 8）と、貼り付けの代案（6 章の 7）のためだけに作る。
- define_class! のメソッドは `extern "C-unwind"` で、panic が AppKit のフレームを突き抜けるので、踏み台の中で catch_unwind し、ログに残して既定の動作に戻す。core には「どんな入力でも panic しない」性質テストを置く。

## 15. テスト
- 3 層:
  1. core: 単体テスト、フィクスチャとの一致（差分・Compact・Unicode）、session の状態遷移、engine の取り決め（世代・最新だけ・panic）、表示モデルと描画命令のスナップショット、性質テスト（ハンク数の定義、空白無視、改行の扱い）。
  2. mac のシナリオテスト: テスト専用の feature（`e2e-driver`）でだけ入る台本実行機能（貼り付け、メニュー操作、表示切替、設定変更）で、本物の AppKit のイベント経路を通して状態を JSON に出して確かめる。テストはアプリを子プロセスで起動して行う（libtest は別スレッドでテストを動かし、MainThreadMarker が取れないため）。製品ビルドに入っていないことは、台本実行機能に固有の文字列を入れておき、最終バイナリを `rg -a` で調べて確かめる（strip したバイナリではシンボルの検査が効かないため）。
  3. 描画: 描画は「表示モデル → 描画命令」を core の純関数にし、mac 側は命令を矩形に写すだけにする。命令のスナップショットで描画の正しさを CI で確かめる。オフスクリーン描画（cacheDisplayInRect、画面収録の権限は不要。試作で実証済み）のビットマップは、ランナーの OS やフォントの更新で揺れるので CI の合否には使わず、各段階の終わりの手動確認で現行 Electron 版と見比べるのに使う。
- 手動確認の一覧: 日本語 IME（ことえり・Google 日本語入力）、VoiceOver で貼り付けから差分確認まで（F7 の読み上げを含む）、ダーク / ライトの切替、Compact の濃い背景の上でハイライトの文字色が読めること、文字範囲の角丸の見た目（現行と見比べ）、⌃⌘V などのショートカットがよく使うアプリと衝突しないこと、ハイライト中の言語で IME の変換中にスクロールしても変換と表示が崩れないこと、仮の色から正しい色に変わるときに行全体が点滅しないこと、初回のシートを開いたまま 5 分たって Sparkle の確認が始まったときの重なり方、Electron 版からの更新。
- シナリオに足すもの: 入力ペインの中で選択した文字列をドラッグで移動し、取り消しで戻る（ペーストボードに文字列の型だけを書くので、ドラッグの移動が壊れていないことを確かめる）。ほかのアプリから書式付きの文字列を貼っても、フォント・行の高さ・色が変わらない。
- 既存テストの移植: 単体 465 件と E2E（12 ファイル、skip を除いた有効件数を数える）のすべてを、下の 5 つの分類に分け、旧テスト名 → 新テスト名の対応表（tests/migration-map.tsv）を成果物にする。捨てる例: React の描画や props に依存するテスト、UpdateNotification（Sparkle に置換）、compactThemes。
  - 旧テスト名の一覧は、段階 2 の開始時（Electron 版のコードがまだあるうち）に vitest と Playwright の一覧出力から 1 回だけ作って凍結する。
    - 凍結した一覧は tests/migration-old-tests.tsv。単体 465 件と E2E 159 件で、名前は describe からテストまでを「 > 」でつなぐ（vitest の一覧出力と同じ形）。
    - 単体のうち diffUtils と compactThemes の 20 件は、vitest の設定で除外されていて今は走らない（Monaco のモックが読み込みで失敗する）。一覧出力に出ないので、ソースから名前を拾った。
    - E2E のうち 26 件は、対象の要素がないなどの理由で、実行時に必ず skip される。有効件数は 133 件。skip の判定はコードを読んで行い、E2E は走らせていない（クリップボードを書き換えるテストがあるため）。
  - core と描画への分類は GUI に依存しないので、段階 1 の後に GPUI へ撤退した場合もそのまま使う。
  - CI のスクリプトで、凍結した旧テスト名がすべて対応表にあること、対応表の新テスト名が `cargo test -- --list` などに実在することを検査する（台帳が古くならないように）。この検査は切り替えのリリースまでで止める（その後も回すと、Rust のテスト名を変えるたびに台帳を直すことになるため）。
    - 検査は scripts/check-migration-map.sh で、scripts/check-rust.sh から回す。切り替えのリリースの前に `--complete` を付けて、core・シナリオ・描画の行に新テスト名がすべて入っていることも確かめる。
  - 分類は「core へ / シナリオへ / 描画へ / 捨てる（理由）/ 移植の対象外（未使用のコードのテスト。updateLeftBuffer 系や createBuffer の言語の上書きなど）」の 5 つ。捨てると対象外を分けて、件数の突き合わせで迷わないようにする。
    - 対応表の列は kind・old_file・old_name・class・new_test・note。class の値は順に core・scenario・render・drop・out-of-scope。
    - new_test は `<crate>::<テストのパス>`（例: `snipdiff_core::text::tests::the_majority_eol_matches_monaco`）で、移植したときに埋める。note には、core なら移す先のモジュールと確かめること、drop と out-of-scope なら理由を書く。
    - 段階 2 の開始時の分類は、core 128 件、シナリオ 64 件、描画 4 件、捨てる 353 件、対象外 75 件。
    - 捨てるのが多いのは、何も検査していないテストが多いためである。たとえば unicode-tooltip の 78 件は、エディターが見えることしか確かめていない。Unicode の検出と説明文は core の unicode に、印の描画とツールチップはシナリオと描画に、新しくテストを書く。
    - 対象外の 75 件は、製品のコードで使われない関数と定数のテストである。内訳は diffStore の 7 つの操作（swapBuffers など）が 24 件、shared/utils の 9 つの関数（detectEOL・createBuffer など）が 43 件、SUPPORTED_LANGUAGES が 8 件。detectEOL は createBuffer から呼ばれるが、初期化では結果が既定値で上書きされ、ほかの呼び出し元は未使用の操作だけである。
  - useCompactMode.test は、DOM の照合に依存するものを「捨てる」、範囲の計算は「core へ」に分ける。
  - 設定画面のテストは、即時反映と「現在のセッションへの反映」（11 章）の振る舞いとしてシナリオへ移す。

## 16. 性能の予算
research/baseline.md の実測（この Mac、arm64）から決めた。製品の universal ビルドを同じ Mac・同じハーネスで測る。起動・メモリ・CPU は 3 回の中央値、打鍵は 50 打鍵（連打を含む）の p50 と p95 で判定する（1 打鍵 × 3 回だと、ばらつきで撤退が決まってしまうため）。

| 項目 | 現行 Electron（実測） | AppKit 試作（実測） | 予算 | 測るビルド |
|---|---|---|---|---|
| 起動からウィンドウ表示（window_ms） | 351ms | 183ms | 250ms 以下 | 製品 |
| 起動から操作可能まで（入力にカーソルがあり、内容が描かれた最初のフレーム） | 492ms（TTI。Playwright の launch() から） | 167ms（READY。main() の先頭からで、dyld の時間を含まない） | 300ms 以下（winwatch と同じ時計で、プロセスの起動時刻から） | 製品 |
| アイドル時の footprint（autoUpdate=false） | 227.5 MiB | 26.9 MiB | 50 MiB 以下 | 製品 |
| 2 万行読み込み後の footprint | 355.5 MiB（Playwright 接続中。同じ状態のアイドルは 237.1 MiB） | 68.1 MiB | 120 MiB 以下 | e2e-driver |
| 2 万行（1% 変更）: 貼り付けから差分が一致して描かれるまで | 291ms | 73.6ms（DIFF_MS。起点が違う。うち一時属性 62ms は製品で使わない） | 150ms 以下。加えて、移植版の差分での最初の実測（段階 1、similar を使ったときは段階 2）の 1.5 倍を後退の検知線にする | e2e-driver |
| 2 万行: 打鍵から差分ビューのテキストと強調が最新の入力に一致するまで（50 打鍵: 500ms 間隔の単打 40 回と、5 文字の連打 2 回の最後の打鍵） | p50 268ms・p95 273ms（24 打鍵。テキストだけなら 23ms。強調は Monaco が 200ms 待ってから計算し直す） | 15〜21ms + 150ms の待ち（非公式） | p50 24ms 以下・p95 50ms 以下。終点は「入力の版が一致する世代を差し替えた後の最初のフレーム」（Electron は requestAnimationFrame ごとの判定） | e2e-driver |
| 打鍵から入力ペインに文字が描かれるまで（メインスレッドが止まらないこと。全面置換の計算中とハイライトの最中も含む） | - | - | p95 16ms 以下 | e2e-driver |
| 2 万行（1% 変更）、Compact オン: 貼り付けから Compact の強調まで | 311ms | - | 150ms 以下（段階 2 で判定） | e2e-driver |
| 2 万行の全面置換: 貼り付けから差分が描かれるまで | 5,242ms（Monaco の 5 秒の上限に当たる）、計算後の footprint 601.5 MiB | - | 5 秒の上限内（上限に当たれば簡易表示）。新しい入力から古い計算が止まるまで 10ms 以下。ピークの footprint（phys_footprint_peak）200 MiB 以下 | e2e-driver（止まるまでは core の diff_bench） |
| 全面置換の後に Compact をオン | 60 秒以上固まる | - | 150ms 以下（上限を超えた範囲は Monaco の範囲で塗る）。ピークの footprint 200 MiB 以下。段階 2 で判定 | e2e-driver |
| 2 万行の JS（左右）: 言語を選んでから表示範囲がハイライトされるまで（ファイルの先頭と末尾の両方で） | -（未計測） | -（全文の解析は片側 2,831ms） | 100ms 以下（途中は推定した開始状態での仮の色を含む） | e2e-driver |
| 2 万行の JS（左右。全面置換は次の 2 行）: 全文のハイライトが終わるまで | - | - | 7 秒以下（片側 2.8 秒 × 2 に余裕）。その間にメインスレッドが止まる最長の時間 16ms 以下。終わった後の footprint 120 MiB 以下 | e2e-driver |
| 2 万行の JS の全面置換（左右の全行が異なる）: 全文のハイライトが終わるまで | - | - | 7 秒以下（並行しないと 7,595ms かかるので、短い側の解析の残りが 1 万行を超えたら左右を並行して解析する。7 章） | e2e-driver |
| 2 万行の JS の全面置換: 全文のハイライトが終わった後の footprint | - | - | 145 MiB 以下（並行しないと 127.3 MiB。並行で増える分は、依頼者の判断で認めた） | e2e-driver |
| 2 万行の JS の全面置換の後に、同じプロセスで続けて 1% 変更を入れる: ピークの footprint | - | - | 210 MiB 以下（並行しないと 188.9 MiB 以下。並行で増える分は、依頼者の判断で認めた。7 章） | e2e-driver |
| 2 万行の JS の全面置換の差分の計算中に打ち続ける（JS のハイライトあり）: ピークの footprint | - | - | 210 MiB 以下（背面で 4 回 199.8〜203.6 MiB。全面置換に続けて操作するときと同じ扱いに、依頼者の判断でした） | e2e-driver |
| 2 万行・空白表示 all: 一定量ずつスクロールしたときの 1 回の描画時間 | - | - | p95 8ms 以下（120Hz の 1 フレーム）。空白の印は行ごとにまとめて描く | e2e-driver |
| アイドル時の CPU（30 秒） | 0.15 秒 | 0.01 秒 | 0.05 秒以下 | 製品 |
| .app（universal、Sparkle 込み） | 635MB | 0.77MB（arm64） | 20MB 以下 | 製品 |

- 計測の仕組み（winwatch、footprint の合計、2 万行と全面置換と real20k.js のデータを作る手順、起点と終点の定義、基準の TSV、計測した機種と OS）は scripts/bench にコミットする。ピークの footprint は /usr/bin/footprint が出す phys_footprint_peak を使う（アプリの中に計測用のコードは要らない）。ピークはプロセスの生涯の最大なので、ケースごとに起動し直して測る。
- メモリの予算は、アプリのデータの量で判定する。前面のウィンドウには、描画用のメモリ（vmmap の owned unmapped (graphics)。2 万行の操作の後で 94〜120 MiB）が乗る。この分は描き終えて数秒たつと OS が回収できる状態に変わり、footprint から外れるので、測る瞬間によって値が大きくぶれる。予算の数字は、この分が乗らない測り方の値から決めていたので、依頼者の判断で次のように判定する。
  - footprint の行（アイドル、読み込み後、全行のハイライトの後など）は、前面で操作の 10 秒後に測る。起動・アイドル・読み込み後を measure.sh で 10 秒後に測っていたのと同じ測り方である。
  - 10 秒後には描画用のメモリは外れる（3.2〜3.5 MiB）が、テキストのビューの表示用のバッファー（vmmap の IOSurface）が 38.7 MiB 残る。量はデータではなくウィンドウの大きさで決まる（前面で、データなしは 0 MiB、2 万行の読み込み後も JS のハイライトの後も 38.7 MiB）。予算の数字はこの分が乗らない測り方の値から決めていたので、依頼者の判断で、footprint の行はこの分を引いた値で判定する。e2e-driver の台本のケースは、計測のスクリプトが FOOTPRINT_DATA_MIB に出す。measure.sh で測るアイドルと読み込み後は引かない値で判定する（引かなくても予算内で、安全側である）。
  - ピークの行は、ウィンドウを透明にして前面に出さない e2e-driver のモード（`SNIPDIFF_E2E_HIDDEN=1`）で測る。このモードを背面のまま起動すると（`open -g`）、owned unmapped (graphics) はほとんどの回で 0 MiB になる。まれに乗る（26 ケース中 3 ケースで約 118 MiB）ので、最後の vmmap に乗っていた回は測り直す。代わりに IOSurface が 27〜62 MiB 乗り（前面は 5〜36 MiB）、アプリのデータ（malloc）は前面より 5〜11% 少なく出る（2 万行の貼り付けで前面 53〜54 MiB、透明 48〜49 MiB。全面置換の計算中の打鍵で前面 127〜131 MiB、透明 113〜117 MiB）。
  - 前面の描画用のメモリと表示用のバッファーは、判定とは別に vmmap で記録する。利用者がアクティビティモニタで見る値は、この分だけ大きい（2 万行の JS のハイライトの後で 126〜131 MiB）。減らせるかは段階 3 で調べる。
- 全面置換の「新しい入力から古い計算が止まるまで」は、core の examples/diff_bench.rs で、2 万行の全面置換の計算中に取り消しの印を立ててから計算が戻るまでを測る（5 秒の上限の中で 7 つの時刻に取り消す）。engine は取り消した計算が戻ってから次の入力を処理するので、戻るまでの時間がそのまま次の結果の遅れになる。取り消しが効くのは差分の計算の中だけだが、その前後の行の索引と射影は小さい（2 万行の打鍵の p50 で、索引 1.8ms・射影 0.3ms）ので、差分の計算を測れば足りる。アプリでの遅れ（e2e-driver の cancel の台本）は参考に記録する。
- 製品のビルドで測るのは、起動・アイドルのメモリ・CPU・大きさ。読み込み後のメモリと遅延は、データの読み込みと計測用の出力を足す e2e-driver 入りのビルドで測る。e2e-driver がメモリに影響しないことは、両方のビルドのアイドルの footprint を比べて確かめる。
- 比べる条件をそろえる: Electron 版は autoUpdate=false で測ったので、Rust 版も同じ状態で比べる。autoUpdate=true で更新の確認が走った後の値は、別の行として記録する。基準の Electron 版は署名していない arm64 のビルドなので、比べるときは署名のあり・なしとアーキテクチャをそろえる。
- Electron 版の計測（Playwright。差分の一致の判定、打鍵、連打、Compact、全面置換を含む）も、Electron 版を消すまでは同じ場所に置き、切り替えの前に同じ条件で両方を測って比べる。
- 段階 1 の終わりと、各段階の終わりに計測する。予算を超えたら次の段階に進まない。

## 17. 段階と完了条件
後戻りできない部分（更新の連鎖）と、方式の当否（AppKit で速く正しく描けるか）を先に確かめる順にする。
| 段階 | 内容 | 完了条件 |
|---|---|---|
| 0 | 更新の連鎖の確認: 空のウィンドウだけの Rust 版を、本番と同じ識別子・証明書・公証・zip・latest-mac.yml・Sparkle で作る。Electron 2026.10.1 と同じコードで、更新先だけを検証用の配信先（検証用の GitHub リポジトリのリリース。Sparkle は HTTPS が前提なので、ローカルの HTTP サーバーは使わない）に向けたビルドを同じ証明書で作り、そこから更新する。検証用ビルドの SUFeedURL も同じ検証用リポジトリに向ける。試験の条件は 13 章 | 実機（VM か新しいユーザー）で Electron → Rust 版（Squirrel）→ Rust 版の次の版（Sparkle）が通る。検証用ビルドと配布版の署名の比較が一致する。製品と同じ署名の構成で Sparkle を NSBundle で読み込める。verify-migration.sh が通る。Sparkle のありなしで window_ms・READY・footprint を測る |
| 1 | AppKit で成り立つかの判定（縦の一本）: mac の入力 2 枚・差分ビュー（別の storage、すき間の描画、スクロール同期、空白の印の描画、コピー時の改行）と、core の text・view（Side by Side の射影と、表示モデルどうしの差分）・engine・highlight（1 言語）。差分は、Monaco の移植が間に合わなければ、試作の similar を core の仮の feature で使ってよい（GUI の判定を Monaco の移植の完了に待たせないため）。Monaco の移植と diff-oracle は並行して進め、どちらの GUI になってもそのまま使う。移植版の core 単体のベンチ（行の対応づけ、2 万行の通常の編集と全面置換）は段階 1 から回し、全体の数字の見込みを移植版で出す | 16 章の予算の行のうち、起動・メモリ・貼り付け・打鍵（50 打鍵）・入力ペインの描画・ハイライト（2 万行の JS で 1 言語、先頭と末尾）・スクロール（空白表示 all）が予算内。移植版の差分を使っているときは、全面置換（取り消しとピークのメモリ）も予算内で、全面置換の計算中に打鍵したときの取り消しのテストが通る。similar を仮に使っているときは、GUI 側の項目だけで判定し、全面置換の 2 項目と後退の検知線の基準は段階 2 に移植版で測る（similar は時刻でしか打ち切れず、分割統治で経路を溜めないので、本物の取り消しとメモリの性質を測れないため）。2 万行で末尾へ飛んだときに左右の行の y が一致する。すき間の端のケースのスナップショットが通る。CRLF の貼り付けの取り消しのシナリオが通る。日本語 IME の手動確認。**撤退条件**: 段階 1 の終わりの時点で、6 章の 3 の内訳のうち GUI の部分（入力を送るまで・差し替え・レイアウト・描画）だけで 16 章の行の予算を超えていて改善の見込みがない（この状態では core をいくら直しても全体が予算に入らない）、または TextKit 1 で行揃え・すき間の描画が成り立たないときは、GPUI + gpui-component に切り替える。core の部分（差分・ハイライトの解析）が超えたときは、GUI を替えても同じだけかかるので撤退の理由にせず、core を直す。判断は開発者（リポジトリの管理者）が、16 章の計測値と内訳をもとに行う。撤退を考えるのは段階 1 の終わりまでで、段階 2 以降の GUI の問題は TextKit 1 の中で直す（段階 1 の判定は AppKit で進める。stage1-judgement.md）。core の大半はそのまま使えるが、gpui-component は UTF-8 のバイト範囲で装飾を指定するので、行の中で UTF-16 から変換する層を足す |
| 2 | 残りの画面と移植の仕上げ: Monaco の移植の完了（フィクスチャ一致）、Unified、Compact（jsdiff の移植）と折りたたみ、制御文字・Unicode、行番号と印、ステータスバー、メニュー、貼り付け・クリア・入替、テーマ、編集機能（Tab など）、F7 と読み上げ。開始時に旧テスト名の一覧を凍結し、分類表を作る | フィクスチャ一致。Compact の 2 行の予算を満たす。段階 1 で similar を使っていたら、全面置換の 2 項目を移植版で満たし、後退の検知線の基準を移植版の実測で決め直す。cargo-deny の bans で similar を禁止する。シナリオと描画命令のテストが通る。手動確認の一覧を満たす |
| 3 | ハイライト、設定ウィンドウ、session の残り、初回案内とリセットの確認 | 同上。ハイライトの最悪の 1 行の計測 |
| 4 | リリースの仕上げ: CI、cask、後始末、版番号の生成、ベータ（手動配布） | 機械検査が通り、ベータで問題がない |
| 5 | 切り替えのリリース → Electron 版の削除、仕様書と README の更新 | 性能予算と手動確認をすべて満たす |

## 18. 仕様と現行コードの食い違いの判定
| 項目 | 現行コード | 仕様書 | Rust 版 | 判定 |
|---|---|---|---|---|
| 統計 | 行数の差、hunks 固定 1 | 01「現在は固定で 1」 | 差分から正しく数える | コードの不備を直す |
| 改行コード（左右） | ラベルとして保存のみ。Monaco のモデルは setValue で多い方の改行に揃う | 01「LF, CRLF, Auto を個別設定可能」「LF と CRLF の違いを無視」 | テキストは LF で持ち、左右の改行コードはコピー時に適用する（6 章の 8）。貼り付けボタンでは多い方を検出して設定する。auto は「検出に従い、改行がなければ LF」。「混在」の表示は廃止。差分は改行の違いを無視 | 仕様どおりに実装（core のテストで検出・CR 単独・CRLF・コピー時の変換を先に固める） |
| 設定のリセット | resetSettings は devMode を戻さない（非テストコードから未使用）。画面のリセットは開発ビルドのみ devMode を戻す | なし | タブごとに戻す（11 章）。accentColor と未使用のキーは書き換えない | 新しい振る舞いとして定義 |
| autoUpdate の既定 | true | 01「既定オフ」 | true | コードを正とし仕様を直す |
| renderWhitespace の既定 | all | 01「可視化しない」、04「すべて」 | all | コードを正とし 01 を直す |
| 設定の保存先 | SnipDiff/ | 04「snip-diff/」 | SnipDiff/ | 仕様を直す |
| Compact の見た目 | 文字範囲の背景だけ（#3fb95080 / #f8514980、角丸 2px、ライト・ダーク共通）、空行は 40 の透明度 | 02・03「下線 + 薄い背景」、ライト・ダーク別の色 | コードと同じ | 仕様を直す |
| パネルの高さ | 初期 350、最小 200、最大 (高さ−100)×0.8 | 02「100〜800px」 | コードと同じ | 仕様を直す |
| updateLeftBuffer / updateRightBuffer | 未使用（呼ぶと言語と改行を潰す） | なし | 移植しない | 不要 |
| Compact の文字単位の再計算の上限 | diffChars に上限なし（全面置換の後に Compact をオンにすると 60 秒以上固まる） | なし | 上限（1 回の maxEditLength 4,096、再計算全体の作業量の上限、保険の壁時計の期限 500ms）を超えた範囲は Monaco の文字範囲を塗る（3 章） | コードの不備を直す |
| 簡易表示が出る条件 | Monaco（JS）が 5 秒の上限に当たったとき | なし | 同じ 5 秒の上限だが、Rust は速いので上限に当たる入力は減る | 改善として受け入れ、仕様に書く |

## 19. リスク
- TextKit 1 は Apple が TextKit 2 を推しているが、macOS 27.2 で動作する。テキスト表示は snipdiff-mac の 1 か所に閉じ込め、将来の置き換えに備える。
- objc2 の unsafe: ffi/ 以下に集め、SAFETY コメントを必須にする。
- 自作部品（行番号・空白・すき間・折りたたみ）の不具合: 表示モデルを core のテストで固め、描画はモデルを写すだけにする。
- Monaco の移植の誤り: フィクスチャとの一致と、ランダム入力での突き合わせで検出する。
- AppKit で予算や行揃えが成り立たない: 段階 1 で確かめ、撤退条件に当たれば GPUI + gpui-component に切り替える。core は GUI に依存しないので大半はそのまま使えるが、装飾の範囲を UTF-16 から UTF-8 に変える層が要る。
- 更新の連鎖が通らない: 段階 0 で、画面を作る前に確かめる。
- SDK の更新で見た目や挙動が変わる: ランナーと Xcode の版を固定し、上げるときに確認をやり直す。
