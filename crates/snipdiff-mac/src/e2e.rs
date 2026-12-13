//! 計測とシナリオのための台本実行（feature `e2e-driver`。製品には入れない。設計書 15・16 章）。
//!
//! 環境変数で台本を選び、結果は `NAME=値` の行で標準出力に出す（scripts/bench が読む）。
//!
//! | 環境変数 | 内容 |
//! |---|---|
//! | `SNIPDIFF_BENCH_LEFT`・`SNIPDIFF_BENCH_RIGHT` | 最初のフレームの後に左右の入力に読み込み、差分が描かれるまでを `DIFF_MS` に出す |
//! | `SNIPDIFF_E2E=typing` | 読み込みの後に 50 打鍵し、打鍵ごとの `KEY_MS`・`ECHO_MS` と p50・p95 を出して終了する |
//! | `SNIPDIFF_TYPING_WAIT=echo` | `typing` で、差分を待たずに、入力ペインに文字が描かれたら次の打鍵へ進む（`ECHO_MS` だけを出す）。全面置換のデータと組み合わせると、差分の計算中に打ち続ける。打った時点で差分が計算中だった数を `ECHO_BUSY_COUNT` に出す |
//! | `SNIPDIFF_E2E=scroll` | 読み込みの後に、差分ペインを先頭から 3 段ずつ 300 回、次に先頭から 1 画面ずつ末尾までスクロールし、1 回ごとの時間の p50・p95・最大を `SCROLL_LINE_*`・`SCROLL_PAGE_*` に出して終了する。1 回の時間は、スクロールの処理（新しく見えた行のレイアウトと右の同期）と、それで起きたテキストビューの `drawRect:` の時間の和（レイヤーの合成とウィンドウサーバーの時間は含まない）。動いたのに描画が起きなかった回の数を `SCROLL_UNDRAWN_COUNT` に出す |
//! | `SNIPDIFF_E2E=align` | 読み込みの後に差分ビューの末尾へ飛び、左右の同じ段の y の差を `ALIGN_DY` に出して終了する |
//! | `SNIPDIFF_E2E=snapshot` | 読み込みの後にウィンドウの中身（`snapshot-light.png` など）と、タイトルバーとツールバーを含む全体（`snapshot-light-window.png` など）を、ライトとダークで `SNIPDIFF_SNAPSHOT_DIR` に PNG で書き出して終了する。`SNIPDIFF_SNAPSHOT_NEXT` にファイルがあれば、先に右の入力をその中身に差し替える。`SNIPDIFF_SNAPSHOT_AT=end` なら、入力と差分ペインを末尾までスクロールしてから撮る。撮るたびに、本文がガターに隠れていないかを `SNAPSHOT_TILED` で出す |
//! | `SNIPDIFF_E2E=highlight` | 読み込みの後に言語を JavaScript にし、表示範囲に色が付いて描かれるまでを `HL_VISIBLE_MS`、左右の全行を解析し終えるまでを `HL_FULL_MS`、結果を受け取ったときのメインスレッドの処理の最長を `HL_MAIN_MAX_MS` に出して終了する。`SNIPDIFF_HIGHLIGHT_AT=end` なら、先に入力と差分ペインを末尾までスクロールする |
//! | `SNIPDIFF_E2E=crlf` | 読み込みの後に、左の入力の末尾へ CRLF の文字列を ⌘V と同じ道で貼り付け、1 文字打ってから ⌘Z を 2 回する。貼り付けが LF に直ったか（`CRLF_PASTED`）、1 回目の取り消しで打った文字だけが戻るか（`CRLF_UNDO_TYPING`）、2 回目で貼り付けの前に戻るか（`CRLF_UNDO_PASTE`）を 1 か 0 で出し、全部が 1 なら `CRLF_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=ime` | 読み込みの後に、左の入力の末尾でインプットメソッドと同じ道（`setMarkedText:…`）で変換中の文字を 3 回伸ばしてから確定する（`insertText:…`）。変換中は差分に送らないか（`IME_MARKED_HELD`）、確定の操作の中で送るか（`IME_COMMIT_AT_ONCE`）、次の実行ループで送り直さないか（`IME_COMMIT_ONCE`）を 1 か 0 で出し、全部が 1 なら `IME_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=cancel` | 読み込みの後に、右の入力を ⌘A → ⌘V と同じ道で `SNIPDIFF_CANCEL_TEXT` のファイルの中身に差し替え、`SNIPDIFF_CANCEL_AFTER_MS`（既定 4500）後に右の入力で ⌘Z と同じ取り消しをする。全面置換の計算の途中で次の入力が来たときの遅れを測る。取り消しの時点で差分が計算中だったかを `CANCEL_BUSY`、元の文字列に戻ったかを `CANCEL_RESTORED` に 1 か 0 で出し、取り消しから差分が描かれるまでを `CANCEL_MS` に出す（内訳の `CANCEL_WAIT_MS` に、古い計算が止まるまでの待ちが入る） |
//! | `SNIPDIFF_E2E=chrome` | 読み込みの後に、両側を名前のないペーストボードから置き換え（左は CRLF）、入力ペインの上のバー・ステータスバー・ツールバーの部品を、クリックと同じくアクションをレスポンダーチェーンに送って動かす。改行コードの選択と取り消し、空白無視の切り替え、片側のクリアと取り消し、言語の選択（ステータスバーとメニュー）、変換中の表示を、1 手ごとに実行ループを挟んで確かめる。統計は同じ入力と設定で core が数えた値と比べる。手ごとに 1 か 0 を出し（`CHROME_*`）、全部が 1 なら `CHROME_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=commands` | 読み込みの後に、左への貼り付けて置換（CRLF の多い文字列を名前のないペーストボードから）→ 取り消し → やり直し → 左右の入れ替え → 取り消し → クリア → 取り消し → 変換中のままクリアを、1 手ごとに実行ループを挟んで行う。左右の文字列・コピーの改行コード（入力ペインと差分ペイン）・差分に送った入力・変換中の文字の有無が期待どおりかを手ごとに 1 か 0 で出し（`COMMANDS_*`）、全部が 1 なら `COMMANDS_SCENARIO=1` を出して終了する。右の入力は空でないこと |
//! | `SNIPDIFF_E2E=view` | 行番号のガター・変更箇所の移動・表示メニューの文字の大きさと差分パネルの畳み方を確かめる。読み込んだままの状態で、4 枚のペインの本文がガターに隠れていないかを見た後、両側を名前のないペーストボードから置き換える。入力ペインの行番号が 1 行目から行の高さずつ並ぶか、差分ペインの行番号と +/- の印が差分のとおりで、すき間を飛ばして左右の同じ段に並ぶか、Enter の直後（同じ実行ループ）に行数が変わるか、行数の桁でガターが広がるか、広がった後と、幅の違う左右でスクロールを合わせた後に本文がガターに隠れないかを確かめる。変更箇所の移動は、F7・⇧F7・⌥⌘↓・⌥⌘↑ をメインメニューのキーの照合に渡し、移った差分ペイン・カーソルの行・読み上げの文と、表示の外の変更へスクロールしたかを確かめる。⌘+・⇧ なしの + のキー・⌘-・⌘0 で、4 枚のペインの文字と行の高さと行番号の書式が新しい大きさにそろうか、取り消しとやり直しで戻った文字も今の大きさになるかを確かめる。差分パネルの最小化と最大化はメニューの項目を実行し、畳み方・メニューの印・キーボードの入力の移り先・元の高さに戻るかと、最小化の間の F7 で戻るかを確かめる。1 手ごとに実行ループを挟み、差分の計算が終わるのを待って確かめる。手ごとに 1 か 0 を出し（`VIEW_*`）、全部が 1 なら `VIEW_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=fold` | Unified と折りたたみを確かめる。両側を名前のないペーストボードから置き換え（右は 1 行を書き換え、言語は JavaScript）、設定の hideUnchangedRegions を既定値の反映で切り替えて、帯の隠した行の数・表示行の数・行番号を見る。帯のクリック（帯の段の位置を本文の行と同じ計算で求めて渡す）、表示 > すべて展開、編集の後の引き継ぎ、折りたたみ直し、表示 > Unified（左のペインを隠し、行番号を 2 列にする）と Unified での帯のクリック、表示 > Side by Side、折りたたんだ表示での F7 を、1 手ごとに実行ループを挟んで確かめる。手ごとに 1 か 0 を出し（`FOLD_*`）、全部が 1 なら `FOLD_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=overview` | overview ruler（差分パネルの右端の、変更の位置を示す帯）を確かめる。両側を名前のないペーストボードから置き換え（400 行のうち、右は 1 行に文字を足し、1 行を消し、3 行を足す）、帯が差分ペインの右に幅 30 で置かれるか、帯の列と位置が実際のレイアウトの行の位置と合うか、段の数から求めた文書の高さが全体をレイアウトした高さと合うかを見る。帯に合成したマウスのイベントを渡し、つまみの外を押したらつまみの中心がそこに来るようにスクロールするか、つまみのドラッグで同じだけ動くか、下端を押すと末尾に行くか、左のペインが付いてくるか、押している間とポインタが上にある間のつまみの色を見る。続けて表示 > Compact で帯を隠して差分ペインが全体の幅を使うか、切ると戻るか、表示 > Unified の帯の位置を見る。1 手ごとに実行ループを挟む。手ごとに 1 か 0 を出し（`OVERVIEW_*`）、全部が 1 なら `OVERVIEW_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=edit` | 入力ペインの字下げの編集・検索・折り返しを確かめる。左を名前のないペーストボードから置き換え、Enter・Tab・Backspace・⇧Tab のキーをウィンドウに渡して、左の文字列・選択範囲・差分に送った長さを確かめる。続けて「検索…」の項目のキーが ⌘F であることを確かめてから、そのアクションをファーストレスポンダーに送って入力ペインと差分ペインの find bar を出し（透明なウィンドウにはキーウィンドウがないため）、ツールバーの折り返しを押して、長い 1 行目が何段を占めるかを行番号の位置で確かめる。結果を `EDIT_SCENARIO` に出して終了する |
//! | `SNIPDIFF_E2E=unicode` | 不可視・紛らわしい文字の枠を確かめる。左右を名前のないペーストボードから置き換え、4 枚のペインで、枠を描く文字が表示中のテキストの対象の文字と一致するかを、打鍵の直後（次の検出の前）・Unified・設定の変更・多すぎる入力のそれぞれで確かめる。枠の色の画素が対象の文字の上にだけあることも、ビューに描かせて確かめる。結果を `UNICODE_SCENARIO` に出して終了する |
//! | `SNIPDIFF_E2E=controls` | 制御文字の記号を確かめる。左右を名前のないペーストボードから置き換え（C0 制御文字・U+2028・U+202E を含む）、4 枚のペインで、U+2028 の前後の文字が同じ行に載るか、記号の箱の幅（C0 は 1 桁、U+202E は名札の 8 桁、U+2028 は U+FFFD の 1 桁）、記号の背景の画素が記号の上にだけあるかを、設定の renderControlCharacters を切り替えた前後で確かめる。結果を `CONTROLS_SCENARIO` に出して終了する |
//! | `SNIPDIFF_E2E=menus` | SnipDiff・表示・ウィンドウ・ヘルプのメニューを確かめる。左右を名前のないペーストボードから置き換え、⌥⌘1〜⌥⌘3 をメインメニューのキーの照合に渡して入力が移るか（畳んだペインは元の高さに戻してから移るか）、表示 > テーマ とツールバーのポップアップのどちらで選んでも外観・ポップアップ・メニューの印がそろうか、キーボードショートカット一覧がメニューのキーを載せるかを確かめる。ウィンドウ・ヘルプ・サービスのメニューの登録と、テキストビューの右クリックのメニューが日本語になることも見る。結果を `MENUS_SCENARIO` に出して終了する |
//! | `SNIPDIFF_E2E=panel` | 差分パネルのヘッダー・区切りのドラッグの範囲・幅による表示の形の自動切替を確かめる。読み込んだままの状態で、ヘッダーの Unified / Side by Side の切り替えと最小化・最大化のボタンを、クリックと同じくアクションをレスポンダーチェーンに送って動かし、表示の形・左の差分ペイン・ヘッダーの選択と説明・ステータスバー・表示メニューの印、畳み方・ヘッダーが残るか・ボタンの説明を見る。上下の分割のデリゲートに区切りの範囲を問い合わせ、差分パネルの高さが 200 から（中身の高さ − 100）× 0.8 に収まるかを見る。ウィンドウの中身の幅を 880 と 1400 に変え、幅が狭い間は Side by Side を選んでいても Unified で出し、Side by Side を押しても Unified のままかを見る。1 手ごとに実行ループを挟む。手ごとに 1 か 0 を出し（`PANEL_*`）、全部が 1 なら `PANEL_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=compact` | Compact を確かめる。両側を名前のないペーストボードから置き換え（右は 1 行に文字を足し、空行を 1 行足し、左の 1 行を消す）、差分パネルのヘッダーの Compact のチェックボックスをクリックと同じくアクションをレスポンダーチェーンに送って入れる。差分ペインが Compact で描かれるか（行の背景・すき間の斜線・+/- の印を描かず、文字の範囲を Compact の色で、空行を薄い色で塗る）、折りたたむか、ヘッダーとメニューの印、行の差分を計算し直さずに使い回したかを見る。続けて表示 > Unified、Compact のまま右の入力の編集、表示 > Side by Side、表示 > Compact で切る、を 1 手ごとに実行ループを挟んで確かめる。手ごとに 1 か 0 を出し（`COMPACT_*`）、全部が 1 なら `COMPACT_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=compact-on` | 読み込みの後に、Compact をオンにしてから（表示中の差分を使い回す）、Compact の強調が描かれるまでを `COMPACT_ON_MS` に出して終了する。内訳の `COMPACT_ON_CORE_COMPACT_MS` が Compact の文字範囲の計算 |
//! | `SNIPDIFF_E2E=remap` | 差分を計算し直したときに、差分ペインの選択と表示の上端を保つかを確かめる。先頭を表示したまま右の先頭に行を足し、先頭のままで足した行が見えるかを見る。次に右の差分ペインを 100.4 段までスクロールして 1 行を選び、表示より上に行を足す・選んだ行を書き換える・左の上に行を足す（Side by Side）、Unified にして上に行を足す。見えていた行と段の中の位置、選んだ文字列、左右の上端がそろうかを見る |
//! | `SNIPDIFF_E2E=restyle` | 外観や文字の大きさを変えても、ハイライトの解析を送り直さないかを確かめる。左右を名前のないペーストボードから置き換えて言語を JavaScript にし、解析し終えてから、表示 > テーマ（ダーク・ライト・システム）と ⌘+・⌘-・⌘0 を 1 手ごとに実行ループを挟んで行う。手ごとに、外観か文字の大きさが変わったこと、ハイライトのワーカーへの送信が増えていないこと、解析の結果が残っていることを見る。最後に Plain Text にして送り直すことを見る。手ごとに 1 か 0 を出し（`RESTYLE_*`）、全部が 1 なら `RESTYLE_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=settings` | 設定ウィンドウと設定ファイルを確かめる。`SNIPDIFF_E2E_CONFIG_DIR` に設定ファイルの置き場を渡す。起動時に読んだ設定（テーマ・既定値・改行コード）で始まるかを見る（空の置き場なら既定値。設定ファイルを置いた置き場でも回す）。SnipDiff > 設定… で開き、タブと「今すぐ確認」の状態、開いただけでは書かないことを見る。部品を選んだときと同じく値を変えてアクションをレスポンダーチェーンに送り、テーマ・文字の大きさ（36 を選び、⌘- の後の ⌘0 で選んだ大きさに戻るか）・言語・改行コード（Auto で変えないか）・インデント・空白文字の表示・比較の方式・Compact が今のセッションに、自動更新と開発者モードがアプリの設定に反映されるかを見る。待ちの後に設定ファイルを読み直して同じ内容か、表示 > テーマ で変えた値が設定ウィンドウに写るか、esc と ⌘W で閉じるか（メインのウィンドウは ⌘W で閉じない）、変えた直後に終了時の書き出しを呼ぶと書くかを見る。どの手の後も、設定ウィンドウの表示が設定と合うかを見る。手ごとに 1 か 0 を出し（`SETTINGS_*`）、全部が 1 なら `SETTINGS_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=status` | ステータスバーの表示の設定と差分ペインの空白の印を確かめる。両側を名前のないペーストボードから置き換え（単語の間の 1 個のスペース・連続する 2 個・行末の 1 個・行頭のタブ）、文字の大きさ・インデントの方式と幅・空白文字の表示（5 種）のポップアップで、部品を選んだときと同じく値を変えてアクションをレスポンダーチェーンに送る。session の値とポップアップの選択がそろうか（⌘+ で変えた大きさも写るか）、差分ペインがその設定で描くかを、見えている範囲を描かせて空白の印を数えて見る（選択範囲だけのモードでは、選んだ後の描き直しで印が出るかも見る）。設定ボタンで設定ウィンドウが開くか、ここで変えた値が設定に入らないか、ウィンドウを最小の大きさにしたときに部品が重ならないか（統計が長いときは状態の文字の末尾を省くか）を見る。手ごとに 1 か 0 を出し（`STATUS_*`）、全部が 1 なら `STATUS_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=reset` | 設定ウィンドウの「デフォルトに戻す…」と確認のシートを確かめる。`SNIPDIFF_E2E_CONFIG_DIR` に空の置き場を渡す。3 つのタブの項目（テーマ・自動確認・文字の大きさ・Compact・言語・開発者モード）と今の比較の折り返しを既定値から変え、タブごとのボタンのアクションをレスポンダーチェーンに送る。戻すタブの名前を書いた確認のシートが出るか（キャンセルに esc が付くか）、キャンセルで何も変えないか、「デフォルトに戻す」でそのタブの項目だけが既定値になるかを見る。一般はアプリの外観とツールバーのテーマ、デフォルトは今の比較の表示・言語・文字の大きさにも反映するかを見る。待ちの後に設定ファイルを読み直して同じ内容かを見る。手ごとに 1 か 0 を出し（`RESET_*`）、全部が 1 なら `RESET_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_E2E=welcome` | Electron 版から更新した起動の後始末と案内のシートを確かめる。`SNIPDIFF_E2E_CONFIG_DIR` の置き場を Application Support、その下の `Caches` を Caches に見立てる。`SNIPDIFF_WELCOME_EXPECT` で場面（`first`・`second`・`new`・`deferral`）を伝え、場面ごとに、案内のシートが出るか、Sparkle を始めたか、記録（移行したか・後始末を終えた起動の数・案内を閉じたか）、Electron 版の残りが消えて利用者のファイルが残るかを見る。起動を重ねるので `scripts/bench/welcome.sh` で回す。手ごとに 1 か 0 を出し（`WELCOME_*`）、全部が 1 なら `WELCOME_SCENARIO=1` を出して終了する |
//! | `SNIPDIFF_COMPACT=1` | 読み込みの前に Compact にする。読み込みの時間（`DIFF_MS`）が、貼り付けから Compact の強調が描かれるまでになる |
//! | `SNIPDIFF_E2E_UPDATER_DEFERRAL_MS=3000` | 案内のシートの間に Sparkle を遅らせる上限（既定は 5 分）を変える |
//! | `SNIPDIFF_LANGUAGE=javascript` | `highlight` 以外の台本で、読み込みの後に言語を JavaScript にしてから進める |
//! | `SNIPDIFF_APPEARANCE=dark` / `light` | 読み込みの前に、アプリの外観をダークかライトに固定する（システムの設定は変えない） |
//! | `SNIPDIFF_HIGHLIGHT_NEXT` | `highlight` で、全行を解析し終えるたびに右の入力をこのパスの並び（`:` 区切り）の次のファイルに差し替え、差し替えてから左右の全行を解析し終えるまで（差分の計算を含む）を `HL_NEXT_FULL_MS` に出す。同じプロセスで操作を続けた後のメモリを測るために使う |
//! | `SNIPDIFF_HIGHLIGHT_NEXT_BY=paste` | `SNIPDIFF_HIGHLIGHT_NEXT` の差し替えを、`setString:` でなく ⌘A → ⌘V と同じ道（選択してから `readSelectionFromPasteboard:`）で行う。取り消しのために残る元の全文の分もメモリに入る |
//! | `SNIPDIFF_E2E_HIDDEN=1` | ウィンドウを透明にしてクリックを素通りさせ、前面にも出さない。正しさを確かめる台本とピークのメモリの計測を、利用者の画面と操作の邪魔をせずに走らせる。前面にないアプリは遅くなるので、時間の判定には使わない |
//! | `SNIPDIFF_HOLD_MS` | どの台本でも、最後の結果を出してから終了するまで待つ時間（ms）。待つ間に外から footprint とピークを測る（待つときは `HOLDING=1` を出す） |
//!
//! 終点は「その入力を含む世代を差し替え、変わった差分ペインを描き終えた時点」（16 章）。描画は製品と
//! 同じく AppKit に任せ（強制しない）、差分ペインの `drawGlyphsForGlyphRange:atPoint:` で終点を取る。
//!
//! 打鍵の計測は、アプリが前面にあり、ウィンドウが画面に出ている状態で行う（終了時の `APP_ACTIVE=1` と
//! `WINDOW_ONSCREEN=1`）。前面にないアプリは計算も描画も遅くなり、2 万行の打鍵で差分の計算が 3ms から
//! 11ms に延びた。前面にいても、主ディスプレイがフルスクリーンのアプリの操作スペースを表示していると、
//! ウィンドウは別の操作スペースに置かれて画面に出ず、描画用のメモリが乗らない。実行ファイルを端末から
//! 直接起動すると前面に来ないことがあるので、.app に入れて `open` で起動する。キーはウィンドウに直接渡す
//! ので、計測の間に利用者が打った文字は入らない。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadOnly as _;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSAppearance, NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSScreen,
    NSTextInputClient as _, NSView, NSWindow, NSWindowOcclusionState,
};
use objc2_foundation::{
    MainThreadMarker, NSActivityOptions, NSObjectProtocol, NSPoint, NSProcessInfo, NSRange,
    NSString, ns_string,
};
use snipdiff_core::compute::StageTimings;
use snipdiff_core::engine::Generation;
use snipdiff_core::highlight::Language;
use snipdiff_core::session::Command;
use snipdiff_core::text::LineIndex;
use snipdiff_core::view::Side;

