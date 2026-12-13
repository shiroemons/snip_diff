// 段階 1 の判定で、Rust 版の計測の台本（crates/snipdiff-mac/src/e2e.rs）と同じ操作を Electron 版で測る。
// electron-uptodate.bench.ts にない終点（入力ペインに文字が出るまで、ハイライト、スクロール、1 万文字の行）を足す。
//
// 時間は、ページの中で、操作のイベントを受けた時刻から、結果が DOM に出たフレームの描画を終えた時刻までを測る。
// 「描画を終えた時刻」は、requestAnimationFrame の中から MessageChannel で送ったタスクが動く時刻とする
// （そのフレームのスタイル・レイアウト・ペイントの後に動く）。ラスタライズと合成は別スレッドなので含まない。
// Rust 版も、レイヤーの合成とウィンドウサーバーの時間は含まない。
//
// 言語や空白の表示を変えるので、electron-uptodate.bench.ts とは別の --user-data-dir（BENCH_USERDATA）で走らせる。
import { readdirSync, readFileSync } from 'node:fs';
import { type Page, test } from '@playwright/test';
import { clearClipboard, footprintOf, launch, loadPair } from './electron-common';

const APP = process.env.BENCH_APP as string;
const USERDATA = process.env.BENCH_USERDATA as string;
const RUNS = Number(process.env.BENCH_RUNS ?? '3');
const DATA = `${__dirname}/../data`;
const data = (name: string) => readFileSync(`${DATA}/${name}`, 'utf8');

// Rust 版の打鍵の台本と同じ: 2〜41 行目の先頭に 1 文字ずつ（打つ前に 500ms 待つ）、42・43 行目に 5 文字の連打（20ms 間隔）
const SINGLE_LINES = Array.from({ length: 40 }, (_, i) => i + 2);
const BURST_LINES = [42, 43];
const BURST_TEXT = 'abcde';
const KEY_INTERVAL_MS = 500;
const BURST_INTERVAL_MS = 20;
// Rust 版のスクロールの台本と同じ: 3 段ずつ 300 回、次に 1 画面ずつ末尾まで。1 回ごとに 10ms 空ける
const SCROLL_LINE_ROWS = 3;
const SCROLL_LINE_STEPS = 300;
const SCROLL_INTERVAL_MS = 10;

const percentile = (xs: number[], p: number) => {
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.max(0, Math.ceil((p / 100) * s.length) - 1)];
};
const fmt = (x: number) => x.toFixed(1);
const list = (xs: number[]) => `[${xs.map(fmt).join(',')}]`;

// ページに計測の道具を置く。
// - __armEcho(expected): 次の keydown から、左の入力に expected（空白を除いた行の文字列）の行が 1 つ増えて
//   描画を終えるまでの時間（ms）を返す Promise を作る
// - __afterFrame(): 次のフレームの描画を終えた時刻に解決する
const installTools = (page: Page) =>
  page.evaluate(() => {
    const w = window as any;
    w.__afterFrame = () =>
      new Promise<number>((resolve) =>
        requestAnimationFrame(() => {
          const ch = new MessageChannel();
          ch.port1.onmessage = () => resolve(performance.now());
          ch.port2.postMessage(0);
        })
      );
    const norm = (s: string) => s.replace(/[\s ]/g, '');
    w.__countLines = (expected: string) => {
      const pane = document.querySelectorAll('.editor-pane')[0];
      let n = 0;
      for (const el of pane.querySelectorAll('.view-line'))
        if (norm(el.textContent ?? '') === expected) n++;
      return n;
    };
    w.__armEcho = (expected: string) => {
      const before = w.__countLines(expected);
      let t0: number | null = null;
      document.addEventListener(
        'keydown',
        () => {
          t0 = performance.now();
        },
        { capture: true, once: true }
      );
      const deadline = performance.now() + 60000;
      return new Promise<number>((resolve, reject) => {
        const check = async () => {
          const end = await w.__afterFrame();
          if (t0 !== null && w.__countLines(expected) > before) resolve(end - t0);
          else if (end > deadline) reject(new Error(`echo timeout: ${expected.slice(0, 40)}`));
          else check();
        };
        check();
      });
    };
  });

// 左の入力の `line` 行目の先頭へカーソルを置く。
const caretTo = (page: Page, line: number) =>
  page.evaluate((l) => {
    const ed = (window as any).__inputs[0];
    ed.focus();
    ed.setPosition({ lineNumber: l, column: 1 });
    ed.revealLine(l);
  }, line);

const norm = (s: string) => s.replace(/[\s ]/g, '');

