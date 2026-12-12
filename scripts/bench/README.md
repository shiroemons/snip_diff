# 性能計測スクリプト

Rust 移行の候補（現行の Electron 版と、AppKit・GPUI・wry の試作）を、同じ条件で比べるための計測スクリプトです。
計測の考え方と正式な結果は `docs/rust-migration/research/baseline.md` にあります。このディレクトリは、その結果を再現するための道具です。

## 何を測るか

- 起動時間（window_ms）: 起動してから最初のウィンドウ（layer 0）が画面に出るまで。`winwatch` が CGWindowList を見張って測る。
- 試作の内部時間（ready_ms / diff_ms）: 試作が標準出力に出す `READY_MS=` と `DIFF_MS=`。Electron 版では出ないので `-` になる。
- Sparkle の開始（updater_ms）: Rust 版が Sparkle の読み込みと開始を終えた時刻（`UPDATER_MS=`）。最初のフレームの後のメインスレッドで行うので、ready_ms との差の間は入力に応えない。Sparkle のありとなしは、`E2E_SPARKLE=1 scripts/bench/e2e-app.sh` で作った .app で比べる。
- メモリ（footprint）: 起動 10 秒後の phys_footprint の合計（`/usr/bin/footprint`）。本体と子プロセスを合算する。
- CPU: 起動 10 秒後から 40 秒後までの 30 秒間に使った CPU 時間。
- 操作込みの計測（Electron 版）: Playwright で TTI、2 万行の差分表示、1 打鍵ごとの差分の更新、連打、Compact、全面置換を測る。

## ファイル

| パス | 役割 |
|---|---|
| `winwatch.swift` | 子プロセスを起動し、最初のウィンドウが出るまでの時間を出す。ビルドして使う |
| `measure.sh` | 起動時間・footprint・CPU を、ウォームアップ 1 回の後で指定回数計る。`idle` と `loaded` を選べる |
| `measure_idle.sh` | 起動時間・footprint・RSS・CPU を計る（アイドル時のみ） |
| `fp_sum.sh` | 指定した `.app` のプロセス群の footprint の合計を出す。Playwright から呼ぶ |
| `run_all.sh` | 全候補を同じ条件で順に計る。`measure.sh` と Playwright を呼ぶ |
| `gen-data.sh` | 2 万行の入力データ（`data/`）を作り直す |
| `stage1.sh` | 段階 1 の判定の計測。Rust 版と Electron 版を同じ回に交互に測る |
| `scenarios.sh` | 正しさを確かめる台本を、透明なウィンドウのモードで回す。`SCENARIOS` で名前を選べる |
| `welcome.sh` | 台本 `welcome` を、同じ置き場で起動を重ねて 4 つの場面で回す |
| `e2e-app.sh` | 台本のビルドを、製品と同じアイコンの `.app` に包む。`target/e2e/` に作って使い回す |
| `e2e-lib.sh` | 上限の秒数で台本を止める関数と、Electron 版の残りを置く関数。ほかのスクリプトが読み込む |
| `manual-app.sh` | 手動確認に使うビルドを、利用者の設定に触れない置き場で開く |
| `pw/playwright.config.ts` | Playwright の設定。`pw/*.bench.ts` を 1 並列で走らせる |
| `pw/electron.bench.ts` | Electron 版の TTI・差分・編集・Compact の計測（初版） |
| `pw/electron-uptodate.bench.ts` | 同（改訂版）。差分が最新の入力に一致するまでと、全面置換を測る |
| `pw/electron-stage1.bench.ts` | 段階 1 の判定で、Rust 版の台本と同じ操作を測る（入力ペインに文字が出るまで・ハイライト・スクロール・1 万文字の行）。言語と空白の表示を変えるので、ほかと別の `BENCH_USERDATA` で走らせる |
| `pw/electron-common.ts` | Electron 版の起動と入力の手順（`electron-stage1` が使う） |
| `results-*.tsv` | 基準の計測結果（後述） |

## 準備

- macOS と Xcode コマンドラインツール（`swiftc`）が必要です。
- 依存を入れます（`npm ci`）。作業ツリーに `node_modules` がない場合は、依存のあるチェックアウトの `node_modules` を指すシンボリックリンクを作ります。
  `gen-data.sh` は、作業ツリーに `node_modules` がなければメインのチェックアウトの `node_modules` を探します。