use crate::diag::metric;
use crate::ffi;
use crate::ffi::text_view::SnipTextView;
use crate::window::{ApplyReport, WindowController, with_current};

mod access;
mod chrome;
mod commands;
mod compact;
mod controls;
mod edit;
mod fold;
mod gallery;
mod menus;
mod overview;
mod panel;
mod remap;
mod reset;
mod restyle;
mod settings;
mod status;
mod unicode;
mod view;
mod welcome;

/// 読み込んでから打ち始めるまでの待ち（Electron 版の計測は 5 秒待つが、差分の再計算の待ちがないので短くする）。
const SETTLE: Duration = Duration::from_secs(1);
/// 単打の間隔（16 章）。
const KEY_INTERVAL: Duration = Duration::from_millis(500);
/// 連打の 1 文字ごとの間隔。
const BURST_INTERVAL: Duration = Duration::from_millis(20);
/// 単打の回数と、連打の回数・文字数（16 章の 50 打鍵）。
const SINGLE_KEYS: u32 = 40;
const BURSTS: u32 = 2;
const BURST_TEXT: &str = "abcde";
/// 外観を切り替えてから画像を書き出すまでの待ち（描き直しが済むまで）。
const SNAPSHOT_SETTLE: Duration = Duration::from_millis(300);
/// 行ずつのスクロールの 1 回の量（段）と回数。量はマウスのホイールの 1 目盛り（3 行）。
const SCROLL_LINE_ROWS: f64 = 3.0;
const SCROLL_LINE_STEPS: u32 = 300;
/// 1 回のスクロールの後、次を動かすまでの間。120Hz の 1 フレームより長くし、前の描画の後始末を済ませる。
const SCROLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Load,
    Typing,
    Align,
    Snapshot,
    Highlight,
    Crlf,
    Ime,
    Scroll,
    Cancel,
    Commands,
    Chrome,
    View,
    Fold,
    Panel,
    Overview,
    Edit,
    Unicode,
    Controls,
    Menus,
    Compact,
    Remap,
    Restyle,
    Settings,
    Reset,
    Welcome,
    Status,
    /// 手動確認の見た目の項目を、前面の画面で撮るために、画面を 1 つずつ開いて待つ。
    Gallery,
    /// 全面置換などの読み込みの後に Compact をオンにし、強調が描かれるまでを測る。
    CompactOn,
}

