// 最新のリリースの資産に appcast.xml を足し、プレリリースにベータを置いても、直前の Electron 版の更新の
// 確認が「更新なし」で終わることを確かめる（計画書の段階 0 と段階 4。本番の appcast の手順の予行）。
//
// 使い方: node electron-no-update.mjs [Electron 版の実行ファイル]
//   @playwright/test を v2026.10.1 のチェックアウトの node_modules から読むので、そのチェックアウトの
//   中に写して実行する（scripts/update-chain/beta-feed.sh）。
// 環境変数: ELECTRON_LAST_VERSION（今の版）、UPDATE_CHAIN_OUT（失敗したときの画面の置き場）
//
// v2026.10.1 は起動の 3 秒後に更新を確かめ、結果をメインプロセスの標準出力・標準エラーに書く
// （app/main/main.ts の update-not-available・update-available・error）。その行で判定する。
import { _electron as electron } from '@playwright/test';

const executablePath = process.argv[2] ?? '/Applications/SnipDiff.app/Contents/MacOS/SnipDiff';
const out = process.env.UPDATE_CHAIN_OUT;
const currentVersion = process.env.ELECTRON_LAST_VERSION;
if (!currentVersion) {
  throw new Error('ELECTRON_LAST_VERSION を渡す');
}

const app = await electron.launch({ executablePath, timeout: 60_000 });

// ウィンドウを待つ前に読み始める。確認の結果を読み落とさないため。
const result = new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error('120 秒たっても更新の確認の結果が出ない')), 120_000);
  // 1 行がチャンクの境目で割れても読めるよう、改行までそろった行だけを見る。
  const pending = new Map();
  const onData = (stream) => (chunk) => {
    const lines = ((pending.get(stream) ?? '') + String(chunk)).split('\n');
    pending.set(stream, lines.pop());
    for (const line of lines) {
      const notAvailable = line.match(/Update not available: (\S+)/);
      if (notAvailable) {
        clearTimeout(timer);
        resolve(notAvailable[1]);
        return;
      }
      if (/Update available:|Update error:|Failed to check for updates:/.test(line)) {
        clearTimeout(timer);
        reject(new Error(`更新なしにならなかった: ${line.trim()}`));
        return;
      }
    }
  };
  const { stdout, stderr } = app.process();
  if (!stdout || !stderr) {
    clearTimeout(timer);
    reject(new Error('Electron 版の標準出力・標準エラーを読めない'));
    return;
  }
  stdout.on('data', onData('stdout'));
  stderr.on('data', onData('stderr'));
});
// 確認の前にウィンドウが出ないまま終わったときに、待ちの拒否が未処理のまま残らないようにする。
result.catch(() => {});

const page = await app.firstWindow({ timeout: 60_000 });
try {
  const latest = await result;
  if (latest !== currentVersion) {
    throw new Error(`最新として ${latest} を読んだ（期待は ${currentVersion}）`);
  }
  console.log(`更新の確認は「更新なし」で終わった（最新は ${latest}）`);
  if (out) {
    await page.screenshot({ path: `${out}/beta-0-electron-no-update.png` }).catch(() => {});
  }
} catch (error) {
  if (out) {
    await page.screenshot({ path: `${out}/electron-no-update-failure.png` }).catch(() => {});
  }
  throw error;
} finally {
  await app.close().catch(() => {});
}
