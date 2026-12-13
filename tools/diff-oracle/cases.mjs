// 差分のフィクスチャ（tests/fixtures/diff/lines/*.json）の入力の定義。
// `node oracle.mjs fixtures` がこれを読み、Monaco の出力を足して JSON に書く。
//
// 入力は 2 通りで書く。
// - original / modified: 左右の行の配列をそのまま書く（フィクスチャにも行をそのまま入れる）。
// - generator: 規則から行を作る（2 万行のように大きいもの）。フィクスチャには規則だけを入れ、
//   Rust のテストが同じ規則で行を作り直す。規則の意味は generateLines を見る。
//
// 見えない文字は必ず \u{...} で書く（ファイルに生の文字で入ると、読んで確かめられないため）。
// options には既定（空白無視のありとなし、extendToSubwords なし）に足す設定の組を書く。

const BASE_OPTIONS = [
  { ignoreTrimWhitespace: true, extendToSubwords: false },
  { ignoreTrimWhitespace: false, extendToSubwords: false },
];
const SUBWORD_OPTIONS = [
  { ignoreTrimWhitespace: true, extendToSubwords: true },
  { ignoreTrimWhitespace: false, extendToSubwords: true },
];

// 決まった種から単語の列を作る（大きな置換の入力。中身はフィクスチャにそのまま入る）。
function wordLines(seed, count, wordsPerLine) {
  const words = [
    'alpha', 'beta', 'gamma', 'delta', 'epsilon', 'zeta', 'theta', 'kappa', 'lambda', 'sigma',
    'const', 'let', 'return', 'if', 'else', 'for', 'while', '値', '配列', '関数',
  ];
  let state = seed >>> 0;
  const next = () => {
    // xorshift32
    state ^= state << 13;
    state >>>= 0;
    state ^= state >>> 17;
    state ^= state << 5;
    state >>>= 0;
    return state;
  };
  const lines = [];
  for (let i = 0; i < count; i++) {
    const parts = [];
    for (let j = 0; j < wordsPerLine; j++) {
      parts.push(words[next() % words.length]);
    }
    lines.push(`${'  '.repeat(next() % 3)}${parts.join(' ')};`);
  }
  return lines;
}

function repeatPattern(pattern, length) {
  return pattern.repeat(Math.ceil(length / pattern.length)).slice(0, length);
}

const commonHead = Array.from({ length: 60 }, (_, i) => `// header line ${i + 1}`);
const commonTail = Array.from({ length: 60 }, (_, i) => `// footer line ${i + 1}`);