impl Scenario {
    /// `SNIPDIFF_E2E` の値の台本。知らない値なら、読み込みを測るだけにする。
    fn named(name: &str) -> Self {
        match name {
            "typing" => Self::Typing,
            "align" => Self::Align,
            "snapshot" => Self::Snapshot,
            "highlight" => Self::Highlight,
            "crlf" => Self::Crlf,
            "ime" => Self::Ime,
            "scroll" => Self::Scroll,
            "cancel" => Self::Cancel,
            "commands" => Self::Commands,
            "chrome" => Self::Chrome,
            "view" => Self::View,
            "fold" => Self::Fold,
            "panel" => Self::Panel,
            "overview" => Self::Overview,
            "edit" => Self::Edit,
            "unicode" => Self::Unicode,
            "controls" => Self::Controls,
            "menus" => Self::Menus,
            "compact" => Self::Compact,
            "compact-on" => Self::CompactOn,
            "remap" => Self::Remap,
            "restyle" => Self::Restyle,
            "settings" => Self::Settings,
            "status" => Self::Status,
            "reset" => Self::Reset,
            "welcome" => Self::Welcome,
            "gallery" => Self::Gallery,
            _ => Self::Load,
        }
    }

    /// 読み込みの差分が描かれた後に始める処理。読み込みだけの台本と、打鍵の台本（読み込みの後も
    /// 打鍵の後も同じく次の打鍵へ進む）は `None`。
    fn start_after_load(self) -> Option<fn()> {
        let start: fn() = match self {
            Self::Load | Self::Typing => return None,
            Self::Align => check_alignment,
            Self::Snapshot => start_snapshot,
            Self::Scroll => || scroll_step(ScrollPhase::Lines(SCROLL_LINE_STEPS)),
            Self::Highlight => start_highlight,
            Self::Crlf => paste_crlf,
            Self::Ime => start_ime,
            Self::Cancel => start_cancel,
            Self::Commands => commands::start,
            Self::Chrome => chrome::start,
            Self::CompactOn => start_compact_on,
            Self::Compact => compact::start,
            Self::Overview => overview::start,
            Self::Edit => edit::start,
            Self::Unicode => unicode::start,
            Self::Controls => controls::start,
            Self::Menus => menus::start,
            Self::Remap => remap::start,
            Self::Restyle => restyle::start,
            Self::Settings => settings::start,
            Self::Status => status::start,
            Self::Reset => reset::start,
            Self::Welcome => welcome::start,
            Self::Gallery => gallery::start,
            Self::Panel => panel::start,
            Self::Fold => fold::start,
            Self::View => view::start,
        };
        Some(start)
    }
}

/// スクロールの台本の段階。
#[derive(Clone, Copy, Debug)]
enum ScrollPhase {
    /// 行ずつ。残りの回数を持つ。
    Lines(u32),
    /// 1 画面ずつ、末尾まで。
    Pages,
}

/// 計っている 1 回のスクロール。
#[derive(Clone, Copy, Debug)]
struct ScrollWait {
    /// スクロールの処理（新しく見えた行のレイアウトと、右の同期）の時間。
    handling: Duration,
    /// その後に起きた描画（テキストビューの `drawRect:`）の時間の和と回数。
    drawing: Duration,
    draws: u32,
}

/// 打鍵の台本の 1 つ分。左の入力の `line` 行目の先頭で `text` を打つ。
#[derive(Clone, Copy, Debug)]
struct Stroke {
    line: u32,
    text: &'static str,
}