// Rust 版の typing の台本の echo（打鍵から入力ペインに文字が描かれるまで）と同じ打ち方で測る。
// busy は、打った時点で差分の計算結果が最新の入力に一致していなかった数（Rust 版の ECHO_BUSY_COUNT）。
const typeAndMeasureEcho = async (page: Page, leftText: string) => {
  const lines = leftText.split('\n');
  const echo: number[] = [];
  let busy = 0;
  const strokes = [
    ...SINGLE_LINES.map((line) => ({ line, text: 'Y' })),
    ...BURST_LINES.map((line) => ({ line, text: BURST_TEXT })),
  ];
  for (const { line, text } of strokes) {
    await caretTo(page, line);
    await page.waitForTimeout(KEY_INTERVAL_MS);
    const head = text.slice(0, -1);
    if (head) await page.keyboard.type(head, { delay: BURST_INTERVAL_MS });
    const expected = norm(text + lines[line - 1]);
    await page.evaluate((e) => {
      (window as any).__echo = (window as any).__armEcho(e);
    }, expected);
    busy += (await page.evaluate(
      () => (window as any).__de._diffModel.get()?.isDiffUpToDate.get() !== true
    ))
      ? 1
      : 0;
    await page.keyboard.type(text.slice(-1));
    echo.push(await page.evaluate(() => (window as any).__echo));
  }
  return { echo, busy };
};

// 言語を JavaScript にしてから（select の change を受けた時刻から）、4 つのエディタの表示範囲に色が付いて
// 描かれるまでと、4 つのモデルの全行のトークン化を終えるまでを測る。全行は 120 秒で打ち切る。
const measureHighlight = async (page: Page) => {
  await page.evaluate(() => {
    const w = window as any;
    const editors = [...w.__inputs, w.__de.getOriginalEditor(), w.__de.getModifiedEditor()];
    const models = [...new Set(editors.map((e: any) => e.getModel()))];
    // Monaco は既定の色のトークンを mtk1 にする。それ以外の色のトークンがあれば色が付いたとみなす
    const colored = (ed: any) =>
      Array.from(ed.getContainerDomNode().querySelectorAll('.view-lines span[class]')).some(
        (s: any) => /\bmtk([2-9]|\d{2,})\b/.test(s.className)
      );
    const allTokenized = () =>
      models.every((m: any) => m.tokenization.hasAccurateTokensForLine(m.getLineCount()));
    const select = document.querySelector('select.footer-select-lang') as HTMLSelectElement;
    w.__hl = new Promise((resolve) => {
      select.addEventListener(
        'change',
        async () => {
          const t0 = performance.now();
          let visible: number | null = null;
          for (;;) {
            const end = await w.__afterFrame();
            if (editors.every(colored)) {
              visible = end - t0;
              break;
            }
            if (end - t0 > 60000) break;
          }
          let full: number | null = null;
          for (;;) {
            if (allTokenized()) {
              full = performance.now() - t0;
              break;
            }
            if (performance.now() - t0 > 120000) break;
            await new Promise((r) => setTimeout(r, 10));
          }
          resolve({ visible, full });
        },
        { capture: true, once: true }
      );
    });
  });
  await page.selectOption('select.footer-select-lang', 'javascript');
  return (await page.evaluate(() => (window as any).__hl)) as {
    visible: number | null;
    full: number | null;
  };
};

// 差分エディタを末尾までスクロールし、入力も末尾を表示する（Rust 版の SNIPDIFF_HIGHLIGHT_AT=end）。
const scrollAllToEnd = (page: Page) =>
  page.evaluate(async () => {
    const w = window as any;
    for (const ed of [...w.__inputs, w.__de.getOriginalEditor()]) {
      ed.revealLine(ed.getModel().getLineCount());
    }
    await w.__afterFrame();
    await w.__afterFrame();
  });

// 差分ペインのスクロールの 1 回ごとに、フレームの始まり（requestAnimationFrame の時刻）から描画を終えるまでを測る。
const measureScroll = (page: Page) =>
  page.evaluate(
    async ([rows, steps, interval]) => {
      const w = window as any;
      const ed = w.__de.getOriginalEditor();
      const lineHeight = ed.getTopForLineNumber(2) - ed.getTopForLineNumber(1);
      const step = (dy: number) =>
        new Promise<number>((resolve) => {
          let frameStart = 0;
          requestAnimationFrame((ts) => {
            frameStart = ts;
          });
          ed.setScrollTop(ed.getScrollTop() + dy);
          requestAnimationFrame(() => {
            const ch = new MessageChannel();
            ch.port1.onmessage = () => resolve(performance.now() - frameStart);
            ch.port2.postMessage(0);
          });
        });
      const pause = () => new Promise((r) => setTimeout(r, interval));
      ed.setScrollTop(0);
      await w.__afterFrame();
      const lines: number[] = [];
      for (let i = 0; i < steps; i++) {
        lines.push(await step(rows * lineHeight));
        await pause();
      }
      ed.setScrollTop(0);
      await w.__afterFrame();
      const pages: number[] = [];
      const pageHeight = ed.getLayoutInfo().height;
      const max = ed.getScrollHeight() - pageHeight;
      while (ed.getScrollTop() < max) {
        pages.push(await step(pageHeight));
        await pause();
      }
      return { lines, pages };
    },
    [SCROLL_LINE_ROWS, SCROLL_LINE_STEPS, SCROLL_INTERVAL_MS] as const
  );

