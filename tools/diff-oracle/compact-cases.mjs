// Compact の文字範囲のフィクスチャ（tests/fixtures/compact/*.json）の入力の定義。
// `node oracle.mjs compact-fixtures` がこれを読み、現行の Compact と同じ手順で作った装飾を足して JSON に書く。
//
// 入力の書き方は cases.mjs と同じ（original / modified か generator）。差分の入力と同じものは名前で借りる。
// 差分エディタのモデルに入れたときに行が変わる入力は使えない（oracle.mjs が確かめて止める）。
// - 行の中の CR: モデルは CR でも改行する（Rust 版は入力の時点で LF にする）。
// - 1 行目の先頭の U+FEFF: モデルは BOM として取り除く。
// Rust 版は jsdiff に上限（maxEditLength 4,096 と作業量の上限）を付け、超えた文字の変更を粗く塗る（設計書 3 章）。
// Rust の試験は、jsdiff との一致を上限なしで確かめ、製品の上限でも同じ結果になることを確かめる。上限に当たる
// 入力は large-replace（置換の文字の変更が 1 つにまとまる）だけで、Rust の試験の OVER_DEFAULT_LIMITS に名前を挙げる。
// 見えない文字は必ず \u{...} で書く。ただし孤立サロゲートは \uD83D の形で書く（biome が \u{D83D} を構文エラーにするため）。

import { cases } from './cases.mjs';

const BASE_OPTIONS = [{ ignoreTrimWhitespace: true }, { ignoreTrimWhitespace: false }];

const borrowed = [
  'identical',
  'original-empty',
  'modified-empty',
  'single-line-change',
  'japanese',
  'emoji-surrogates',
  'combining-marks',
  'unusual-separators',
  'whitespace-only',
  'whitespace-inner',
  'head-tail-change',
  'insert-head-delete-tail',
  'trailing-newline-added',
  'trailing-newline-removed',
  'blank-lines',
  'code-js',
  'word-extension',
  'short-matches',
  'multiline-char-diff',
  'lone-surrogates',
  'large-replace',
  'lines-20k',
].map((name) => {
  const c = cases.find((candidate) => candidate.name === name);
  if (!c) {
    throw new Error(`cases.mjs に ${name} がない`);
  }
  // 差分の設定の組（部分語への拡張など）は借りない。Compact の設定は下で決める。
  const input = c.generator
    ? { generator: c.generator }
    : { original: c.original, modified: c.modified };
  return { name: c.name, description: c.description, ...input };
});

export const compactCases = [
  ...borrowed,
  {
    name: 'surrogate-boundaries',
    description:
      '文字の変更がサロゲートペアの途中で始まる・終わる（getValueInRange は範囲をペアの外へ広げるが、位置の起点は広げない）',
    original: [
      'x\u{1F600}y',
      'same-high \u{1F600}\u{1F600} end',
      'tail \u{1F600}',
      'lone \uD83Dx',
      'ab',
      'x\u{1F600}\u{1F601}y',
    ],
    modified: [
      'x\uD83Dy',
      'same-high \u{1F600}\u{1F601} end',
      'tail \u{1F64F}',
      'lone \uD83Dy',
      'a\uD83Db',
      'x\u{1F601}\u{1F600}y',
    ],
  },
  {
    name: 'whole-line-replacements',
    description:
      '行全体の置換（差分エディタが文字の範囲を次の行の 1 列目まで広げる normalizeRangeMapping）と、最後の行の置換',
    original: ['keep 1', 'alpha beta', 'gamma', 'keep 2', 'one two three', 'last line'],
    modified: ['keep 1', 'delta epsilon', 'zeta', 'keep 2', 'four five', 'final row'],
  },
  {
    name: 'empty-lines-without-char-changes',
    description:
      '文字の変更のない変更（行の追加・削除だけ）に空行を含む。空行は行全体を薄く塗る印になる',
    original: ['head', 'a', '', 'b', 'middle', 'x', '', '', 'y', 'tail'],
    modified: ['head', 'middle', 'p', '', 'q', '', 'tail'],
  },
  {
    name: 'multi-line-char-changes',
    description:
      '複数行にまたがる文字の変更（途中の空行は範囲から除く）と、行の途中から次の行の途中まで',
    original: ['start', 'one two', '', 'three four', 'end', 'foo bar', 'baz qux'],
    modified: ['start', 'one', 'end', 'foo baz', 'bar qux'],
  },
  {
    name: 'emoji-sequences',
    description: '絵文字の並びの変更（ZWJ・肌色・国旗・異体字セレクタ）と、日本語・結合文字の混在',
    original: [
      '\u{1F468}\u{200D}\u{1F4BB} を使う',
      '\u{1F44B}\u{1F3FD} やあ',
      '\u{1F1EF}\u{1F1F5}\u{1F1FA}\u{1F1F8}',
      '\u{2615}\u{FE0F} と \u{1F375}',
      'か\u{3099}き\u{3099}く',
    ],
    modified: [
      '\u{1F469}\u{200D}\u{1F4BB} を使った',
      '\u{1F44B}\u{1F3FF} やあ',
      '\u{1F1FA}\u{1F1F8}\u{1F1EF}\u{1F1F5}',
      '\u{2615} と \u{1F375}\u{FE0F}',
      'がぎく\u{3099}',
    ],
  },
].map((c) => ({ ...c, options: BASE_OPTIONS }));