/// 差し替えを待っている操作。
#[derive(Clone, Copy, Debug)]
struct Waiting {
    started: Instant,
    /// この長さの入力（左, 右）を送った世代から後を待つ。
    lengths: (usize, usize),
    /// 上の長さの入力を最初に送った世代と、送った時刻。送るまでは `None`。
    target: Option<(Generation, Instant)>,
    kind: WaitingKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WaitingKind {
    Load,
    Key,
    /// `cancel` の台本の取り消し。
    Cancel,
    /// `compact-on` の台本で、Compact をオンにした後の描画。
    CompactOn,
}

/// 差し替えが済み、差分ペインの描画を待っている操作。
#[derive(Clone, Copy, Debug)]
struct Drawing {
    waiting: Waiting,
    core: StageTimings,
    replace: Duration,
    applied: Instant,
    /// まだ描かれていない差分ペイン（左・右の順）。
    pending: [bool; 2],
}

#[derive(Debug)]
struct Driver {
    scenario: Scenario,
    waiting: Option<Waiting>,
    drawing: Option<Drawing>,
    strokes: VecDeque<Stroke>,
    /// 入力ペインの描画を待っている打鍵（打った時刻と、打つ前の左の長さ）。
    echo: Option<(Instant, usize)>,
    keys: Vec<Duration>,
    echoes: Vec<Duration>,
    /// 差分を待たずに、文字が描かれたら次の打鍵へ進む（`SNIPDIFF_TYPING_WAIT=echo`）。
    echo_only: bool,
    /// 打った時点で差分が計算中だった打鍵の数。
    busy_strokes: u32,
    /// スクロールの 1 回ごとの時間（行ずつ、1 画面ずつ）。
    scroll_lines: Vec<Duration>,
    scroll_pages: Vec<Duration>,
    /// 計っている 1 回のスクロール。
    scroll: Option<ScrollWait>,
    /// 動いたのに描画が起きなかったスクロールの数（描画の時間を取れなかった回）。
    scroll_undrawn: u32,
    /// ハイライトの計測（`highlight` の台本）。言語を選ぶまでは `None`。
    highlight: Option<HighlightRun>,
    /// 全行を解析し終えるたびに、右の入力を差し替えるファイル（`SNIPDIFF_HIGHLIGHT_NEXT`）。
    highlight_next: VecDeque<PathBuf>,
    /// 右の入力を ⌘A → ⌘V と同じ道で差し替えるか（`SNIPDIFF_HIGHLIGHT_NEXT_BY=paste`）。
    highlight_next_by_paste: bool,
    /// 読み込みの前（最初の差分の前）の、ステータスバーの統計の表示（`chrome` の台本）。
    stats_before_load: [Option<String>; 3],
    /// App Nap を止める宣言。持っている間だけ効く。
    _activity: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

thread_local! {
    static DRIVER: RefCell<Option<Driver>> = const { RefCell::new(None) };
    /// 自前で描くビューごとの、最後に描いたときの外観がダークだったか（キーはビューのアドレス）。
    static DRAWN_DARK: RefCell<std::collections::HashMap<usize, bool>> = RefCell::new(std::collections::HashMap::new());
}

/// `SNIPDIFF_E2E_HIDDEN` があれば、ウィンドウを透明にしてクリックを素通りさせ、真を返す（呼ぶ側は前面に
/// 出さない）。ウィンドウを表示する前に呼ばれる。
///
/// 正しさを確かめる台本を、利用者の画面と操作の邪魔をせずに走らせるため。ウィンドウは画面に
/// 置いたままなので描画は続き、描画を終点にする台本もそのまま動く。前面にないアプリは計算も描画も
/// 遅くなるので、時間の計測には使わない。
///
/// メモリは前面より小さく出る（2 万行の読み込みのピークで 110 MiB と 255 MiB）。差の大半は、前面で
/// だけ確保されるウィンドウの描画用のメモリ（vmmap の owned unmapped (graphics)。94〜120 MiB）で、
/// このモードでは 0 MiB になる。そのため、ピークの予算はこのモードの値で判定する（設計書 16 章）。
/// アプリが前面に出ると、透明でも描画用のメモリが乗る（2 万行の貼り付けのピークで 215.6 MiB と
/// 99.8 MiB）。そのため、背面のまま起動する（`open -g`）。
///
/// 0 MiB になるのは、ウィンドウが表示中でない操作スペースに置かれたとき（主ディスプレイがフルスクリーンの
/// アプリを表示しているとき）だけである。表示中の操作スペースにあると、透明でも、壁紙より奥の層に
/// 置いても乗る。画面の外に置くと乗らないが、倍率が画面の並びで変わり（等倍の画面の近くでは 1.0）、
/// 表示用のバッファーの量が予算を決めたときとそろわないので、置き場所は変えない。
pub(crate) fn hide_window_if_requested(window: &NSWindow) -> bool {
    if std::env::var_os("SNIPDIFF_E2E_HIDDEN").is_none() {
        return false;
    }
    window.setAlphaValue(0.0);
    window.setIgnoresMouseEvents(true);
    true
}

/// `center()` で置いたウィンドウを、メニューバーのある主ディスプレイの同じ位置（左右の中央で、上端からの
/// 間隔が同じ所）へ移す。
///
/// `center()` は、利用者が今使っているディスプレイ（キーウィンドウのある画面）の中央に置く。利用者が別の
/// ディスプレイで作業していると、倍率や更新の間隔の違う画面で測ることになり、計測のスクリプトはその回を
/// 捨てる（`WINDOW_ON_MAIN_DISPLAY`）。利用者が別の画面にいても前面で測れるように、主ディスプレイにそろえる。
pub(crate) fn move_to_main_display(window: &NSWindow) {
    let mtm = window.mtm();
    let Some(main) = NSScreen::screens(mtm).firstObject() else {
        return;
    };
    let Some(placed) = window.screen().or_else(|| NSScreen::mainScreen(mtm)) else {
        return;
    };
    if placed == main {
        return;
    }
    let (from, to, frame) = (placed.visibleFrame(), main.visibleFrame(), window.frame());
    let top_gap = (from.origin.y + from.size.height) - (frame.origin.y + frame.size.height);
    let x = to.origin.x + (to.size.width - frame.size.width) / 2.0;
    let y = (to.origin.y + to.size.height - top_gap - frame.size.height).max(to.origin.y);
    window.setFrameOrigin(NSPoint::new(x, y));
}

/// 最初のフレームの後に呼ばれる。読み込むデータがなければ何もしない。
pub(crate) fn start(mtm: MainThreadMarker) {
    let (Some(left), Some(right)) = (
        std::env::var_os("SNIPDIFF_BENCH_LEFT"),
        std::env::var_os("SNIPDIFF_BENCH_RIGHT"),
    ) else {
        return;
    };
    // この環境変数の名前は、製品のビルドに台本実行機能が入っていないことの目印にもなる
    // （scripts/verify-migration.sh が実行ファイルにこの文字列がないことを確かめる）。台本の外では使わない。
    let scenario = Scenario::named(&std::env::var("SNIPDIFF_E2E").unwrap_or_default());
    let (left, right) = match (
        std::fs::read_to_string(&left),
        std::fs::read_to_string(&right),
    ) {
        (Ok(left), Ok(right)) => (left, right),
        (Err(error), _) | (_, Err(error)) => {
            crate::diag::log!("計測のデータを読めなかった: {error}");
            terminate(mtm);
            return;
        }
    };
    let lengths = (left.encode_utf16().count(), right.encode_utf16().count());
    // 文字列の変換は起点の前に済ませる（Electron 版の計測で、クリップボードへの書き込みを外したのと同じ）。
    let (left, right) = (NSString::from_str(&left), NSString::from_str(&right));
    // 端末から起動するとアプリが前面に来ないことがあり、背後のアプリは App Nap でタイマーや
    // 起床がまとめられて遅れる。利用者が打鍵するときアプリは前面にあるので、その状態に揃える。
    let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical,
        ns_string!("SnipDiff の計測"),
    );
    // 外観はシステムの設定を変えずに、アプリだけで固定する（ライトとダークの両方を同じ Mac で測るため）。
    match std::env::var("SNIPDIFF_APPEARANCE").as_deref() {
        Ok("dark") => ffi::controls::set_app_appearance(mtm, Some(true)),
        Ok("light") => ffi::controls::set_app_appearance(mtm, Some(false)),
        _ => {}
    }
    // 読み込みの前に Compact にしておくと、読み込みの時間（DIFF_MS）が Compact の強調までの時間になる。
    if std::env::var("SNIPDIFF_COMPACT").as_deref() == Ok("1") {
        with_current(|controller| controller.run_command(Command::SetCompact(true)));
    }
    // 差分は入力が変わったときだけ計算するので、読み込みの前はまだ差分がない。
    let stats_before_load =
        view::read(|controller| controller.status_bar().texts().stats).unwrap_or_default();
    DRIVER.set(Some(Driver {
        scenario,
        waiting: Some(Waiting {
            started: Instant::now(),
            lengths,
            target: None,
            kind: WaitingKind::Load,
        }),
        drawing: None,
        strokes: plan(),
        echo: None,
        keys: Vec::new(),
        echoes: Vec::new(),
        echo_only: std::env::var("SNIPDIFF_TYPING_WAIT").as_deref() == Ok("echo"),
        busy_strokes: 0,
        scroll_lines: Vec::new(),
        scroll_pages: Vec::new(),
        scroll: None,
        scroll_undrawn: 0,
        highlight: None,
        highlight_next: std::env::var_os("SNIPDIFF_HIGHLIGHT_NEXT")
            .map_or_else(VecDeque::new, |paths| {
                std::env::split_paths(&paths).collect()
            }),
        highlight_next_by_paste: std::env::var("SNIPDIFF_HIGHLIGHT_NEXT_BY").as_deref()
            == Ok("paste"),
        stats_before_load,
        _activity: activity,
    }));
    with_current(|controller| {
        // 貼り付けボタン（全文の置き換え）と同じく、入力の全文を差し替える。
        controller
            .input_pane(Side::Original)
            .pane
            .view
            .setString(&left);
        controller
            .input_pane(Side::Modified)
            .pane
            .view
            .setString(&right);
    });
}

/// 打鍵の台本。左の入力の 2 行目から、行ごとに行頭で打つ。
fn plan() -> VecDeque<Stroke> {
    let singles = (2..2 + SINGLE_KEYS).map(|line| Stroke { line, text: "Y" });
    let bursts = (2 + SINGLE_KEYS..2 + SINGLE_KEYS + BURSTS).map(|line| Stroke {
        line,
        text: BURST_TEXT,
    });
    singles.chain(bursts).collect()
}

/// 入力をワーカーに送った直後に呼ばれる。待っている長さの入力なら、その世代を覚える。
pub(crate) fn submitted(controller: &WindowController) {
    let lengths = controller.input_lengths();
    let generation = controller.submitted();
    DRIVER.with_borrow_mut(|driver| {
        if let Some(waiting) = driver.as_mut().and_then(|driver| driver.waiting.as_mut())
            && waiting.target.is_none()
            && waiting.lengths == lengths
        {
            waiting.target = Some((generation, Instant::now()));
        }
    });
}

/// VoiceOver に読み上げを頼んだ直後に呼ばれる。台本が読み上げの文を確かめられるように残す。
pub(crate) fn announced(text: &str) {
    view::announced(text);
}

/// ハイライトのワーカーに入力を送った直後に呼ばれる。
pub(crate) fn highlight_submitted() {
    restyle::highlight_submitted();
}

/// 差分ペインが空白の印を `count` 個描いた。
pub(crate) fn whitespace_drawn(side: Side, count: usize) {
    status::whitespace_drawn(side, count);
}

/// 世代を差し替えた直後に呼ばれる。待っている世代なら、差分ペインの描画を待つ。
pub(crate) fn applied(report: &ApplyReport) {
    compact::applied(report);
    let drawing = DRIVER.with_borrow_mut(|driver| {
        let driver = driver.as_mut()?;
        let waiting = driver.waiting.take_if(|waiting| {
            waiting
                .target
                .is_some_and(|(target, _)| report.generation >= target)
        })?;
        // 描かれたことは文字の描画（drawGlyphsForGlyphRange:）で知るので、文字のないペインからは
        // 通知が来ない。空の入力のペインは待たない。
        let (original, modified) = waiting.lengths;
        let pending = [
            report.redrawn[0] && original > 0,
            report.redrawn[1] && modified > 0,
        ];
        let drawing = Drawing {
            waiting,
            core: report.core,
            replace: report.replace,
            applied: Instant::now(),
            pending,
        };
        driver.drawing = Some(drawing);
        Some(drawing)
    });
    // どのペインも変わらなかったら描画は来ないので、ここで終える。
    if let Some(drawing) = drawing
        && drawing.pending == [false; 2]
    {
        DRIVER.with_borrow_mut(|driver| driver.as_mut().map(|driver| driver.drawing.take()));
        finish_measurement(drawing);
    }
}

/// 差分ペインが描かれた直後に呼ばれる。変わったペインを描き終えたら時間を記録する。
pub(crate) fn diff_drawn(side: Side) {
    let slot = match side {
        Side::Original => 0,
        Side::Modified => 1,
    };
    highlight_drawn(slot);
    let finished = DRIVER.with_borrow_mut(|driver| {
        let driver = driver.as_mut()?;
        let drawing = driver.drawing.as_mut()?;
        drawing.pending[slot] = false;
        driver
            .drawing
            .take_if(|drawing| drawing.pending == [false; 2])
    });
    if let Some(drawing) = finished {
        finish_measurement(drawing);
    }
}

fn finish_measurement(drawing: Drawing) {
    let finished = Instant::now();
    let waiting = drawing.waiting;
    let total = finished - waiting.started;
    report_timings(&drawing, finished);
    let scenario = DRIVER.with_borrow_mut(|driver| {
        let driver = driver.as_mut()?;
        if waiting.kind == WaitingKind::Key {
            driver.keys.push(total);
        }
        Some(driver.scenario)
    });
    // 打鍵の後は、次の行頭へ移ってから KEY_INTERVAL 待って打つ（next_stroke）。
    let delay = match waiting.kind {
        WaitingKind::Load | WaitingKind::Cancel | WaitingKind::CompactOn => SETTLE,
        WaitingKind::Key => Duration::ZERO,
    };
    // highlight の台本は、言語を選ぶ時刻を起点にするので自分で選ぶ。
    if waiting.kind == WaitingKind::Load
        && scenario != Some(Scenario::Highlight)
        && std::env::var("SNIPDIFF_LANGUAGE").as_deref() == Ok("javascript")
    {
        with_current(|controller| controller.set_language(Some(Language::JavaScript)));
    }
    match (scenario, waiting.kind) {
        (Some(Scenario::Typing), _) => after(delay, next_stroke),
        (Some(Scenario::Cancel), WaitingKind::Cancel)
        | (Some(Scenario::CompactOn), WaitingKind::CompactOn) => after(delay, finish_cancel),
        (Some(scenario), WaitingKind::Load) => {
            if let Some(start) = scenario.start_after_load() {
                after(SETTLE, start);
            }
        }
        _ => {}
    }
}

/// 操作から描画までの時間と、その内訳を `<接頭辞>_*_MS` に出す。
fn report_timings(drawing: &Drawing, finished: Instant) {
    let Drawing {
        waiting,
        core,
        replace,
        applied,
        ..
    } = *drawing;
    let total = finished - waiting.started;
    let prefix = match waiting.kind {
        WaitingKind::Load => "DIFF",
        WaitingKind::Key => "KEY",
        WaitingKind::Cancel => "CANCEL",
        WaitingKind::CompactOn => "COMPACT_ON",
    };
    metric(&format!("{prefix}_MS"), ms(total));
    // 内訳は時系列の順: 入力から送るまで → 差分の計算 → 結果がメインスレッドで扱われるまでの待ち
    // → 差し替え → 描画。
    if let Some((_, submitted)) = waiting.target {
        metric(
            &format!("{prefix}_SUBMIT_MS"),
            ms(submitted.saturating_duration_since(waiting.started)),
        );
        let apply_started = applied.checked_sub(replace).unwrap_or(applied);
        let wait = apply_started
            .saturating_duration_since(submitted)
            .saturating_sub(core.total());
        metric(&format!("{prefix}_WAIT_MS"), ms(wait));
    }
    metric(&format!("{prefix}_CORE_MS"), ms(core.total()));
    metric(&format!("{prefix}_CORE_INDEX_MS"), ms(core.index));
    metric(&format!("{prefix}_CORE_DIFF_MS"), ms(core.diff));
    metric(&format!("{prefix}_CORE_COMPACT_MS"), ms(core.compact));
    metric(&format!("{prefix}_CORE_PROJECT_MS"), ms(core.project));
    metric(&format!("{prefix}_REPLACE_MS"), ms(replace));
    metric(&format!("{prefix}_DRAW_MS"), ms(finished - applied));
    // 言語を選んだ打鍵は、左右の全行の解析（2 万行で約 3 秒）と重なる間とその後で、CPU の取り合いが
    // 違う。分けて集計できるように、描き終えた時点でまだ解析していたかを打鍵ごとに出す。
    if waiting.kind == WaitingKind::Key
        && std::env::var("SNIPDIFF_LANGUAGE").as_deref() == Ok("javascript")
    {
        let mut parsing = false;
        with_current(|controller| parsing = !controller.highlight_complete());
        metric("KEY_HL_PARSING", f64::from(u8::from(parsing)));
    }
}

/// `cancel` の台本で、差し替えてから取り消すまでの既定の時間。2 万行の全面置換の計算（約 5 秒）の終わり近く。
const CANCEL_AFTER: Duration = Duration::from_millis(4500);

/// 全面置換の計算の途中で次の入力が来たときの遅れの台本（16 章の「新しい入力から古い計算が止まるまで」）。
/// 右の入力を全面置換の文字列に貼り替え、計算の途中で取り消して元に戻す。
fn start_cancel() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let replacement = std::env::var_os("SNIPDIFF_CANCEL_TEXT")
        .ok_or_else(|| "SNIPDIFF_CANCEL_TEXT がない".to_owned())
        .and_then(|path| {
            std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
        });
    let replacement = match replacement {
        Ok(text) => NSString::from_str(&text),
        Err(error) => {
            crate::diag::log!("全面置換の文字列を読めなかった: {error}");
            terminate(mtm);
            return;
        }
    };
    let wait = std::env::var("SNIPDIFF_CANCEL_AFTER_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(CANCEL_AFTER, Duration::from_millis);
    let mut original = None;
    with_current(|controller| {
        let view = &controller.input_pane(Side::Modified).pane.view;
        let before = ffi::appkit::copy_utf16(&view.string());
        let lengths = controller.input_lengths();
        controller.window().makeFirstResponder(Some(view));
        view.setSelectedRange(NSRange::new(0, view.string().length()));
        if ffi::pasteboard::paste_string(view, &replacement) {
            original = Some((before, lengths));
        } else {
            crate::diag::log!("右の入力に貼り付けられなかった");
        }
    });
    let Some((before, lengths)) = original else {
        terminate(mtm);
        return;
    };
    // 貼り付けを 1 回の取り消しの単位に閉じる（⌘V が 1 つのイベントで届くときと同じ）。
    post_event_boundary();
    after(wait, move || undo_replacement(before, lengths));
}

/// 右の入力の貼り替えを取り消し、元の入力の差分が描かれるまでを測り始める。
fn undo_replacement(before: Vec<u16>, lengths: (usize, usize)) {
    with_current(|controller| {
        let busy = controller.diff_in_flight();
        metric("CANCEL_BUSY", f64::from(u8::from(busy)));
    });
    // 取り消しの中で入力が送られるので、待つ操作は取り消しの前に置く。
    DRIVER.with_borrow_mut(|driver| {
        if let Some(driver) = driver.as_mut() {
            driver.waiting = Some(Waiting {
                started: Instant::now(),
                lengths,
                target: None,
                kind: WaitingKind::Cancel,
            });
        }
    });
    let restored = undo_input(Side::Modified) == Some(before);
    report_check("CANCEL_RESTORED", restored);
}

/// 読み込んだ差分を表示した状態で Compact をオンにし、Compact の強調が描かれるまでを測り始める
/// （16 章の「全面置換の後に Compact をオン」）。表示中の差分を使い回すので、時間は Compact の文字範囲・
/// 射影・差し替え・描画の和になる。
fn start_compact_on() {
    with_current(|controller| {
        let lengths = controller.input_lengths();
        // 切り替えの中で計算を頼むので、待つ操作は切り替えの前に置く。
        DRIVER.with_borrow_mut(|driver| {
            if let Some(driver) = driver.as_mut() {
                driver.waiting = Some(Waiting {
                    started: Instant::now(),
                    lengths,
                    target: None,
                    kind: WaitingKind::CompactOn,
                });
            }
        });
        controller.run_command(Command::SetCompact(true));
    });
}

/// 取り消した後（`compact-on` では Compact をオンにした後）の差分が描かれたら、計測の条件を出して終える。
fn finish_cancel() {
    if let Some(mtm) = MainThreadMarker::new() {
        report_conditions(mtm);
        terminate(mtm);
    }
}

/// 計測の条件を出す。アプリが前面にあるか（`APP_ACTIVE`）、ウィンドウが今の操作スペースに出ていて
/// 隠れていないか（`WINDOW_ONSCREEN`）、メニューバーのある主ディスプレイに出ているか
/// （`WINDOW_ON_MAIN_DISPLAY`）。どれかが 0 の回は、計測のスクリプトが捨てて測り直す。
///
/// 倍率の違うディスプレイに出ると、描画用のメモリ（画素の数に比例）と描画の時間が変わるので、
/// 主ディスプレイの値だけを比べる。ウィンドウの倍率（`WINDOW_SCALE`）も記録に残す。
fn report_conditions(mtm: MainThreadMarker) {
    report_check(
        "APP_ACTIVE",
        NSApplication::sharedApplication(mtm).isActive(),
    );
    with_current(|controller| {
        let window = controller.window();
        let on_screen = window.isOnActiveSpace()
            && window
                .occlusionState()
                .contains(NSWindowOcclusionState::Visible);
        report_check("WINDOW_ONSCREEN", on_screen);
        // screens の先頭が、メニューバーのある主ディスプレイ（mainScreen はキーウィンドウのある画面）。
        let on_main_display = window
            .screen()
            .zip(NSScreen::screens(mtm).firstObject())
            .is_some_and(|(screen, main)| screen == main);
        report_check("WINDOW_ON_MAIN_DISPLAY", on_main_display);
        metric("WINDOW_SCALE", window.backingScaleFactor());
    });
}

/// `ime` の台本で、変換中に置く文字（1 回ごとに伸ばす）と、確定する文字。
const IME_MARKED: [&str; 3] = ["に", "にほ", "にほん"];
const IME_COMMITTED: &str = "日本";

/// 変換中の文字を差分に送らず、確定した文字をその場で 1 回だけ送るかの台本（6 章の 1）。
/// 左の入力の末尾で、インプットメソッドと同じ道で変換中の文字を 3 回伸ばしてから確定する。
fn start_ime() {
    let mut start = None;
    with_current(|controller| {
        let view = &controller.input_pane(Side::Original).pane.view;
        let length = view.string().length();
        controller.window().makeFirstResponder(Some(view));
        view.setSelectedRange(NSRange::new(length, 0));
        start = Some((length, controller.submitted()));
    });
    if let Some((length, submitted)) = start {
        mark_ime(0, length, submitted);
    }
}

/// 変換中の文字を `IME_MARKED[step]` にし、実行ループを挟んで次へ進む。置き終えたら確定する。
fn mark_ime(step: usize, length: usize, submitted: Generation) {
    let Some(text) = IME_MARKED.get(step) else {
        commit_ime(length, submitted);
        return;
    };
    with_current(|controller| {
        ffi::ime::set_marked_text(&controller.input_pane(Side::Original).pane.view, text);
    });
    after(SETTLE, move || mark_ime(step + 1, length, submitted));
}

/// 変換中は何も送っていないことを確かめてから確定し、確定の直後と次の実行ループの後に送った数を確かめる。
fn commit_ime(length: usize, submitted: Generation) {
    let expected = length + IME_COMMITTED.encode_utf16().count();
    let next = Generation(submitted.0 + 1);
    let mut checks = None;
    with_current(|controller| {
        let view = &controller.input_pane(Side::Original).pane.view;
        let held = view.hasMarkedText()
            && controller.submitted() == submitted
            && controller.input_lengths().0 == length;
        ffi::ime::commit_text(view, IME_COMMITTED);
        // 次の実行ループを待たず、確定の操作の中で送っているか。
        let at_once = !view.hasMarkedText()
            && controller.submitted() == next
            && controller.input_lengths().0 == expected;
        checks = Some((held, at_once));
    });
    let Some((held, at_once)) = checks else {
        return;
    };
    report_check("IME_MARKED_HELD", held);
    report_check("IME_COMMIT_AT_ONCE", at_once);
    after(SETTLE, move || {
        // 次の実行ループの flushEdits: で同じ入力を送り直していないか。
        let mut once = false;
        with_current(|controller| once = controller.submitted() == next);
        report_check("IME_COMMIT_ONCE", once);
        metric("IME_SCENARIO", f64::from(u8::from(held && at_once && once)));
        if let Some(mtm) = MainThreadMarker::new() {
            terminate(mtm);
        }
    });
}

/// `crlf` の台本で貼り付ける文字列。入力ペインでは LF に直る。
const CRLF_PASTE: &str = "貼り付け 1\r\n貼り付け 2\r\n";

/// CRLF の貼り付けの取り消しの台本（17 章の段階 1 の完了条件、6 章の 7）。左の入力の末尾に貼り付け、
/// 1 文字打ってから ⌘Z を 2 回する。1 回目は打った文字だけが、2 回目は貼り付けた全体が戻れば合格。
fn paste_crlf() {
    let mut texts = None;
    with_current(|controller| {
        let view = &controller.input_pane(Side::Original).pane.view;
        let before = ffi::appkit::copy_utf16(&view.string());
        controller.window().makeFirstResponder(Some(view));
        view.setSelectedRange(NSRange::new(before.len(), 0));
        let pasted = ffi::pasteboard::paste_string(view, &NSString::from_str(CRLF_PASTE));
        post_event_boundary();
        let after_paste = ffi::appkit::copy_utf16(&view.string());
        let expected: Vec<u16> = before
            .iter()
            .copied()
            .chain(CRLF_PASTE.replace("\r\n", "\n").encode_utf16())
            .collect();
        report_check("CRLF_PASTED", pasted && after_paste == expected);
        texts = Some((before, expected));
    });
    let Some((before, pasted)) = texts else {
        return;
    };
    after(SETTLE, move || {
        with_current(|controller| send_key(controller.window(), 'a'));
        post_event_boundary();
        after(SETTLE, move || undo_twice(before, pasted));
    });
}

/// 打った文字が入ったかを確かめてから、⌘Z を 1 回ずつ、実行ループを挟んで 2 回する。
fn undo_twice(before: Vec<u16>, pasted: Vec<u16>) {
    // 打った文字が入っていないと、1 回目の取り消しで貼り付けが戻り、2 回目の確かめが偶然通る。
    let typed_text: Vec<u16> = pasted.iter().copied().chain("a".encode_utf16()).collect();
    let mut current = None;
    with_current(|controller| {
        let view = &controller.input_pane(Side::Original).pane.view;
        current = Some(ffi::appkit::copy_utf16(&view.string()));
    });
    let typed = current == Some(typed_text);
    report_check("CRLF_TYPED", typed);
    let typing = undo_input(Side::Original) == Some(pasted);
    report_check("CRLF_UNDO_TYPING", typing);
    after(SETTLE, move || {
        let paste = undo_input(Side::Original) == Some(before);
        report_check("CRLF_UNDO_PASTE", paste);
        metric(
            "CRLF_SCENARIO",
            f64::from(u8::from(typed && typing && paste)),
        );
        if let Some(mtm) = MainThreadMarker::new() {
            terminate(mtm);
        }
    });
}

/// `side` の入力で ⌘Z と同じ取り消しを 1 回して、その後の文字列を返す。
///
/// ⌘Z はメニューから undo: をファーストレスポンダーへ送り、ウィンドウの取り消しの管理に届く。
/// 計測のアプリは前面にないことがあり、キーウィンドウがないとメニューの送り先が決まらないので、
/// 入力のテキストビューの取り消しの管理（ウィンドウのものと同じ）を直接呼ぶ。
fn undo_input(side: Side) -> Option<Vec<u16>> {
    let mut text = None;
    with_current(|controller| {
        let view = &controller.input_pane(side).pane.view;
        if let Some(undo) = view.undoManager() {
            undo.undo();
        }
        text = Some(ffi::appkit::copy_utf16(&view.string()));
    });
    text
}

/// アプリのイベントの列に空のイベントを入れ、AppKit がイベントを 1 つ処理し終える区切りを作る。
///
/// 取り消しの管理（groupsByEvent）は最初の登録で最上位のグループを開き、AppKit がイベントを処理し
/// 終えたときに閉じる。台本の手順はイベントでなく GCD のブロックで進み、キーもウィンドウに直接
/// 渡すので、そのままでは閉じる時点が来ない（貼り付けの 1 秒後もグループの深さが 1 のままで、
/// 貼り付けと打鍵が 1 回の取り消しで戻った）。台本の側でグループを閉じると、取り消しの管理の中の
/// 状態と食い違って次の登録で例外になったので、AppKit 自身にイベントを処理させて閉じさせる。
/// ⌘V と打鍵が別のイベントで届くときと同じ区切りになる。
fn post_event_boundary() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::ApplicationDefined,
        NSPoint::ZERO,
        NSEventModifierFlags::empty(),
        0.0,
        0,
        None,
        0,
        0,
        0,
    );
    match event {
        Some(event) => NSApplication::sharedApplication(mtm).postEvent_atStart(&event, false),
        None => crate::diag::log!("区切りのイベントを作れなかった"),
    }
}