export const cases = [
  {
    name: 'identical',
    description: '差分 0 件（複数行で同じ内容）',
    original: ['first line', '  second line', 'third line'],
    modified: ['first line', '  second line', 'third line'],
  },
  {
    name: 'identical-single-line',
    description: '1 行どうしで同じ内容（行数が 1 以下で等しいときの早期の戻り）',
    original: ['only line'],
    modified: ['only line'],
  },
  {
    name: 'both-empty',
    description: '左右とも空',
    original: [''],
    modified: [''],
  },
  {
    name: 'original-empty',
    description: '左が空で右に行がある（空の側の早期の戻り）',
    original: [''],
    modified: ['added 1', 'added 2'],
  },
  {
    name: 'modified-empty',
    description: '左に行があり右が空',
    original: ['removed 1', 'removed 2'],
    modified: [''],
  },
  {
    name: 'single-line-change',
    description: '1 行の中の単語の置換',
    original: ['Hello World'],
    modified: ['Hello Rust'],
  },
  {
    name: 'japanese',
    description: '日本語の行の中の置換・追加',
    original: [
      '今日は良い天気です。',
      '明日は雨が降るでしょう。',
      '東京都千代田区丸の内一丁目',
      'ひらがなとカタカナと漢字',
      '全角スペース\u{3000}の前後',
    ],
    modified: [
      '今日は悪い天気でした。',
      '明日は雨が降るでしょう。',
      '東京都中央区銀座一丁目',
      'ひらがなとカタカナと漢字と英字abc',
      '全角スペース の前後',
    ],
  },
  {
    name: 'emoji-surrogates',
    description: '絵文字（サロゲートペア）。上位サロゲートが同じ絵文字どうしの置換、異体字・肌色・国旗・ZWJ の並びを含む',
    original: [
      '\u{1F600} smile face',
      'thumbs \u{1F44D} up',
      'flag \u{1F1EF}\u{1F1F5} jp',
      'family \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} end',
      'same-high \u{1F600}\u{1F601}\u{1F602}',
      'heart \u{2764}\u{FE0F} text',
      '\u{20BB7}野家',
    ],
    modified: [
      '\u{1F603} smile face',
      'thumbs \u{1F44D}\u{1F3FB} up',
      'flag \u{1F1FA}\u{1F1F8} us',
      'family \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F466} end',
      'same-high \u{1F602}\u{1F601}\u{1F600}',
      'heart \u{2764} text',
      '吉野家',
    ],
  },
  {
    name: 'combining-marks',
    description: '結合文字（合成済みの文字との置換、濁点の結合文字）',
    original: ['cafe\u{301}', '\u{304C}', '\u{304B}\u{3099}\u{304D}', '\u{C5}ngstr\u{F6}m', 'n\u{303}o'],
    modified: ['caf\u{E9}', '\u{304B}\u{3099}', '\u{304C}\u{304D}', 'A\u{30A}ngstro\u{308}m', '\u{F1}o'],
  },
  {
    name: 'unusual-separators',
    description:
      'U+2028・U+2029・U+0085・U+FEFF・U+3000・U+00A0。行の区切りにしない。JS の trim は U+0085 を除かず U+FEFF などを除く',
    original: [
      'a\u{2028}b',
      'c\u{2029}d',
      'e\u{85}f',
      '\u{FEFF}g',
      'h',
      '\u{85}i',
      'j\u{2028}',
      '\u{3000}k\u{A0}',
      'l\u{85}',
      'm',
    ],
    modified: [
      'a\u{2029}b',
      'c d',
      'e f',
      'g',
      'h\u{FEFF}',
      'i',
      'j',
      'k',
      'l',
      '\u{2029}m\u{2028}',
    ],
  },
  {
    name: 'bom-in-lines',
    description: '行の先頭・途中の U+FEFF（差分の入力は行なので、モデルの BOM の除去は通らない）',
    original: ['\u{FEFF}first line', 'second\u{FEFF}line', 'third'],
    modified: ['first line', 'second line', '\u{FEFF}third'],
  },
  {
    name: 'whitespace-only',
    description: '空白だけの変更（字下げ・行末の空白・タブとスペース）',
    original: ['function f() {', '  return 1;', '}', 'x = 1;  ', '\tindented', 'same', '   '],
    modified: ['function f() {', '    return 1;', '}', 'x = 1;', '    indented', 'same', ''],
  },
  {
    name: 'whitespace-inner',
    description: '行の中の空白の変更（空白無視でも変更として残る）',
    original: ['a b c', 'foo(bar,baz)', 'x  =  y', '\ta\tb'],
    modified: ['a  b c', 'foo(bar, baz)', 'x = y', '\ta b'],
  },
  {
    name: 'head-tail-change',
    description: '先頭の行と末尾の行の変更',
    original: ['first', 'm1', 'm2', 'm3', 'last'],
    modified: ['FIRST', 'm1', 'm2', 'm3', 'LAST'],
  },
  {
    name: 'insert-head-delete-tail',
    description: '先頭への挿入と末尾の削除',
    original: ['b', 'c', 'd', 'e'],
    modified: ['a', 'b', 'c', 'd'],
  },
  {
    name: 'trailing-newline-added',
    description: '末尾に改行を足す（右の最後に空の行が増える）',
    original: ['a', 'b'],
    modified: ['a', 'b', ''],
  },
  {
    name: 'trailing-newline-removed',
    description: '末尾の改行を消す',
    original: ['a', 'b', ''],
    modified: ['a', 'b'],
  },
  {
    name: 'blank-lines',
    description: '空行の追加と削除（行の対応づけの DP の空行のスコア）',
    original: ['a', '', 'b', 'c', '', '', 'd'],
    modified: ['a', 'b', '', 'c', '', 'd', '', ''],
  },
  {
    name: 'code-js',
    description: '実際のコードに近い複数のハンク',
    original: [
      "import { foo } from './foo';",
      '',
      'export function add(a, b) {',
      '  return a + b;',
      '}',
      '',
      'export function sub(a, b) {',
      '  return a - b;',
      '}',
      '',
      'const table = {',
      '  one: 1,',
      '  two: 2,',
      '};',
      '',
      'console.log(add(1, 2));',
    ],
    modified: [
      "import { foo, bar } from './foo';",
      '',
      'export function add(a, b, c = 0) {',
      '  return a + b + c;',
      '}',
      '',
      'export function mul(a, b) {',
      '  return a * b;',
      '}',
      '',
      'const table = {',
      '  one: 1,',
      '  three: 3,',
      '  two: 2,',
      '};',
      '',
      'console.log(add(1, 2), mul(3, 4));',
    ],
  },
  {
    name: 'word-extension',
    description: 'Monaco のコメントにある例（文字の差分の結合・単語境界への拡張・空白での整列）',
    original: [
      'import { Baz, Bar } from "foo";',
      'import { IBar } from "foo";',
      "import { ITransaction, observableValue, transaction } from 'vs/base/common/observable';",
      'collectBrackets(level + 1, levelPerBracketType);',
    ],
    modified: [
      'import { Baz, Bar, Foo } from "foo";',
      'import { IArr, IBar } from "foo";',
      "import { ITransaction, observableFromEvent, observableValue, transaction } from 'vs/base/common/observable';",
      'collectBrackets(level + 1, levelPerBracket + 1, levelPerBracketType);',
    ],
  },
  {
    name: 'subwords',
    description: 'camelCase の部分語（extendToSubwords のありとなし）',
    original: ['const fooBarBaz = getUserName();', 'camelCaseIdentifierHere', 'XMLHttpRequest2Handler'],
    modified: ['const fooQuxBaz = getUserTitle();', 'camelCaseIdentifierThere', 'XMLHttpResponse3Handler'],
    options: SUBWORD_OPTIONS,
  },
  {
    name: 'short-matches',
    description: '長い変更の間の短い一致（removeShortMatches と removeVeryShortMatchingTextBetweenLongDiffs）',
    original: [
      'The quick brown fox jumps over the lazy dog and runs away quickly into the forest.',
      'aaaa bb cccc dd eeee',
      `shared prefix ${'X'.repeat(70)} ok ${'X'.repeat(46)} end`,
    ],
    modified: [
      'A slow red cat walks under the busy dog and stays here slowly beside the lake.',
      'aaaa xx cccc yy eeee',
      `shared prefix ${'Y'.repeat(70)} ok ${'Y'.repeat(46)} end`,
    ],
  },
  {
    name: 'short-matching-lines',
    description: '変更の間にある、空白を除くと 4 文字以下の一致行（removeVeryShortMatchingLinesBetweenDiffs）',
    original: ['alpha 1', 'alpha 2', 'alpha 3', '}', 'beta 1', 'beta 2', 'beta 3', 'keep'],
    modified: ['gamma 1', 'gamma 2', 'gamma 3', '}', 'delta 1', 'delta 2', 'delta 3', 'keep'],
  },
  {
    name: 'multiline-char-diff',
    description: '段落の折り返し位置が変わる（行をまたぐ文字の差分）',
    original: [
      'Lorem ipsum dolor sit amet, consectetur adipiscing elit,',
      'sed do eiusmod tempor incididunt ut labore et dolore',
      'magna aliqua.',
    ],
    modified: [
      'Lorem ipsum dolor sit amet,',
      'consectetur adipiscing elit, sed do eiusmod tempor',
      'incididunt ut labore et dolore magna aliqua!',
    ],
  },
  {
    name: 'control-chars',
    description: '制御文字（タブ・NUL・DEL・行の中の CR と LF）を含む行',
    original: ['tab\there', 'nul\u{0}x', 'del\u{7F}y', 'cr\rinside'],
    modified: ['tab here', 'nul\u{1}x', 'del y', 'cr\ninside'],
  },
  {
    name: 'lone-surrogates',
    description: '孤立したサロゲートを含む行（フィクスチャでは数の配列で書く）',
    // 孤立したサロゲートは \u{D800} の形では Biome が読めないので、コード単位から作る。
    original: [`a${String.fromCharCode(0xd800)}b`, `${String.fromCharCode(0xdc00)}x`, 'ok \u{1F600}'],
    modified: [`a${String.fromCharCode(0xd801)}b`, 'x', `ok ${String.fromCharCode(0xd83d)}`],
  },
  {
    name: 'large-replace',
    description: '大きな置換（行の対応づけは DP、置換の範囲は 500 文字を超えるので文字は Myers）',
    original: [...commonHead, ...wordLines(1, 120, 6), ...commonTail],
    modified: [...commonHead, ...wordLines(2, 140, 6), ...commonTail],
  },
  {
    name: 'myers-chars-short-modified-odd',
    description: '文字の Myers で右が短く奇数の長さ（Monaco の対角線の下限の偶奇がずれる経路）',
    original: [repeatPattern('0123456789abcdefghij', 600)],
    modified: ['b5e1j'],
  },
  {
    name: 'myers-chars-short-modified-odd-nomatch',
    description: '文字の Myers で右が短く奇数の長さ、共通の文字なし',
    original: [repeatPattern('0123456789', 600)],
    modified: ['vwxyz'],
  },
  {
    name: 'myers-chars-short-original-9',
    description: '文字の Myers で左が 9 文字（Monaco の配列の伸長の境目で未設定の値を読む経路）',
    original: ['a1b2c3d4e'],
    modified: [repeatPattern('abcde12345 ', 600)],
  },
  {
    name: 'myers-chars-short-original-19',
    description: '文字の Myers で左が 19 文字',
    original: ['a1b2c3d4e5f6g7h8i9j'],
    modified: [repeatPattern('jihgfedcba 987654321', 600)],
  },
  {
    name: 'myers-chars-short-original-39',
    description: '文字の Myers で左が 39 文字',
    original: [repeatPattern('Lorem ipsum ', 39)],
    modified: [repeatPattern('dolor sit amet, ', 700)],
  },
  {
    // 行の Myers の 3 つは、長い側の一致しない行を空の行にする。行の対応づけは左右の行の一致だけで決まるので
    // 経路は変わらず、変更の範囲の文字の精緻化（文字の Myers）が軽くなる（テストのビルドでの時間を抑えるため）。
    name: 'myers-lines-short-modified-odd',
    description: '行の Myers で右が 5 行（奇数）',
    generator: {
      original: { lines: 1695, template: '', replace: [{ every: 400, remainder: 3, template: 'common {n}' }] },
      modified: { lines: 5, template: 'common {n}' },
    },
  },
  {
    name: 'myers-lines-short-original-9',
    description: '行の Myers で左が 9 行',
    generator: {
      original: { lines: 9, template: 'line {n}' },
      modified: { lines: 1700, template: '', replace: [{ every: 190, remainder: 7, template: 'line 7' }] },
    },
  },
  {
    name: 'myers-lines-short-original-19',
    description: '行の Myers で左が 19 行',
    generator: {
      original: { lines: 19, template: 'line {n}' },
      modified: { lines: 1700, template: '', replace: [{ every: 97, remainder: 5, template: 'line 5' }] },
    },
  },
  {
    name: 'myers-lines-edits',
    description: '行の Myers（左右で 1,700 行以上）で、散らばった編集',
    generator: {
      original: {
        lines: 1000,
        template: 'entry {n}: value = compute({n}, "original");',
        replace: [{ every: 53, remainder: 0, template: '' }],
      },
      modified: {
        lines: 1000,
        template: 'entry {n}: value = compute({n}, "original");',
        replace: [
          { every: 37, remainder: 1, template: 'entry {n}: value = compute({n} + 1, "changed");' },
          { every: 41, remainder: 2, template: '    entry {n}: value = compute({n}, "original");' },
        ],
      },
    },
  },
  {
    name: 'lines-20k',
    description: '2 万行の 1% の変更（scripts/bench/gen-data.sh の left20k.txt と right20k.txt と同じ）',
    generator: {
      original: { lines: 20000, template: 'Line {n}: Original content for testing large file handling' },
      modified: {
        lines: 20000,
        template: 'Line {n}: Original content for testing large file handling',
        replace: [{ every: 100, remainder: 1, template: 'Line {n}: Modified content for testing large file handling' }],
      },
    },
  },
].map((c) => ({ ...c, options: [...BASE_OPTIONS, ...(c.options ?? [])] }));

// 規則から行を作る。Rust のテスト（diff/tests/fixtures.rs の generate_lines）と同じ規則にすること。
// n を 1 から lines まで進め、replace の中で最初に n % every === remainder になる規則の template を使う。
// どれにも当たらなければ template を使う。template の "{n}" は n の 10 進表記に置き換える。
export function generateLines(spec) {
  const result = [];
  for (let n = 1; n <= spec.lines; n++) {
    const rule = (spec.replace ?? []).find((r) => n % r.every === r.remainder);
    const template = rule ? rule.template : spec.template;
    result.push(template.replaceAll('{n}', String(n)));
  }
  return result;
}
