# Rust 版のリリースの運用手順

Rust 版のベータと正式版を出し、問題があれば戻すための手順書である。実行するのは、リポジトリの管理者（GitHub の environment `release` の承認者）である。設計の理由は[設計書](design.md)の 12〜14 章にある。

リリースは `.github/workflows/release.yml` で行う。ワークフローは手動で起動し、タグの push では動かない。

起動は 1 つずつ行い、前の実行が終わってから次を起動する。GitHub は、同じ並びで待てる実行を 1 つに限る。待っている間に 3 つ目を起動すると、待っていた 2 つ目が取り消される。

## 入力と出力

ワークフローの入力は次の 3 つである。

| 入力 | 値 | 意味 |
|---|---|---|
| channel | beta | プレリリースを作る。DMG を手で配る |
| channel | stable | 最新のリリースを作る。自動更新で届く |
| target | test | 検証用リポジトリに出して確かめ、最後に消す |
| target | production | 本番のリポジトリに出す。承認が要る |
| version | 空 | 日本時間の今日の年と月から作る |
| version | 例: 2026.12.0 | その版で出す |

- 版番号は、0 埋めなしの CalVer（年.月.その月の連番）である。
- 新しい版は、配信先にあるどの版よりも大きくする。比べる相手には、プレリリース・下書き・タグを含む。
- 守れない版を指定したときは、ビルドの前に止まる。

ベータで作るものは次のとおり。

- プレリリース。資産は DMG・zip・appcast.xml。
- 最新のリリース（今は Electron 版）に足す appcast.xml。ベータを指す。

正式版で作るものは次のとおり。

- 最新のリリース。資産は DMG・zip・latest-mac.yml・appcast.xml。
- Homebrew の cask の更新（shiroemons/homebrew-tap の `Casks/snip-diff.rb`）。

## 初めて本番に出す前の用意

次の 2 つは、管理者が 1 度だけ行う。ワークフローは、environment に承認者がないと本番に出さずに止まる。

### environment を作る

1. リポジトリの Settings > Environments で、New environment を押し、名前を `release` にする。
2. Required reviewers に管理者を足す。1 人で運用するなら、Prevent self-review は外す。
3. Deployment branches and tags で Selected branches and tags を選び、`main` と `feat/rust-migration` を足す。

確かめ方: 次のコマンドが `true` を出す。ワークフローも、本番を出す前に同じことを確かめる。

```sh
gh api repos/shiroemons/snip_diff/environments/release \
  -q '([.protection_rules[] | select(.type == "required_reviewers") | .reviewers[]] | length > 0) and (.deployment_branch_policy != null)'
```

### 本番の Sparkle の鍵を作る

リポジトリのチェックアウトで、次のスクリプトを実行する。1Password の CLI（`op`）と `gh` にサインインしておく。

```sh
scripts/create-sparkle-key.sh
```

スクリプトは次の順に進める。秘密鍵は、画面にもコマンドの引数にも出さない。

1. 1Password に同じ名前の項目がないこと、environment `release` があること、secret が未登録であること、キーチェーンに同じアカウントの鍵がないことを確かめる。どれかが合わなければ、鍵を作らずに止まる。
2. Sparkle の `generate_keys` で、ログインキーチェーンの `snipdiff-production` のアカウントに鍵を作る。キーチェーンへのアクセスを求められたら許可する。
3. 秘密鍵を一時の置き場に書き出し、1Password の「SnipDiff Sparkle 秘密鍵（snipdiff-production）」に控える。控えの値が書き出した鍵と同じことを確かめる。
4. environment `release` の secret `SPARKLE_ED_PRIVATE_KEY` に登録し、一時の置き場を消す。
5. 公開鍵を表示する。この値を `scripts/config.sh` の `SNIPDIFF_SPARKLE_PUBLIC_KEY` に入れ、コミットする。