/// 確かめた結果を 1 か 0 で出す。
fn report_check(name: &str, passed: bool) {
    metric(name, f64::from(u8::from(passed)));
}

/// 読み込みの前（最初の差分の前）の、ステータスバーの統計の表示。台本が始まっていなければ `None`。
pub(super) fn stats_before_load() -> Option<[Option<String>; 3]> {
    DRIVER.with_borrow(|driver| {
        driver
            .as_ref()
            .map(|driver| driver.stats_before_load.clone())
    })
}

/// 自前で描くビュー（テキストビュー・行番号のルーラー・概観）が描かれた直後に、描いたときの外観を
/// 記録する。テーマを切り替えた後に、どのビューも新しい外観で描き直されたかを台本で確かめるため。
pub(crate) fn record_drawing_appearance(view: &NSView) {
    let dark = ffi::color::is_dark(&NSAppearance::currentDrawingAppearance());
    DRAWN_DARK.with_borrow_mut(|drawn| drawn.insert(std::ptr::from_ref(view).addr(), dark));
}

/// `view` を最後に描いたときの外観がダークだったか。まだ描いていなければ `None`。
pub(crate) fn drawn_dark(view: &NSView) -> Option<bool> {
    DRAWN_DARK.with_borrow(|drawn| drawn.get(&std::ptr::from_ref(view).addr()).copied())
}