winwatch のビルド（生成物なので Git の管理対象外です）:

```sh
swiftc -O scripts/bench/winwatch.swift -o scripts/bench/winwatch
```

## 入力データ

```sh
scripts/bench/gen-data.sh
```

`scripts/bench/data/` に次のファイルを作ります。各ファイルの詳しい作り方は、`gen-data.sh` の冒頭のコメントにあります。

- `left20k.txt`: `Line N: Original content for testing large file handling` を N=1〜20000 で並べたもの（最後の行に改行はない）。
- `right20k.txt`: 同じだが、N が 1, 101, 201, ... の 200 行だけ `Modified` になっている。
- `replaced20k.txt`: `Row N: Replaced text for the full replacement benchmark case` を N=1〜20000 で並べたもの。`left20k.txt` と全行が異なる全面置換で、Electron 版の Playwright の計測と同じ文。
- `real20k.js`: react-dom の `react-dom-client.development.js` の先頭 20000 行。ReactDOM のバージョンで中身が変わるので、別のバージョンでは `REACT_DOM_CLIENT=<ファイルのパス>` で元にするファイルを指定する。
- `real20k-edited.js`: `real20k.js` の 100 行ごとの行末に ` // edited` を足したもの。ハイライトで左の結果を借りられる量を測る。
- `other20k.js`: TypeScript の `typescript.js` の先頭 20000 行。`real20k.js` と共通の行がほとんどないので、全面置換の計測に使う。
- `gaps-left.txt`: `left20k.txt` と同じだが、N を 5 で割った余りが 2 の行は日本語、4 の行は韓国語になっている。
- `gaps-right.txt`: `gaps-left.txt` の日本語の行の前に 2 行、韓国語の行の前に 1 行を足したもの（32000 行）。左の差分ペインで 5 行ごとに 3 段のすき間ができ、その直後に等幅フォントにない文字の行が来る。末尾へ飛んだときの左右の行揃えを確かめる見本で、すき間がまばらだと行揃えの不具合が出ない。
- `long-*.js`（13 種類）: 1 行が 1 万文字（UTF-16）以下の病的な行を 10 行（入れ子の 3 種類は 100 行）並べたもの。ハイライトと描画の最悪の場合を測る。`long-minified.js` は bluebird の `bluebird.min.js` を切ったもので、`BLUEBIRD_MIN=<ファイルのパス>` で元にするファイルを指定できる。計測の結果は `docs/rust-migration/research/long-lines.md` にある。

`loaded` の計測と、mac の計測の台本（`e2e-driver`）がこのデータを使います。Playwright のテストはデータを自分で作ります。

mac の計測の台本は、`e2e-driver` の feature を付けてビルドし、`SNIPDIFF_E2E` で台本を選んで起動します。たとえば、末尾へ飛んだときの左右の行のずれ（`ALIGN_DY`）は次のように測ります。

```sh
cargo build -p snipdiff-mac --features e2e-driver --release
SNIPDIFF_E2E=align \
  SNIPDIFF_BENCH_LEFT=scripts/bench/data/gaps-left.txt \
  SNIPDIFF_BENCH_RIGHT=scripts/bench/data/gaps-right.txt \
  target/release/SnipDiff
```

台本の一覧は `crates/snipdiff-mac/src/e2e.rs` の冒頭にあります。

画面を使わずに正しさだけを確かめるときは、`SNIPDIFF_E2E_HIDDEN=1` を付けます。ウィンドウが透明になり、クリックも素通りし、前面にも出ません。行揃え（`align`）・CRLF（`crlf`）・変換中の入力（`ime`）・貼り付けて置換とクリアと入替（`commands`）・入力ペインの上のバーとステータスバーとツールバー（`chrome`）・行番号のガターと変更箇所の移動と表示メニュー（`view`）・画像（`snapshot`）・設定ウィンドウ（`settings`。`SNIPDIFF_E2E_CONFIG_DIR` に設定ファイルの置き場を渡す）・ステータスバーの表示の設定と空白の印（`status`）・設定の「デフォルトに戻す…」（`reset`）・Electron 版から更新した起動の後始末と案内のシート（`welcome`。`scripts/bench/welcome.sh` で 4 つの場面を回す）の確認に使えます。これらの台本は `scripts/bench/scenarios.sh` でまとめて回せます。前面にないアプリは計算も描画も遅くなるので、時間の値は判定に使いません。メモリは前面より小さく出ます（2 万行の読み込みのピークで 110 MiB と 255 MiB）。差の大半は前面でだけ確保されるウィンドウの描画用のメモリなので、ピークの予算はこのモードの値で判定します（設計書 16 章、`stage1.sh` の `HIDDEN=1`）。

