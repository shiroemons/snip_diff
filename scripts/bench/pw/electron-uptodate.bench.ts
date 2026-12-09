// Electron 版の計測（改訂版）。electron.bench.ts の定義を次の点で直し、重いケースを足した。
// - 差分時間の起点を、クリップボードへの書き込み（1.2MB）の後にした。
// - 差分の更新の終わりを、Monaco の差分エディタの isDiffUpToDate（計算結果が最新の内容に一致した状態）で判定する。
//   Monaco は内容の変化から 200ms 待って差分を計算し直し、その間は前の差分を編集に合わせてずらして表示するため、
//   DOM の強調の有無だけでは「最新の入力に一致した」ことを判定できない。
//   window に monaco が出ていないので、React のファイバーから @monaco-editor/react が持つ差分エディタの参照を探す。
// - 打鍵は 1 回あたり 8 打鍵と連打 1 回を測る。全面置換と Compact のケースを足した。
// データ条件は tests/e2e/app/performance.spec.ts の 20,000 行テストと同じ（100 行ごとに 1 行変更）。
import { execFileSync } from 'node:child_process';
import { _electron as electron, type ElectronApplication, type Page, test } from '@playwright/test';

const APP = process.env.BENCH_APP as string;
const USERDATA = process.env.BENCH_USERDATA as string;
const RUNS = Number(process.env.BENCH_RUNS ?? '3');
const FP_SUM = `${__dirname}/../fp_sum.sh`;
const HEAVY_CAP_MS = 60000;

const LINES = 20000;
const left = Array.from({ length: LINES }, (_, i) => `Line ${i + 1}: Original content for testing large file handling`).join('\n');
const right = Array.from({ length: LINES }, (_, i) =>
  i % 100 === 0
    ? `Line ${i + 1}: Modified content for testing large file handling`
    : `Line ${i + 1}: Original content for testing large file handling`
).join('\n');
// 全面置換: すべての行が左と異なる
const rightReplaced = Array.from({ length: LINES }, (_, i) => `Row ${i + 1}: Replaced text for the full replacement benchmark case`).join('\n');

const footprint = () => execFileSync(FP_SUM, [APP]).toString().trim();

const launch = async () => {
  const t0 = performance.now();
  const app = await electron.launch({
    executablePath: `${APP}/Contents/MacOS/SnipDiff`,
    args: [`--user-data-dir=${USERDATA}`],
  });
  const page = await app.firstWindow();
  // 入力エディタ 2 つ + 差分エディタ内の 2 つ = 4 つの Monaco が表示されたら操作可能とみなす
  await page.waitForFunction(() => document.querySelectorAll('.monaco-editor').length >= 4, null, { timeout: 60000 });
  const ttiMs = performance.now() - t0;
  const found = await page.evaluate(() => {
    const rootEl = document.getElementById('root') as any;
    const key = Object.keys(rootEl).find((k) => k.startsWith('__reactContainer$'));
    const stack: any[] = [rootEl[key as string]];
    const seen = new Set();
    while (stack.length) {
      const f = stack.pop();
      if (!f || seen.has(f)) continue;
      seen.add(f);
      let h = f.memoizedState;
      for (let i = 0; h && typeof h === 'object' && i < 100; i++) {
        const v = h.memoizedState;
        const c = v && typeof v === 'object' && 'current' in v ? v.current : v;
        if (c && typeof c.getLineChanges === 'function' && typeof c.getModifiedEditor === 'function') {
          (window as any).__de = c;
          return true;
        }
        h = h.next;
      }
      if (f.child) stack.push(f.child);
      if (f.sibling) stack.push(f.sibling);
    }
    return false;
  });
  if (!found) throw new Error('差分エディタの参照が見つからない');
  return { app, page, t0, ttiMs };
};

const writeClipboard = (app: ElectronApplication, text: string) =>
  app.evaluate(({ clipboard }, t) => clipboard.writeText(t), text);
const clickPaste = (page: Page, side: 'left' | 'right') =>
  page.click(`.editor-label-${side} button[title^="クリップボードから貼り付け"]`);

// 差分ビューの片側の指定行が期待する内容になり、差分の計算結果がその内容に一致するまで待つ
const waitDiffUpToDate = (page: Page, side: 'original' | 'modified', line: number, prefix: string, timeout = 120000) =>
  page.waitForFunction(
    ([s, l, p]) => {
      const d = (window as any).__de;
      const ed = s === 'original' ? d.getOriginalEditor() : d.getModifiedEditor();
      const m = ed.getModel();
      return (
        m.getLineCount() >= (l as number) &&
        m.getLineContent(l as number).startsWith(p as string) &&
        d._diffModel.get()?.isDiffUpToDate.get() === true
      );
    },
    [side, line, prefix] as const,
    { timeout }
  );

const hitTimeout = (page: Page) =>
  page.evaluate(() => (window as any).__de._diffModel.get()?._lastDiff?.quitEarly ?? null);

const median = (xs: number[]) => {
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.floor((s.length - 1) / 2)];
};