/// テキストビュー（入力と差分のどちらも）が描かれた直後に呼ばれる。`drawing` はその `drawRect:` の時間。
///
/// スクロールを計っている間は、描画の時間を足す。打鍵の文字が入力に入っていれば、描画までの時間を記録する。
pub(crate) fn view_drawn(view: &SnipTextView, drawing: Duration) {
    DRIVER.with_borrow_mut(|driver| {
        if let Some(wait) = driver.as_mut().and_then(|driver| driver.scroll.as_mut()) {
            wait.drawing += drawing;
            wait.draws += 1;
        }
    });
    let Some((started, before)) = DRIVER.with_borrow(|driver| driver.as_ref()?.echo) else {
        return;
    };
    // キャレットの点滅などの描画を数えないよう、打鍵の文字が入ってからの描画だけを数える。
    if view.string().length() <= before {
        return;
    }
    let echo = started.elapsed();
    metric("ECHO_MS", ms(echo));
    let echo_only = DRIVER.with_borrow_mut(|driver| {
        let driver = driver.as_mut()?;
        driver.echo = None;
        driver.echoes.push(echo);
        Some(driver.echo_only)
    });
    if echo_only == Some(true) {
        after(Duration::ZERO, next_stroke);
    }
}

/// 次の打鍵へ進む。台本が終わったら集計を出して終了する。
fn next_stroke() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(stroke) = DRIVER.with_borrow_mut(|driver| driver.as_mut()?.strokes.pop_front()) else {
        finish(mtm);
        return;
    };
    with_current(|controller| {
        let view = &controller.input_pane(Side::Original).pane.view;
        let units = ffi::appkit::copy_utf16(&view.string());
        let offset = LineIndex::new(&units).line_start(stroke.line);
        controller.window().makeFirstResponder(Some(view));
        view.setSelectedRange(NSRange::new(offset, 0));
    });
    // 行頭へ移ってから打つまで待つ（Electron 版の計測と同じ 500ms）。
    after(KEY_INTERVAL, move || type_stroke(stroke.text));
}