## 計測の実行

Electron 版の `.app` は、基準と同じく未署名の arm64 ビルドで用意します（`electron-builder --mac dir` で作る。出力は `release/mac-arm64/SnipDiff.app`）。

### 1 つの候補を計る

```sh
# アイドル時（起動 10 秒後の footprint を含む。結果は results-<label>.tsv）
scripts/bench/measure_idle.sh <label> <.app のパス> <計測回数> [アプリに渡す引数...]

# idle（何も読み込まない）または loaded（2 万行を SNIPDIFF_BENCH_LEFT / SNIPDIFF_BENCH_RIGHT で渡す）
# 結果は results-<label>-<idle|loaded>.tsv
scripts/bench/measure.sh <label> <.app のパス> <計測回数> <idle|loaded> [アプリに渡す引数...]
```

- 1 回目はウォームアップとして捨て、続く計測回数の分を記録します。
- 子プロセスが WebKit の XPC のように `.app` の外で動く場合は、`EXTRA_PAT` にコマンドラインに含まれる文字列を渡します（wry の試作で使う）。起動前から存在したプロセスは数えません。

```sh
EXTRA_PAT="WebKit.framework/Versions/A/XPCServices" scripts/bench/measure.sh wry <Spike.app のパス> 3 idle
```

### 全候補を順に計る

```sh
ELECTRON_APP=<SnipDiff.app> APPKIT_APP=<Spike.app> GPUI_APP=<Spike.app> WRY_APP=<Spike.app> \
  BENCH_USERDATA=<Electron 版の user-data-dir> RUNS=3 scripts/bench/run_all.sh
```

- `BENCH_USERDATA` は省略できます。省略すると `scripts/bench/ud-electron` を使います（ignore 済み）。
- 計測中はほかのビルドやアプリを起動しないでください。
- 結果ファイルは同じ名前で上書きされます。基準を残したいときは、先に別の場所へ退避してください。

### 段階 1 の判定の計測（Rust 版と Electron 版を同じ回に）

```sh
# 時間と、操作の 10 秒後の footprint（前面。計測中は Mac を操作しない）
ELECTRON_APP=<SnipDiff.app> scripts/bench/stage1.sh <出力ディレクトリ>
# ピークのメモリ（透明なウィンドウ。画面を奪わない）
HIDDEN=1 scripts/bench/stage1.sh <出力ディレクトリ>
```