const setWhitespaceAll = (page: Page) =>
  page.selectOption('select[title^="空白文字の表示"]', 'all');

// 1 つのケースを、アプリの起動から終了まで走らせる。
const withApp = async (body: (ctx: Awaited<ReturnType<typeof launch>>) => Promise<void>) => {
  const ctx = await launch(APP, USERDATA);
  try {
    await installTools(ctx.page);
    await body(ctx);
  } finally {
    await clearClipboard(ctx.app).catch(() => {});
    const proc = ctx.app.process();
    await Promise.race([ctx.app.close(), new Promise((r) => setTimeout(r, 5000))]);
    if (proc.exitCode === null) proc.kill('SIGKILL');
  }
};

const highlightCase = (run: number, name: string, left: string, right: string, atEnd: boolean) =>
  withApp(async ({ app, page }) => {
    await loadPair(app, page, left, right);
    await page.waitForTimeout(1000);
    if (atEnd) await scrollAllToEnd(page);
    const { visible, full } = await measureHighlight(page);
    const fp = footprintOf(APP);
    console.log(
      `RESULT electron run=${run} case=${name} hl_visible_ms=${visible === null ? 'over_60000' : fmt(visible)} hl_full_ms=${full === null ? 'over_120000' : fmt(full)} after[${fp}]`
    );
  });

for (let run = 1; run <= RUNS; run++) {
  test(`electron stage1 typing run ${run}`, async () => {
    test.setTimeout(600000);
    // 初回の起動の準備（キャッシュの作成など）を計測から外す
    await withApp(async () => {});
    // 1% 変更の 2 万行（Rust 版の rust-typing）
    await withApp(async ({ app, page }) => {
      const left = data('left20k.txt');
      await loadPair(app, page, left, data('right20k.txt'));
      await page.waitForTimeout(1000);
      const { echo, busy } = await typeAndMeasureEcho(page, left);
      console.log(
        `RESULT electron run=${run} case=echo echo_ms=${list(echo)} echo_p50_ms=${fmt(percentile(echo, 50))} echo_p95_ms=${fmt(percentile(echo, 95))} echo_busy_count=${busy}`
      );
    });
    // 2 万行の JS の全面置換の計算中に打つ（Rust 版の rust-typing-busy。読み込んでから言語を JavaScript にする）
    await withApp(async ({ app, page }) => {
      const left = data('real20k.js');
      await loadPair(app, page, left, data('other20k.js'));
      await page.selectOption('select.footer-select-lang', 'javascript');
      await page.waitForTimeout(1000);
      const { echo, busy } = await typeAndMeasureEcho(page, left);
      console.log(
        `RESULT electron run=${run} case=echo-busy echo_ms=${list(echo)} echo_p50_ms=${fmt(percentile(echo, 50))} echo_p95_ms=${fmt(percentile(echo, 95))} echo_busy_count=${busy} after[${footprintOf(APP)}]`
      );
    });
  });

  test(`electron stage1 highlight run ${run}`, async () => {
    test.setTimeout(900000);
    await highlightCase(run, 'hl-top', data('real20k.js'), data('real20k-edited.js'), false);
    await highlightCase(run, 'hl-end', data('real20k.js'), data('real20k-edited.js'), true);
    await highlightCase(run, 'hl-replace', data('real20k.js'), data('other20k.js'), false);
  });

  test(`electron stage1 scroll run ${run}`, async () => {
    test.setTimeout(600000);
    for (const [name, left, right, js] of [
      ['scroll', 'left20k.txt', 'right20k.txt', false],
      ['scroll-js', 'real20k.js', 'real20k-edited.js', true],
    ] as const) {
      await withApp(async ({ app, page }) => {
        await setWhitespaceAll(page);
        if (js) await page.selectOption('select.footer-select-lang', 'javascript');
        await loadPair(app, page, data(left), data(right));
        await page.waitForTimeout(1000);
        const { lines, pages } = await measureScroll(page);
        console.log(
          `RESULT electron run=${run} case=${name} scroll_line_p50_ms=${fmt(percentile(lines, 50))} scroll_line_p95_ms=${fmt(percentile(lines, 95))} scroll_line_max_ms=${fmt(Math.max(...lines))} scroll_page_p50_ms=${fmt(percentile(pages, 50))} scroll_page_p95_ms=${fmt(percentile(pages, 95))} scroll_page_max_ms=${fmt(Math.max(...pages))} scroll_page_steps=${pages.length}`
        );
      });
    }
  });

  test(`electron stage1 long lines run ${run}`, async () => {
    test.setTimeout(1800000);
    const files = readdirSync(DATA)
      .filter((f) => /^long-.*\.js$/.test(f))
      .sort();
    for (const file of files) {
      const text = data(file);
      await highlightCase(run, file.replace(/\.js$/, ''), text, text, false);
    }
  });
}