/// 文字列を 1 文字ずつ打つ。連打は最後の 1 文字を打った時刻から測る。
fn type_stroke(text: &'static str) {
    let mut chars = text.chars();
    let Some(character) = chars.next() else {
        return;
    };
    let rest = chars.as_str();
    with_current(|controller| {
        if rest.is_empty() {
            let (left, right) = controller.input_lengths();
            let busy = controller.diff_in_flight();
            let now = Instant::now();
            DRIVER.with_borrow_mut(|driver| {
                if let Some(driver) = driver.as_mut() {
                    driver.echo = Some((now, left));
                    driver.busy_strokes += u32::from(busy);
                    if !driver.echo_only {
                        driver.waiting = Some(Waiting {
                            started: now,
                            lengths: (left + character.len_utf16(), right),
                            target: None,
                            kind: WaitingKind::Key,
                        });
                    }
                }
            });
        }
        send_key(controller.window(), character);
    });
    if !rest.is_empty() {
        after(BURST_INTERVAL, move || type_stroke(rest));
    }
}

/// キーを押して離すイベントを、計測するウィンドウに直接渡す。
///
/// アプリのイベントキューに入れると、キーウィンドウにしか届かない。端末から起動した計測ではアプリが
/// 前面に来ないことがあり、前面に出すと利用者の操作からフォーカスを奪うので、ウィンドウに渡す。
/// ウィンドウから先（ファーストレスポンダーの keyDown: から文字の挿入まで）は実際の打鍵と同じ経路を通る。
fn send_key(window: &NSWindow, character: char) {
    let text = NSString::from_str(character.encode_utf8(&mut [0; 4]));
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        match key_event(window, kind, &text, key_code(character)) {
            Some(event) => window.sendEvent(&event),
            None => crate::diag::log!("キーのイベントを作れなかった: {character:?}"),
        }
    }
}

fn key_event(
    window: &NSWindow,
    kind: NSEventType,
    text: &NSString,
    code: u16,
) -> Option<Retained<NSEvent>> {
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        kind,
        NSPoint::ZERO,
        NSEventModifierFlags::empty(),
        0.0,
        window.windowNumber(),
        None,
        text,
        text,
        false,
        code,
    )
}

/// US 配列のキーコード（台本で打つ文字だけ）。
const fn key_code(character: char) -> u16 {
    match character {
        'a' => 0,
        'd' => 2,
        'c' => 8,
        'b' => 11,
        'e' => 14,
        _ => 16, // Y
    }
}

/// 差分ビューの末尾へ飛び、左右の同じ段の y の差を出して終了する（17 章の段階 1 の完了条件）。
fn check_alignment() {
    with_current(WindowController::scroll_diff_to_end);
    // MainThreadMarker は Send でないので、予約した処理の中で取り直す。
    after(SETTLE, || {
        with_current(|controller| match controller.alignment_error() {
            Some(error) => metric("ALIGN_DY", error),
            None => crate::diag::log!("左右の段の位置を求められなかった"),
        });
        if let Some(mtm) = MainThreadMarker::new() {
            // 貼り付けの時間もこの台本で測るので、計測の条件を出す。
            report_conditions(mtm);
            terminate(mtm);
        }
    });
}

/// 差分ペインを 1 回スクロールして描き終えるまでを測り、次の 1 回を予約する。
fn scroll_step(phase: ScrollPhase) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let mut rows = SCROLL_LINE_ROWS;
    if matches!(phase, ScrollPhase::Pages) {
        with_current(|controller| rows = controller.diff_visible_rows().unwrap_or(0.0));
    }
    let mut moved = false;
    let started = Instant::now();
    with_current(|controller| moved = controller.scroll_diff_by_rows(rows));
    let handling = started.elapsed();
    if !moved {
        match phase {
            ScrollPhase::Lines(_) => start_page_scroll(),
            ScrollPhase::Pages => finish_scroll(mtm),
        }
        return;
    }
    // 描画はこの処理の後、ランループの表示の段階で起きる。間を置いてから、その間の描画の時間を足す。
    DRIVER.with_borrow_mut(|driver| {
        if let Some(driver) = driver.as_mut() {
            driver.scroll = Some(ScrollWait {
                handling,
                drawing: Duration::ZERO,
                draws: 0,
            });
        }
    });
    after(SCROLL_INTERVAL, move || finish_scroll_step(phase));
}

/// 1 回のスクロールの時間（スクロールの処理と、それで起きた描画の和）を記録し、次へ進む。
fn finish_scroll_step(phase: ScrollPhase) {
    DRIVER.with_borrow_mut(|driver| {
        let Some(driver) = driver.as_mut() else {
            return;
        };
        let Some(wait) = driver.scroll.take() else {
            return;
        };
        if wait.draws == 0 {
            driver.scroll_undrawn += 1;
            return;
        }
        let total = wait.handling + wait.drawing;
        match phase {
            ScrollPhase::Lines(_) => driver.scroll_lines.push(total),
            ScrollPhase::Pages => driver.scroll_pages.push(total),
        }
    });
    match phase {
        ScrollPhase::Lines(left) if left > 1 => scroll_step(ScrollPhase::Lines(left - 1)),
        ScrollPhase::Lines(_) => start_page_scroll(),
        ScrollPhase::Pages => scroll_step(ScrollPhase::Pages),
    }
}

/// 先頭へ戻してから、1 画面ずつ末尾まで動かす。戻したときの描画は測らない。
fn start_page_scroll() {
    with_current(|controller| {
        controller.scroll_diff_by_rows(f64::MIN);
    });
    after(SETTLE, || scroll_step(ScrollPhase::Pages));
}

fn finish_scroll(mtm: MainThreadMarker) {
    report_conditions(mtm);
    DRIVER.with_borrow_mut(|driver| {
        if let Some(driver) = driver.as_mut() {
            report_percentiles("SCROLL_LINE", &mut driver.scroll_lines);
            report_percentiles("SCROLL_PAGE", &mut driver.scroll_pages);
            metric("SCROLL_UNDRAWN_COUNT", f64::from(driver.scroll_undrawn));
        }
    });
    terminate(mtm);
}

/// ハイライトの計測の途中経過。
#[derive(Clone, Copy, Debug)]
struct HighlightRun {
    /// 言語を選んでから何回、右の入力を差し替えたか（`SNIPDIFF_HIGHLIGHT_NEXT`）。
    step: u32,
    /// 言語を選んだか、右の入力を差し替えた時刻。
    started: Instant,
    /// 左右の最初の結果（表示範囲を先に塗ったもの）を受け取ったか。
    received: [bool; 2],
    /// 最初の結果を受け取った後に、差分ペインを描いたか。
    drawn: [bool; 2],
    visible: Option<Duration>,
    full: Option<Duration>,
    /// 結果を受け取ったときのメインスレッドの処理の最長と、受け取った数。
    main_max: Duration,
    results: u32,
}

/// 言語を選ぶ。末尾で測るときは、先に入力と差分ペインを末尾までスクロールしておく。
fn start_highlight() {
    if std::env::var("SNIPDIFF_HIGHLIGHT_AT").as_deref() == Ok("end") {
        with_current(|controller| {
            controller.scroll_diff_to_end();
            controller.scroll_inputs_to_end();
        });
        // スクロールの後の描画とレイアウトが済んでから選ぶ。
        after(SETTLE, select_language);
    } else {
        select_language();
    }
}

fn select_language() {
    DRIVER.with_borrow_mut(|driver| {
        if let Some(driver) = driver.as_mut() {
            driver.highlight = Some(HighlightRun::new(0));
        }
    });
    with_current(|controller| controller.set_language(Some(Language::JavaScript)));
}

impl HighlightRun {
    fn new(step: u32) -> Self {
        Self {
            step,
            started: Instant::now(),
            received: [false; 2],
            drawn: [false; 2],
            visible: None,
            full: None,
            main_max: Duration::ZERO,
            results: 0,
        }
    }
}

/// ハイライトの結果を受け取って色を当てた直後に呼ばれる。`handling` はその処理にかかった時間。
pub(crate) fn highlighted(controller: &WindowController, side: Side, handling: Duration) {
    let complete = controller.highlight_complete();
    let slot = match side {
        Side::Original => 0,
        Side::Modified => 1,
    };
    let finished = DRIVER.with_borrow_mut(|driver| {
        let run = driver.as_mut()?.highlight.as_mut()?;
        run.results += 1;
        run.main_max = run.main_max.max(handling);
        run.received[slot] = true;
        if complete && run.full.is_none() {
            run.full = Some(run.started.elapsed());
        }
        Some(*run)
    });
    if let Some(run) = finished {
        finish_highlight_if_done(run);
    }
}

