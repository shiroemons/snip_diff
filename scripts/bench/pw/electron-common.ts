// Electron 版の Playwright の計測で共通に使う起動と入力の手順。
import { execFileSync } from 'node:child_process';
import { type ElectronApplication, _electron as electron, type Page } from '@playwright/test';

export const footprintOf = (app: string) =>
  execFileSync(`${__dirname}/../fp_sum.sh`, [app]).toString().trim();

// アプリを起動し、4 つの Monaco（入力 2 つと差分エディタの中の 2 つ）が出るまで待つ。
// window に monaco が出ていないので、React のファイバーから @monaco-editor/react が持つエディタの参照を探し、
// 差分エディタを window.__de に、入力のエディタ（左, 右の順）を window.__inputs に置く。
export const launch = async (appPath: string, userData: string) => {
  const t0 = performance.now();
  const app = await electron.launch({
    executablePath: `${appPath}/Contents/MacOS/SnipDiff`,
    args: [`--user-data-dir=${userData}`],
  });
  const page = await app.firstWindow();
  await page.waitForFunction(() => document.querySelectorAll('.monaco-editor').length >= 4, null, {
    timeout: 60000,
  });
  const ttiMs = performance.now() - t0;
  const found = await page.evaluate(() => {
    const rootEl = document.getElementById('root') as any;
    const key = Object.keys(rootEl).find((k) => k.startsWith('__reactContainer$'));
    const stack: any[] = [rootEl[key as string]];
    const seen = new Set();
    const inputs = new Set<any>();
    let diff: any = null;
    while (stack.length) {
      const f = stack.pop();
      if (!f || seen.has(f)) continue;
      seen.add(f);
      let h = f.memoizedState;
      for (let i = 0; h && typeof h === 'object' && i < 100; i++) {
        const v = h.memoizedState;
        const c = v && typeof v === 'object' && 'current' in v ? v.current : v;
        if (
          c &&
          typeof c.getLineChanges === 'function' &&
          typeof c.getModifiedEditor === 'function'
        ) {
          diff = c;
        } else if (
          c &&
          typeof c.getModel === 'function' &&
          typeof c.getContainerDomNode === 'function' &&
          c.getContainerDomNode().closest('.monaco-diff-editor') === null
        ) {
          inputs.add(c);
        }
        h = h.next;
      }
      if (f.child) stack.push(f.child);
      if (f.sibling) stack.push(f.sibling);
    }
    const panes = Array.from(document.querySelectorAll('.editor-pane'));
    const ordered = [...inputs].sort(
      (a, b) =>
        panes.findIndex((p) => p.contains(a.getContainerDomNode())) -
        panes.findIndex((p) => p.contains(b.getContainerDomNode()))
    );
    (window as any).__de = diff;
    (window as any).__inputs = ordered;
    return { diff: diff !== null, inputs: ordered.length };
  });
  if (!found.diff || found.inputs !== 2) {
    throw new Error(`エディタの参照が見つからない（差分 ${found.diff}、入力 ${found.inputs}）`);
  }
  return { app, page, t0, ttiMs };
};

export const writeClipboard = (app: ElectronApplication, text: string) =>
  app.evaluate(({ clipboard }, t) => clipboard.writeText(t), text);

export const clickPaste = (page: Page, side: 'left' | 'right') =>
  page.click(`.editor-label-${side} button[title^="クリップボードから貼り付け"]`);

// 差分の計算結果が最新の内容に一致するまで待つ（isDiffUpToDate）。
export const waitDiffUpToDate = (page: Page, timeout = 120000) =>
  page.waitForFunction(
    () => (window as any).__de._diffModel.get()?.isDiffUpToDate.get() === true,
    null,
    {
      timeout,
    }
  );

// 左右の入力にクリップボードから貼り付け、差分が最新になるまで待つ。
export const loadPair = async (
  app: ElectronApplication,
  page: Page,
  left: string,
  right: string
) => {
  await writeClipboard(app, left);
  await clickPaste(page, 'left');
  await page.waitForFunction(
    (n) => (window as any).__inputs[0].getModel().getValueLength() === n,
    left.length,
    {
      timeout: 60000,
    }
  );
  await writeClipboard(app, right);
  await clickPaste(page, 'right');
  await page.waitForFunction(
    (n) => (window as any).__inputs[1].getModel().getValueLength() === n,
    right.length,
    {
      timeout: 60000,
    }
  );
  await waitDiffUpToDate(page);
};

// 計測で書き込んだクリップボードを空にする（利用者のクリップボードに 1MB 級の文字列を残さない）。
export const clearClipboard = (app: ElectronApplication) =>
  app.evaluate(({ clipboard }) => clipboard.clear());
