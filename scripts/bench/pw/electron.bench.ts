// Electron 版の「操作可能になるまでの時間」と「20,000 行読み込み時の差分時間・メモリ」を計測する。
// データ条件は tests/e2e/app/performance.spec.ts の 20,000 行テストと同じ（100 行ごとに 1 行変更）。
import { execFileSync } from 'node:child_process';
import { _electron as electron, test } from '@playwright/test';

const APP = process.env.BENCH_APP as string;
const USERDATA = process.env.BENCH_USERDATA as string;
const RUNS = Number(process.env.BENCH_RUNS ?? '3');
const FP_SUM = `${__dirname}/../fp_sum.sh`;

const LINES = 20000;
const left = Array.from({ length: LINES }, (_, i) => `Line ${i + 1}: Original content for testing large file handling`).join('\n');
const right = Array.from({ length: LINES }, (_, i) =>
  i % 100 === 0
    ? `Line ${i + 1}: Modified content for testing large file handling`
    : `Line ${i + 1}: Original content for testing large file handling`
).join('\n');

const footprint = () => execFileSync(FP_SUM, [APP]).toString().trim();

for (let run = 1; run <= RUNS; run++) {
  test(`electron run ${run}`, async () => {
    const t0 = performance.now();
    const app = await electron.launch({
      executablePath: `${APP}/Contents/MacOS/SnipDiff`,
      args: [`--user-data-dir=${USERDATA}`],
    });
    try {
      const page = await app.firstWindow();
      // 入力エディタ 2 つ + 差分エディタ内の 2 つ = 4 つの Monaco が表示されたら操作可能とみなす
      await page.waitForFunction(() => document.querySelectorAll('.monaco-editor').length >= 4, null, {
        timeout: 60000,
      });
      const ttiMs = performance.now() - t0;

      // 直接起動の計測（measure_idle.sh）と同じく、起動 10 秒後に測る
      await page.waitForTimeout(Math.max(0, 10000 - (performance.now() - t0)));
      const idleFp = footprint();

      const paste = async (text: string, side: 'left' | 'right') => {
        await app.evaluate(({ clipboard }, t) => clipboard.writeText(t), text);
        await page.click(`.editor-label-${side} button[title^="クリップボードから貼り付け"]`);
      };
      await paste(left, 'left');
      await page.waitForTimeout(1000);
      const t1 = performance.now();
      await paste(right, 'right');
      // 差分エディタに行単位の挿入ハイライトが描画されたら差分表示完了とみなす
      await page.waitForSelector('.monaco-diff-editor .line-insert, .monaco-diff-editor .char-insert', {
        timeout: 120000,
      });
      const diffMs = performance.now() - t1;

      await page.waitForTimeout(5000);
      const loadedFp = footprint();

      // 2 万行を読み込んだ状態で左エディタの先頭に 1 文字入力し、差分ビューの変更前側に反映されるまでの時間
      await page.click('.editor-pane >> nth=0');
      await page.keyboard.press('Meta+ArrowUp');
      const t2 = performance.now();
      await page.keyboard.type('X');
      await page.waitForFunction(
        () =>
          Array.from(document.querySelectorAll('.monaco-diff-editor .editor.original .view-line')).some((el) =>
            (el.textContent ?? '').startsWith('XLine')
          ),
        null,
        { timeout: 60000 }
      );
      const editMs = performance.now() - t2;

      // 打鍵から差分の強調が更新されるまで。変更のない 2 行目の先頭に 1 文字入れ、
      // 差分ビューの変更前側に削除行の強調（.line-delete）が 1 つ増えるまでを測る。
      // Monaco は内容の変化から 200ms 待って差分を計算し直す（diffEditorViewModel.js の RunOnceScheduler）ので、
      // 前の入力の再計算が終わるのを待ってから始める。
      await page.waitForTimeout(2000);
      const countDeleted = () =>
        page.evaluate(
          () => document.querySelectorAll('.monaco-diff-editor .editor.original .line-delete').length
        );
      const before = await countDeleted();
      await page.keyboard.press('ArrowDown');
      await page.keyboard.press('Meta+ArrowLeft');
      const t3 = performance.now();
      await page.keyboard.type('Y');
      await page.waitForFunction(
        (n) => document.querySelectorAll('.monaco-diff-editor .editor.original .line-delete').length > n,
        before,
        { timeout: 60000 }
      );
      const editHlMs = performance.now() - t3;

      console.log(
        `RESULT electron run=${run} tti_ms=${ttiMs.toFixed(0)} diff20k_ms=${diffMs.toFixed(0)} edit20k_ms=${editMs.toFixed(0)} edit20k_highlight_ms=${editHlMs.toFixed(0)} deleted_before=${before} idle[${idleFp}] loaded20k[${loadedFp}]`
      );
    } finally {
      await app.close();
    }
  });
}