/// 差分ペインが描かれた。左右の最初の結果を受け取った後なら、表示範囲に色が付いて描かれたとみなす。
fn highlight_drawn(slot: usize) {
    let finished = DRIVER.with_borrow_mut(|driver| {
        let run = driver.as_mut()?.highlight.as_mut()?;
        // 表示範囲の色を測るのは、言語を選んだ回だけ。
        if run.step > 0 || run.visible.is_some() || run.received != [true; 2] {
            return None;
        }
        run.drawn[slot] = true;
        if run.drawn == [true; 2] {
            run.visible = Some(run.started.elapsed());
        }
        Some(*run)
    });
    if let Some(run) = finished {
        finish_highlight_if_done(run);
    }
}

/// 測り終えたら結果を出し、差し替えるファイルが残っていれば右の入力を差し替えて続け、なければ終了する。
/// 言語を選んだ回は表示範囲と全行の両方、差し替えた回は全行だけを測る。
fn finish_highlight_if_done(run: HighlightRun) {
    let Some(full) = run.full else {
        return;
    };
    if run.step == 0 {
        let Some(visible) = run.visible else {
            return;
        };
        metric("HL_VISIBLE_MS", ms(visible));
        metric("HL_FULL_MS", ms(full));
    } else {
        metric("HL_NEXT_FULL_MS", ms(full));
    }
    metric("HL_MAIN_MAX_MS", ms(run.main_max));
    metric("HL_RESULTS", f64::from(run.results));
    let next = DRIVER.with_borrow_mut(|driver| {
        let driver = driver.as_mut()?;
        driver.highlight = None;
        driver.highlight_next.pop_front()
    });
    if let Some(path) = next {
        replace_right_input(&path, run.step + 1);
        return;
    }
    if let Some(mtm) = MainThreadMarker::new() {
        finish(mtm);
    }
}

/// 右の入力を `path` の中身に差し替え、差し替えてから全行を解析し終えるまでを測り始める。
fn replace_right_input(path: &Path, step: u32) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            crate::diag::log!("差し替えるファイルを読めなかった: {error}");
            if let Some(mtm) = MainThreadMarker::new() {
                terminate(mtm);
            }
            return;
        }
    };
    // 文字列の変換は起点の前に済ませる（読み込みの計測と同じ）。
    let text = NSString::from_str(&text);
    let by_paste = DRIVER.with_borrow_mut(|driver| {
        driver.as_mut().is_some_and(|driver| {
            driver.highlight = Some(HighlightRun::new(step));
            driver.highlight_next_by_paste
        })
    });
    with_current(|controller| {
        let view = &controller.input_pane(Side::Modified).pane.view;
        if by_paste {
            // 利用者が全文を貼り替えるときと同じ道。取り消しのために元の全文が残るので、その分もメモリに入る。
            controller.window().makeFirstResponder(Some(view));
            view.setSelectedRange(NSRange::new(0, view.string().length()));
            if !ffi::pasteboard::paste_string(view, &text) {
                crate::diag::log!("右の入力に貼り付けられなかった");
            }
        } else {
            view.setString(&text);
        }
    });
    if by_paste {
        post_event_boundary();
    }
}

/// 画像を撮る。差し替えのファイルがあれば、先に右の入力を差し替え、差分の更新が済んでから撮る。
/// 左のテキストは変わらずにすき間だけが変わる場合（片側だけを編集したとき）を確かめるため。
fn start_snapshot() {
    let Some(path) = std::env::var_os("SNIPDIFF_SNAPSHOT_NEXT") else {
        snapshot_at_position();
        return;
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let text = NSString::from_str(&text);
            with_current(|controller| {
                controller
                    .input_pane(Side::Modified)
                    .pane
                    .view
                    .setString(&text);
            });
            after(SETTLE, snapshot_at_position);
        }
        Err(error) => {
            crate::diag::log!("差し替えるファイルを読めなかった: {error}");
            if let Some(mtm) = MainThreadMarker::new() {
                terminate(mtm);
            }
        }
    }
}

/// 末尾を撮るときは、先に入力と差分ペインを末尾までスクロールしておく。
fn snapshot_at_position() {
    if std::env::var("SNIPDIFF_SNAPSHOT_AT").as_deref() == Ok("end") {
        with_current(|controller| {
            controller.scroll_diff_to_end();
            controller.scroll_inputs_to_end();
        });
        // スクロールの後の描画とレイアウトが済んでから撮る。
        after(SETTLE, || take_snapshot(false));
    } else {
        take_snapshot(false);
    }
}

/// 外観を切り替え、描き直しを待ってからウィンドウの中身を PNG に書き出す。ライトの次にダークを撮って終了する。
fn take_snapshot(dark: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    ffi::controls::set_app_appearance(mtm, Some(dark));
    after(SNAPSHOT_SETTLE, move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        write_snapshot(if dark { "dark" } else { "light" });
        if dark {
            terminate(mtm);
        } else {
            take_snapshot(true);
        }
    });
}

/// 外観をライトとダークに切り替えて `snapshot-<name>-light.png`・`snapshot-<name>-dark.png` を書き出し、
/// 外観をシステムの設定に戻してから `then` を呼ぶ。外観を決めずに撮ると、バーの背景がシステムの外観と
/// 合わずに写ることがあるので、どちらも明示してから撮る。
fn write_snapshots_in_both_appearances(name: &'static str, then: impl FnOnce() + Send + 'static) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    ffi::controls::set_app_appearance(mtm, Some(false));
    after(SNAPSHOT_SETTLE, move || {
        write_snapshot(&format!("{name}-light"));
        if let Some(mtm) = MainThreadMarker::new() {
            ffi::controls::set_app_appearance(mtm, Some(true));
        }
        after(SNAPSHOT_SETTLE, move || {
            write_snapshot(&format!("{name}-dark"));
            if let Some(mtm) = MainThreadMarker::new() {
                ffi::controls::set_app_appearance(mtm, None);
            }
            after(SNAPSHOT_SETTLE, then);
        });
    });
}

fn write_snapshot(name: &str) {
    let Some(dir) = std::env::var_os("SNIPDIFF_SNAPSHOT_DIR") else {
        crate::diag::log!("SNIPDIFF_SNAPSHOT_DIR がないので書き出さない");
        return;
    };
    with_current(|controller| {
        let Some(content) = controller.window().contentView() else {
            return;
        };
        // 中身のビューと、タイトルバーとツールバーを含むウィンドウ全体（中身のビューの親）の 2 枚。
        // 比べるのは中身の 1 枚で、全体はツールバーの見た目を目で確かめるためのもの。
        let frame = ffi::snapshot::frame_view(&content);
        // ガターの幅が変わった後の配置が、撮る時点で本文に反映されているか。
        let tiled = view::expect_tiled(controller);
        if let Err(reason) = &tiled {
            crate::diag::log!("SNAPSHOT_TILED: {reason}");
        }
        report_check("SNAPSHOT_TILED", tiled.is_ok());
        let views = [Some((content, "")), frame.map(|frame| (frame, "-window"))];
        for (view, suffix) in views.into_iter().flatten() {
            let path = Path::new(&dir).join(format!("snapshot-{name}{suffix}.png"));
            let written = ffi::snapshot::png_of_view(&view).is_some_and(|png| {
                png.writeToFile_atomically(&NSString::from_str(&path.to_string_lossy()), true)
            });
            if written {
                crate::diag::log!("書き出した: {}", path.display());
            } else {
                crate::diag::log!("書き出せなかった: {}", path.display());
            }
        }
    });
}

/// 打鍵の集計を出して終了する。
fn finish(mtm: MainThreadMarker) {
    // 前面にないアプリは効率コアに回されて遅くなることがあるので、計測の条件として出す。
    report_conditions(mtm);
    DRIVER.with_borrow_mut(|driver| {
        if let Some(driver) = driver.as_mut() {
            report_percentiles("KEY", &mut driver.keys);
            report_percentiles("ECHO", &mut driver.echoes);
            metric("ECHO_BUSY_COUNT", f64::from(driver.busy_strokes));
        }
    });
    terminate(mtm);
}

fn report_percentiles(name: &str, samples: &mut [Duration]) {
    samples.sort_unstable();
    metric(
        &format!("{name}_COUNT"),
        u32::try_from(samples.len()).map_or(f64::NAN, f64::from),
    );
    for (label, percent) in [("P50", 50), ("P95", 95), ("MAX", 100)] {
        if let Some(value) = nearest_rank(samples, percent) {
            metric(&format!("{name}_{label}_MS"), ms(value));
        }
    }
}

/// 最近接順位法の百分位数（`samples` は昇順）。
fn nearest_rank<T: Copy>(samples: &[T], percent: usize) -> Option<T> {
    let rank = (percent * samples.len()).div_ceil(100);
    samples.get(rank.checked_sub(1)?).copied()
}

/// 標準出力に出す単位（ms）にする。
fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn after(delay: Duration, work: impl FnOnce() + Send + 'static) {
    let Ok(when) = DispatchTime::try_from(delay) else {
        return;
    };
    let scheduled = DispatchQueue::main().after(when, move || {
        ffi::guarded("e2e の台本", work);
    });
    if let Err(error) = scheduled {
        crate::diag::log!("台本の次の手順を予約できなかった: {error:?}");
    }
}

/// 台本を終えて終了する。
///
/// `SNIPDIFF_HOLD_MS` があれば、`HOLDING=1` を出してからその時間待って終了する。最後の状態のメモリ
/// （footprint とピーク）を外から測るため。
fn terminate(mtm: MainThreadMarker) {
    let hold = std::env::var("SNIPDIFF_HOLD_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(Duration::ZERO, Duration::from_millis);
    if hold.is_zero() {
        NSApplication::sharedApplication(mtm).terminate(None);
        return;
    }
    metric("HOLDING", 1.0);
    after(hold, || {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 百分位数は最近接順位法で求める() {
        let samples: Vec<u32> = (1..=20).collect();
        assert_eq!(nearest_rank(&samples, 50), Some(10));
        assert_eq!(nearest_rank(&samples, 95), Some(19));
        assert_eq!(nearest_rank::<u32>(&[], 50), None);
    }

    #[test]
    fn 台本は単打_40_回と連打_2_回() {
        let strokes = plan();
        assert_eq!(strokes.len(), 42);
        let typed: usize = strokes
            .iter()
            .map(|stroke| stroke.text.chars().count())
            .sum();
        assert_eq!(typed, 50);
    }
}