- 前面のモードは、Rust 版の操作の計測（貼り付け・打鍵・全面置換の計算中の打鍵・全面置換・全面置換の計算中の取り消し・ハイライト・スクロール・CRLF・変換中の入力・1 万文字の行）と、起動・アイドル・読み込み後のメモリを測ります。Electron 版の `measure.sh` と Playwright の計測（`electron-uptodate` と `electron-stage1`）は、1 組目だけ同じ回に測ります（`ELECTRON_ROUNDS`）。Rust 版は 1 組 12 分ほど、Electron 版は 9 分ほどかかり、3 組で 45 分ほどです。
- 前面のモードの間、アプリのウィンドウが前面に出ます。利用者が使うときと同じ条件で測るためです。計測中は Mac を操作しないでください。
- 透明なウィンドウのモード（`HIDDEN=1`）は、Rust 版の台本だけを `SNIPDIFF_E2E_HIDDEN=1` で回し、ピークのメモリを測ります。前面のウィンドウに乗る描画用のメモリ（owned unmapped (graphics)）がほとんどの回で乗らないので、アプリのデータの量に近い値で予算を判定できます（設計書 16 章）。まれに乗った回（26 ケース中 3 ケースで約 118 MiB）は、最後の vmmap で見分けて測り直します。画面を奪わないので、Mac を使いながら回せます。
- ほかのプロセスの CPU 使用率が上がったケースと、アプリが前面から外れたケース（`APP_ACTIVE=0`）は、そのケースだけを最大 3 回まで測り直します（`QUIET`）。各ケースはアプリを起動し直して測るので、組を丸ごと測り直す必要はありません。一部のケースだけを測り直すときは、`ONLY` にケースの名前を空白区切りで渡します。実装の前後を同じ条件で比べるときは、前の版の実行ファイルの写しを `RUST_EXE` で渡します（ビルドせずにそれを使います）。
- 画面をロックすると、アプリは前面に出られません。前面のモードは、ロックに気づくと測り終えたケースだけを集計して止まります。計測の間は、画面をロックしないでください。
- 主ディスプレイには、フルスクリーンでない通常の操作スペースを表示しておいてください。フルスクリーンのアプリを表示していると、アプリが前面にいても、ウィンドウは別の操作スペースに置かれて画面に出ません。描画用のメモリが乗らず、起動の計測もウィンドウを検出できません。台本は `WINDOW_ONSCREEN=0` を出し、スクリプトはそのケースを捨てて測り直します。
- ディスプレイが複数あると、ウィンドウが倍率の違うディスプレイに開くことがあります。描画用のメモリと描画の時間が変わるので、メニューバーのある主ディスプレイの値だけを比べます。台本は `WINDOW_ON_MAIN_DISPLAY` と `WINDOW_SCALE` を出し、主ディスプレイに出なかったケースは、スクリプトが捨てて測り直します。
- 結果は `<出力ディレクトリ>/summary.tsv` にケース・指標ごとの p50・p95 などで出ます。使い方と出力の詳細はスクリプトの冒頭にあります。

### Electron 版の操作込みの計測（Playwright）

リポジトリのルートで実行します。

```sh
BENCH_APP=<SnipDiff.app> BENCH_USERDATA=<user-data-dir> BENCH_RUNS=3 \
  npx playwright test -c scripts/bench/pw/playwright.config.ts
```

- `BENCH_APP` は必須です。`BENCH_USERDATA` は Electron の `--user-data-dir` に渡す場所です。`BENCH_RUNS` は省略時 3 回です。
- 設定の `testMatch` により、`pw/` の `*.bench.ts` がすべて走ります。1 つだけ走らせるときは、ファイル名の一部（`electron-uptodate` など）を引数に足します。
- 結果は `RESULT electron ...` の行として標準出力に出ます。
- 計測の起点と終点（クリップボードへの書き込みを含めるかなど）は、ファイル冒頭のコメントと `baseline.md` の「読み方と注意」を参照してください。

## 基準の TSV

| ファイル | 作ったスクリプト | 列 |
|---|---|---|
| `results-electron-idle.tsv` / `results-appkit-idle.tsv` / `results-gpui-idle.tsv` / `results-wry-idle.tsv` | `measure.sh ... idle` | run, window_ms, ready_ms, diff_ms, procs, footprint_mib_t10, cpu_sec_t10_t40 |
| `results-appkit-loaded.tsv` / `results-gpui-loaded.tsv` / `results-wry-loaded.tsv` | `measure.sh ... loaded` | 同上 |

- 各行は 1 回の計測です。`run` は 1 から始まり、ウォームアップは含みません。
- `footprint_mib_t10` は起動 10 秒後の phys_footprint（MiB）、`cpu_sec_t10_t40` は 10〜40 秒の CPU 時間（秒）です。
- 今の `measure.sh` は、末尾に `updater_ms` の列も書きます。基準の TSV は、この列を足す前に作ったので、この列がありません。
- `baseline.md` の表は、これらの TSV の 3 回の中央値です。`measure_idle.sh` は初期の予備計測に使ったスクリプトで、基準の TSV は残していません。

## 計測した環境

- Apple Silicon（arm64）の Mac
- macOS 27.2（Darwin 27.2.0）
- Electron 版は未署名の arm64 ビルド（HEAD 2026.10.1 から作成）

## 注意

- ps は macOS の一時フォルダーのパスを `/private` を省いて表示することがあるため、スクリプトは `.app` のパスから `/private` の接頭辞を外して照合します。
- `pw/node_modules` は、リポジトリの `node_modules` へのリンクです。Git の管理対象外です。