- 控えは op の既定の保管庫（Private か Personal）に入る。別の保管庫にするときは、`OP_VAULT` に保管庫の名前を渡す。
- 1Password の控えは、キーチェーンをなくしたときの戻し先である。戻し方は、控えのメモ欄に書いてある。
- 秘密鍵をなくしたときや漏れたときは、[Sparkle の鍵を替える](#sparkle-の鍵を替える)の手順で新しい鍵に替える。

確かめ方: `gh secret list --env release -R shiroemons/snip_diff` に `SPARKLE_ED_PRIVATE_KEY` が出る。

- 秘密鍵は environment の secret にだけ置く。リポジトリの secret に置くと、承認を通らずに使える。リポジトリの secret で見えたときは、Rust の CI と test の実行が止まる。
- 公開鍵と秘密鍵の組は、リリースの検査（`scripts/verify-migration.sh --strict`）が、Info.plist の公開鍵で appcast の署名を検証して確かめる。

## ベータを出す

ベータは、移行のブランチから出す。先に test で通し、次に production で出す。

```sh
gh workflow run release.yml --ref feat/rust-migration -f channel=beta -f target=test
gh workflow run release.yml --ref feat/rust-migration -f channel=beta -f target=production
```

production を起動すると、environment `release` の承認を求められる。Actions の実行の画面で Review deployments を押して承認する。

期待する結果は次のとおり。

- `v<版>` のプレリリースができ、最新のリリースは Electron 版のままである。
- 最新のリリースに appcast.xml が足され、`https://github.com/shiroemons/snip_diff/releases/latest/download/appcast.xml` がそのベータを指す。
- 実行の Summary に、足した資産の名前・sha256・日時・目的の表が出る。この表を、この文書の[記録](#記録)に写す。

ベータの利用者には、プレリリースの DMG を渡す。前のベータを入れた利用者は、アプリの更新の確認で新しいベータに上がる。

## 正式版を出す

正式版のうち、最初の 1 つが切り替えのリリースである。移行のブランチを main に入れてから、main で起動する。ワークフローは、main 以外からの本番の正式版を止める。

```sh
gh workflow run release.yml --ref main -f channel=stable -f target=test
gh workflow run release.yml --ref main -f channel=stable -f target=production
```

期待する結果は次のとおり。

- `v<版>` が最新のリリースになり、`latest/download` の latest-mac.yml と appcast.xml がこの版を指す。
- shiroemons/homebrew-tap の cask が、この版と DMG の sha256 に変わる。

切り替えのリリースを出した直後に、次の 2 つを確かめる（設計書 13 章）。

1. 配布中の Electron 版の実機から、Rust 版に更新できる。
2. 本番の appcast と本番の鍵で、Rust 版が次の版に上がれる。次の版は、版番号だけを上げた同じ内容のビルドにし、リリースノートにもそう書く。切り替えから 7 日以内に出す。

## 止める条件と戻し方

次のどれかが起きたら、切り替えのリリースを戻す。

- 1 の確認で、Electron 版から更新できない。
- Rust 版の起動や差分の表示が、多くの利用者で使えない。

戻すときは、切り替えのリリースをプレリリースに変え、最新のリリースを直前の Electron 版に戻す。electron-updater はプレリリースを見ないので、Electron 版の利用者には Rust 版が届かなくなる。

```sh
version=2027.1.0
electron_version=2026.10.1
gh release edit "v$version" -R shiroemons/snip_diff --prerelease
gh release edit "v$electron_version" -R shiroemons/snip_diff --latest
```

- `version` は戻す版、`electron_version` は直前の Electron 版（`scripts/config.sh` の `SNIPDIFF_ELECTRON_LAST_VERSION`）にする。
- 戻している間、すでに Rust 版に上がった利用者の Sparkle は更新を見つけない。直した版を出すまでの間なので、許容する。
- Electron 版の最新のリリースに足したベータの appcast.xml は、戻した後も読まれる。その版は切り替えのリリースより小さいので、Rust 版の利用者に古い版を届けることはない。
- 直した版は、もう一度[正式版を出す](#正式版を出す)の手順で出す。
- 戻した後は、ベータを Electron 版の最新のリリースの appcast.xml で配れない。戻した後のベータは切り替えの版より大きいので、配ると Rust 版の正式版の利用者にベータが届く。ワークフローは、Rust 版の正式版を一度でも出したリポジトリでは、appcast.xml を足さずに止まる。

## 途中で失敗したとき

ワークフローは、資産を載せた下書きを作ってから公開する。公開の前に失敗すると、本番のリポジトリに下書きが残る。下書きは利用者に見えず、ワークフローは本番のリリースを消さない。管理者が下書きを消してから、起動し直す。

```sh
version=2026.12.0
gh release delete "v$version" -R shiroemons/snip_diff --yes
```

- `version` は失敗した実行の版（実行の Decide version の出力の `version=`）にする。
- 公開した後に失敗したときは、リリースは消さない。原因を直し、版番号を上げて出し直す。
- 最後の Homebrew の tap の更新だけが失敗したときは、出し直さない。実行の成果物 `release-reports` の `snip-diff.rb` を、shiroemons/homebrew-tap の `Casks/snip-diff.rb` に push する。認証で拒まれたときは、`HOMEBREW_TAP_TOKEN` を作り直す。tap の Contents に書き込める権限が要る。

## Sparkle の鍵を替える

本番の Sparkle の秘密鍵をなくしたときや漏れたときに、新しい鍵に替える。新しい鍵で署名した版を、Developer ID で署名した DMG を指す appcast で配る。古い鍵の利用者の Sparkle は、DMG の Developer ID の署名を確かめて、新しい鍵の版を受け入れる。Info.plist で `SUVerifyUpdateBeforeExtraction` を有効にしているので、zip では鍵を替えられない（Sparkle の文書の Rotating signing keys）。

1. 新しいアカウントの名前と `--replace` を渡して、`scripts/create-sparkle-key.sh --replace snipdiff-production-2` のように実行する。新しい鍵を作って 1Password に控え、environment の secret を上書きする。
2. `scripts/config.sh` の `SNIPDIFF_SPARKLE_PUBLIC_KEY` を新しい公開鍵に変え、`SNIPDIFF_APPCAST_ENCLOSURE` の既定を `zip` から `dmg` に変える。この 2 つを 1 つのコミットにして main に入れる。
3. [正式版を出す](#正式版を出す)の手順で、次の版を出す。

- 鍵を替えた後も、`SNIPDIFF_APPCAST_ENCLOSURE` の既定は `dmg` のままにする。`zip` に戻すと、鍵を替えた版を飛ばした古い鍵の利用者は、新しい鍵の zip を受け付けず、更新が署名の誤りで止まる。
- latest-mac.yml は zip のまま変わらない。Electron 版の利用者の更新には影響しない。
- 確かめ方: リリースの検査（`scripts/verify-migration.sh --strict`）が、appcast の enclosure が DMG を指し、Info.plist の新しい公開鍵で DMG の署名を検証できることを確かめる。
- この手順は、更新の連鎖の試験（`.github/workflows/update-chain.yml`）で毎回予行する。別の公開鍵を入れた版に DMG を指す appcast で上がり、その版から同じ鍵の DMG で次の版に上がることを確かめる。

## リリースの資産の扱い

- 公開したリリースの資産は、差し替えない。直すときは、版番号を上げて出し直す。
- 例外は、Electron 版の最新のリリースに足すベータの appcast.xml である。新しいベータを出すたびに置き換える。古い版への置き換えは、ワークフローが止める。
- 切り替えのリリースが最新になった後は、Electron 版のリリースに足した appcast.xml を消してよい。

## 記録

最新のリリースに足したベータの appcast.xml を、新しいものから順に記録する。

| 日時（UTC） | 足した先 | 指す版 | sha256 |
|---|---|---|---|
| 2026-12-13T11:40:32Z | v2026.10.1 | v2026.12.1（プレリリース） | 9074910639afbad0af5fbd34006d9a165b4c7c30d7914ce57c63009597cc00a3 |
| 2026-12-13T10:38:35Z | v2026.10.1 | v2026.12.0（プレリリース） | 23ade12cbabb50a76b49e7ef38bc4254e61b0f0628100be2cf8844472e6ef31d |
