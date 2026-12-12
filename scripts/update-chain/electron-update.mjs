// 直前の Electron 版（検証用ビルド）から、利用者と同じ操作で Rust 版へ更新する（設計書 13 章）。
//
// 使い方: node electron-update.mjs [Electron 版の実行ファイル]
//   @playwright/test を v2026.10.1 のチェックアウトの node_modules から読むので、そのチェックアウトの
//   中に写して実行する（.github/workflows/update-chain.yml）。
// 環境変数: UPDATE_CHAIN_OUT（失敗したときの画面の置き場）
//
// 起動の 3 秒後の自動の確認で出る「ダウンロード」を押し、ダウンロードの後の「再起動してインストール」を
// 押す。Squirrel.Mac がアプリを置き換えて Rust 版を起動するので、アプリが閉じたところで終わる。
// 置き換えと起動は、呼び出し側が確かめる。
// 「ダウンロード」が出る前に確認がエラーで終わったときは（標準出力・標準エラーの Update error: の行。
// app/main/main.ts）、終了コード 75 で終わる。GitHub は公開したリリースの反映がサーバーごとにずれ、最新の
// リリースを読めないことがあるので、呼び出し側が待ってから起動し直す（lib.sh の retry_on_stale_latest）。
import { _electron as electron } from '@playwright/test';

const RETRY_EXIT_CODE = 75;
const executablePath = process.argv[2] ?? '/Applications/SnipDiff.app/Contents/MacOS/SnipDiff';
const out = process.env.UPDATE_CHAIN_OUT;

const app = await electron.launch({ executablePath, timeout: 60_000 });

// ウィンドウを待つ前に読み始める。確認のエラーを読み落とさないため。
const checkFailed = new Promise((resolve) => {
  // 1 行がチャンクの境目で割れても読めるよう、改行までそろった行だけを見る。
  const pending = new Map();
  const onData = (stream) => (chunk) => {
    const lines = ((pending.get(stream) ?? '') + String(chunk)).split('\n');
    pending.set(stream, lines.pop());
    for (const line of lines) {
      if (/Update error:|Failed to check for updates:/.test(line)) {
        resolve(line.trim());
        return;
      }
    }
  };
  const { stdout, stderr } = app.process();
  stdout?.on('data', onData('stdout'));
  stderr?.on('data', onData('stderr'));
});

const page = await app.firstWindow({ timeout: 60_000 });
try {
  const download = page
    .getByRole('button', { name: 'ダウンロード' })
    .click({ timeout: 120_000 })
    .then(() => null);
  // 確認のエラーが先に来たときに、後から失敗するクリックが未処理のまま残らないようにする。
  download.catch(() => {});
  const failedLine = await Promise.race([download, checkFailed]);
  if (failedLine) {
    console.error(`更新の確認がエラーで終わった: ${failedLine}`);
    if (out) {
      await page.screenshot({ path: `${out}/electron-check-failed.png` }).catch(() => {});
    }
    await app.close().catch(() => {});
    process.exitCode = RETRY_EXIT_CODE;
  } else {
    console.log('ダウンロードを押した');
    const install = page.getByRole('button', { name: '再起動してインストール' });
    await install.waitFor({ timeout: 300_000 });
    const closed = app.waitForEvent('close', { timeout: 120_000 });
    // 押すとアプリが終わるので、クリックの後の処理の完了は待たない。
    await install.click({ noWaitAfter: true }).catch(() => {});
    await closed;
    console.log('再起動してインストールを押し、Electron 版が閉じた');
  }
} catch (error) {
  if (out) {
    await page.screenshot({ path: `${out}/electron-failure.png` }).catch(() => {});
  }
  await app.close().catch(() => {});
  throw error;
}