for (let run = 1; run <= RUNS; run++) {
  test(`electron run ${run}`, async () => {
    // 1. 通常モード、100 行ごとに 1 行変更
    {
      const { app, page, t0, ttiMs } = await launch();
      try {
        // 直接起動の計測（measure_idle.sh）と同じく、起動 10 秒後に測る
        await page.waitForTimeout(Math.max(0, 10000 - (performance.now() - t0)));
        const idleFp = footprint();

        await writeClipboard(app, left);
        await clickPaste(page, 'left');
        await waitDiffUpToDate(page, 'original', 1, 'Line 1: Original');
        await writeClipboard(app, right);
        const t1 = performance.now();
        await clickPaste(page, 'right');
        await waitDiffUpToDate(page, 'modified', 1, 'Line 1: Modified');
        const diffMs = performance.now() - t1;

        await page.waitForTimeout(5000);
        const loadedFp = footprint();

        // 打鍵から差分ビューのテキストが変わるまで（強調は含まない。electron.bench.ts の edit20k と同じ定義）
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
        const editTextMs = performance.now() - t2;
        await waitDiffUpToDate(page, 'original', 1, 'XLine 1');

        // 打鍵から差分の計算結果が最新の入力に一致するまで（テキストと強調の両方）。2〜9 行目の先頭に 1 文字ずつ
        const singles: number[] = [];
        for (let line = 2; line <= 9; line++) {
          await page.keyboard.press('ArrowDown');
          await page.keyboard.press('Meta+ArrowLeft');
          await page.waitForTimeout(500);
          const t = performance.now();
          await page.keyboard.type('Y');
          await waitDiffUpToDate(page, 'original', line, 'YLine');
          singles.push(performance.now() - t);
        }
        // 連打: 10 行目の先頭に 5 文字を続けて打ち、最後の打鍵から一致するまで
        await page.keyboard.press('ArrowDown');
        await page.keyboard.press('Meta+ArrowLeft');
        await page.waitForTimeout(500);
        for (const ch of 'abcd') await page.keyboard.type(ch);
        const tb = performance.now();
        await page.keyboard.type('e');
        await waitDiffUpToDate(page, 'original', 10, 'abcdeLine');
        const burstMs = performance.now() - tb;

        console.log(
          `RESULT electron run=${run} case=normal tti_ms=${ttiMs.toFixed(0)} diff20k_ms=${diffMs.toFixed(0)} edit20k_text_ms=${editTextMs.toFixed(0)} edit20k_uptodate_ms=[${singles.map((x) => x.toFixed(0)).join(',')}] edit20k_uptodate_median=${median(singles).toFixed(0)} burst_last_key_ms=${burstMs.toFixed(0)} idle[${idleFp}] loaded20k[${loadedFp}]`
        );
      } finally {
        await app.close();
      }
    }

    // 2. Compact をオンにしてから、100 行ごとに 1 行変更のデータを貼り付ける
    {
      const { app, page } = await launch();
      try {
        await page.check('.compact-mode-checkbox input');
        await writeClipboard(app, left);
        await clickPaste(page, 'left');
        await waitDiffUpToDate(page, 'original', 1, 'Line 1: Original');
        await writeClipboard(app, right);
        const t1 = performance.now();
        await clickPaste(page, 'right');
        await waitDiffUpToDate(page, 'modified', 1, 'Line 1: Modified');
        // Compact の装飾は onDidUpdateDiff で同期的に付くので、描画に出るまで待つ
        await page.waitForSelector('.monaco-diff-editor .editor.modified .compact-diff-insert', { timeout: 60000 });
        const compactMs = performance.now() - t1;
        console.log(`RESULT electron run=${run} case=compact diff20k_compact_ms=${compactMs.toFixed(0)}`);
      } finally {
        await app.close();
      }
    }

    // 3. 全面置換（すべての行が異なる）。その後で Compact をオンにする
    {
      const { app, page } = await launch();
      try {
        await writeClipboard(app, left);
        await clickPaste(page, 'left');
        await waitDiffUpToDate(page, 'original', 1, 'Line 1: Original');
        await writeClipboard(app, rightReplaced);
        const t1 = performance.now();
        await clickPaste(page, 'right');
        await waitDiffUpToDate(page, 'modified', 1, 'Row 1:');
        const replaceMs = performance.now() - t1;
        const replaceTimeout = await hitTimeout(page);
        const replacedFp = footprint();

        // 現行の Compact は打ち切りなしで diffChars を呼ぶため、固まる可能性がある。上限を設けて測る
        const t2 = performance.now();
        let compactMs: string;
        try {
          await page.check('.compact-mode-checkbox input', { timeout: HEAVY_CAP_MS });
          await page.waitForSelector(
            '.monaco-diff-editor .compact-diff-insert, .monaco-diff-editor .compact-diff-delete',
            { timeout: HEAVY_CAP_MS }
          );
          compactMs = (performance.now() - t2).toFixed(0);
        } catch {
          compactMs = `over_${HEAVY_CAP_MS}`;
        }
        console.log(
          `RESULT electron run=${run} case=replace diff20k_replace_ms=${replaceMs.toFixed(0)} hit_timeout=${replaceTimeout} replaced[${replacedFp}] compact_on_after_replace_ms=${compactMs}`
        );
      } finally {
        // 固まった場合に備えて、計測用に起動したプロセスだけを終了する
        const proc = app.process();
        await Promise.race([app.close(), new Promise((r) => setTimeout(r, 5000))]);
        if (proc.exitCode === null) proc.kill('SIGKILL');
      }
    }
  });
}
