// Rust 版の Unicode の検出（crates/snipdiff-core/src/unicode）の表と正解を、版を固定した Monaco と UCD から作るツール
// （設計書 8 章）。
//
// 準備: tools/diff-oracle で `npm ci`（monaco-editor@0.54.0 を package-lock.json で固定）。
//
// 使い方（どのディレクトリからでも実行できる。出力先はリポジトリの中に決まっている）:
//   node unicode-oracle.mjs tables <ucd-dir>
//       Monaco の表（InvisibleCharacters と、AmbiguousCharacters の ja）、UCD（<ucd-dir> の UnicodeData.txt・
//       PropList.txt・DerivedCoreProperties.txt）、現行の説明（app/renderer/features/diff/unicode/translations.json）から、
//       core の表（crates/snipdiff-core/src/unicode/tables.rs・translations.rs）と、tests/fixtures/unicode の
//       ucd-invisible.json・translations.json を作り直す。UCD の取得とハッシュの検証は scripts/gen-unicode-tables.sh が
//       行ってから、このコマンドを呼ぶ（直接は呼ばない）。
//   node unicode-oracle.mjs fixtures <dir>   <dir>/highlights.json（Monaco の強調範囲）を作り直す
//   node unicode-oracle.mjs check <dir>      <dir> のフィクスチャが今の Monaco の出力と一致するかを確かめる（違えば終了コード 1）
//
// 強調範囲は、現行のエディタ（DocumentUnicodeHighlighter）と同じく、ワーカーが文書の全体に対して呼ぶ
// UnicodeTextModelHighlighter.computeUnicodeHighlights で作る。ロケールは ja に固定する（設計書 8 章。現行は
// OS の言語に依存する）。includeComments / includeStrings は強調範囲を変えず、描くときにトークンの種類で隠すだけ
// なので、ここでは扱わない（Rust のテストで確かめる）。
//
// 結果は 2 通り出す。monaco は版を固定した Monaco そのままの出力、snipdiff は InvisibleCharacters に UCD の属性
// （General_Category=Cf・Default_Ignorable_Code_Point・Bidi_Control。ucd-invisible.json）を足した出力で、
// Rust 版の製品の出力に当たる。snipdiff は monaco と違うときだけ書く。
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { UnicodeTextModelHighlighter } from 'monaco-editor/esm/vs/editor/common/services/unicodeTextModelHighlighter.js';
import { AmbiguousCharacters, InvisibleCharacters } from 'monaco-editor/esm/vs/base/common/strings.js';
import { PieceTreeTextBufferBuilder } from 'monaco-editor/esm/vs/editor/common/model/pieceTreeTextBuffer/pieceTreeTextBufferBuilder.js';

const repoRoot = fileURLToPath(new URL('../../', import.meta.url));
const monacoDir = fileURLToPath(new URL('./node_modules/monaco-editor/', import.meta.url));
const LOCALES = ['ja'];

const paths = {
  tables: join(repoRoot, 'crates/snipdiff-core/src/unicode/tables.rs'),
  translationsRs: join(repoRoot, 'crates/snipdiff-core/src/unicode/translations.rs'),
  translationsJson: join(repoRoot, 'app/renderer/features/diff/unicode/translations.json'),
  fixtures: join(repoRoot, 'tests/fixtures/unicode'),
};

// ---- Monaco の表 ----

// InvisibleCharacters はロケールごとの一覧を持つが、判定（getData）は全ロケールの和を使う。
const monacoInvisible = new Set(InvisibleCharacters.codePoints);
// AmbiguousCharacters.getInstance は _common に、指定したロケールの表（複数なら共通部分）を重ねる。
const ambiguousJa = AmbiguousCharacters.getInstance(new Set(LOCALES)).confusableDictionary;

function sha256(path) {
  return createHash('sha256').update(readFileSync(path)).digest('hex');
}

function monacoSource() {
  const version = JSON.parse(readFileSync(join(monacoDir, 'package.json'), 'utf8')).version;
  const strings = join(monacoDir, 'esm/vs/base/common/strings.js');
  return { version, stringsSha256: sha256(strings), license: readFileSync(join(monacoDir, 'LICENSE'), 'utf8') };
}

// ---- UCD ----

const UCD_FILES = ['UnicodeData.txt', 'PropList.txt', 'DerivedCoreProperties.txt'];

// PropList.txt・DerivedCoreProperties.txt の「範囲 ; 属性 # 注釈」の行から、属性を持つ文字を集める。
function propertyCodePoints(text, property) {
  const result = new Set();
  for (const line of text.split('\n')) {
    const body = line.split('#')[0].trim();
    if (body === '') {
      continue;
    }
    const [range, name] = body.split(';').map((s) => s.trim());
    if (name !== property) {
      continue;
    }
    const [first, last] = range.split('..').map((hex) => Number.parseInt(hex, 16));
    for (let cp = first; cp <= (last ?? first); cp++) {
      result.add(cp);
    }
  }
  return result;
}

// UnicodeData.txt から、一般カテゴリが Cf の文字と、文字の名前を集める。
// 制御文字（名前が <control>）は Unicode 1.0 の名前（10 番目の欄）を使う。範囲で書かれた文字（CJK 統合漢字など）は、
// 名前の規則（UAX #44 の NR2）がある CJK 統合漢字・互換漢字と西夏文字だけ名前を作る。
function readUnicodeData(text) {
  const cf = new Set();
  const names = new Map();
  let rangeStart = null;
  for (const line of text.split('\n')) {
    if (line === '') {
      continue;
    }
    const fields = line.split(';');
    const cp = Number.parseInt(fields[0], 16);
    const [, name, category] = fields;
    if (name.endsWith(', First>')) {
      rangeStart = cp;
      continue;
    }
    const first = name.endsWith(', Last>') ? rangeStart : cp;
    for (let c = first; c <= cp; c++) {
      if (category === 'Cf') {
        cf.add(c);
      }
      const resolved = resolveName(c, name, fields[10]);
      if (resolved) {
        names.set(c, resolved);
      }
    }
  }
  return { cf, names };
}

function resolveName(cp, name, unicode1Name) {
  if (name === '<control>') {
    return unicode1Name || null;
  }
  if (!name.startsWith('<')) {
    return name;
  }
  const hex = cp.toString(16).toUpperCase().padStart(4, '0');
  if (name.startsWith('<CJK Ideograph')) {
    return `CJK UNIFIED IDEOGRAPH-${hex}`;
  }
  if (name.startsWith('<Tangut Ideograph')) {
    return `TANGUT IDEOGRAPH-${hex}`;
  }
  return null;
}

function readUcd(dir) {
  const read = (file) => readFileSync(join(dir, file), 'utf8');
  const propList = read('PropList.txt');
  const version = /^# PropList-(\d+\.\d+\.\d+)\.txt$/m.exec(propList)?.[1];
  if (!version) {
    throw new Error('PropList.txt の見出しから UCD の版を読めない');
  }
  const { cf, names } = readUnicodeData(read('UnicodeData.txt'));
  const bidiControl = propertyCodePoints(propList, 'Bidi_Control');
  const defaultIgnorable = propertyCodePoints(read('DerivedCoreProperties.txt'), 'Default_Ignorable_Code_Point');
  const visibleFormat = visibleFormatCharacters(propList, cf, names);
  return {
    version,
    files: UCD_FILES.map((file) => ({
      file,
      url: `https://www.unicode.org/Public/${version}/ucd/${file}`,
      sha256: sha256(join(dir, file)),
    })),
    invisible: new Set([...cf, ...defaultIgnorable, ...bidiControl].filter((cp) => !visibleFormat.has(cp))),
    visibleFormat,
    names,
  };
}

// Cf でも、画面には記号として描かれる文字。「不可視文字」と説明すると誤りになり、Monaco の表にも入っていない
// （現行も強調しない）ので、UCD から足す集合から外す（設計書 8 章。依頼者の判断）。
// - Prepended_Concatenation_Mark: 数字の前に置き、後ろの数字の上や下に描く記号（U+0600〜0605・U+06DD など）。
// - エジプト象形文字の配置の制御（Cf のうち名前が EGYPTIAN HIEROGLYPH で始まるもの。U+13430〜1343F）。
function visibleFormatCharacters(propList, cf, names) {
  const egyptian = [...cf].filter((cp) => names.get(cp)?.startsWith('EGYPTIAN HIEROGLYPH '));
  return new Set([...propertyCodePoints(propList, 'Prepended_Concatenation_Mark'), ...egyptian]);
}

// Node が持つ Unicode の属性と、UCD から作った集合を比べる（版が同じときだけ）。生成の誤りに気づくための確認で、
// 結果は生成物に入れない。
function crossCheckWithNode(ucd) {
  if (process.versions.unicode !== ucd.version.replace(/\.0$/, '')) {
    process.stderr.write(`Node の Unicode は ${process.versions.unicode} で UCD ${ucd.version} と違うので、突き合わせを省く\n`);
    return;
  }
  const re = /^[\p{Cf}\p{Default_Ignorable_Code_Point}\p{Bidi_Control}]$/u;
  for (let cp = 0; cp <= 0x10ffff; cp++) {
    const expected = re.test(String.fromCodePoint(cp)) && !ucd.visibleFormat.has(cp);
    if (expected !== ucd.invisible.has(cp)) {
      throw new Error(`U+${cp.toString(16)} の属性が Node と UCD で違う`);
    }
  }
  process.stderr.write(`UCD から作った不可視文字の集合は Node（Unicode ${process.versions.unicode}）の属性と一致した\n`);
}

// ---- 範囲 ----

function toRanges(codePoints) {
  const sorted = [...codePoints].sort((a, b) => a - b);
  const ranges = [];
  for (const cp of sorted) {
    const last = ranges.at(-1);
    if (last && last[1] + 1 === cp) {
      last[1] = cp;
    } else {
      ranges.push([cp, cp]);
    }
  }
  return ranges;
}

function hex(cp) {
  return `0x${cp.toString(16).toUpperCase().padStart(4, '0')}`;
}

// ---- Rust の文字列 ----

// 生成した Rust のソースには、不可視の文字・結合文字・ASCII と取り違えやすい文字を生で書かず、\u{...} で書く
// （読んで確かめやすくするため。双方向の書式制御文字は rustc の text_direction_codepoint_in_literal で拒まれもする）。
// 日本語の文中の全角の記号（U+3000 以降の紛らわしい文字）はそのまま書く。
function needsEscape(cp, ucdInvisible) {
  if (cp < 0x20 || (cp >= 0x7f && cp <= 0x9f)) {
    return true;
  }
  if (monacoInvisible.has(cp) || ucdInvisible.has(cp)) {
    return true;
  }
  if (ambiguousJa.has(cp) && cp < 0x3000) {
    return true;
  }
  return /[\p{M}\p{Zl}\p{Zp}]/u.test(String.fromCodePoint(cp)) || (cp !== 0x20 && /\p{Zs}/u.test(String.fromCodePoint(cp)));
}

function rustString(text, ucdInvisible) {
  let out = '"';
  for (const ch of text) {
    const cp = ch.codePointAt(0);
    if (ch === '\\') {
      out += '\\\\';
    } else if (ch === '"') {
      out += '\\"';
    } else if (ch === '\n') {
      out += '\\n';
    } else if (needsEscape(cp, ucdInvisible)) {
      out += `\\u{${cp.toString(16).toUpperCase()}}`;
    } else {
      out += ch;
    }
  }
  return `${out}"`;
}

function rustOption(text, ucdInvisible) {
  return text === undefined ? 'None' : `Some(${rustString(text, ucdInvisible)})`;
}

// rustfmt は 10 文字以下の要素を 1 行に詰める。範囲や組を [u32; 2] の配列にすると 1 要素 1 行になるので、
// 平らな u32 の列にし、読む側で as_chunks::<2>() にする。
function flatArray(values) {
  return `&[${values.map(hex).join(', ')}]`;
}

function commentLines(text) {
  return text
    .trimEnd()
    .split('\n')
    .map((line) => `//! ${line}`.trimEnd());
}

// UCD のファイルの見出しが示す使用許諾（https://www.unicode.org/license.txt の Unicode License v3）。
// 配布元の license.txt は年ごとに著作権の年が変わり、ハッシュで固定できないので、UCD 17.0.0 の時点の文面をここに持つ。
const UNICODE_LICENSE = `UNICODE LICENSE V3

COPYRIGHT AND PERMISSION NOTICE

Copyright © 1991-2025 Unicode, Inc.

NOTICE TO USER: Carefully read the following legal agreement. BY
DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder.
`;

// Monaco の制御文字（viewLineRenderer.js の isControlCharacter）。説明の定型文の名前を引くために、名前の表に入れる。
function isMonacoControlCharacter(cp) {
  return (
    (cp < 0x20 && cp !== 0x09) ||
    cp === 0x7f ||
    (cp >= 0x202a && cp <= 0x202e) ||
    (cp >= 0x2066 && cp <= 0x2069) ||
    (cp >= 0x200e && cp <= 0x200f) ||
    cp === 0x061c
  );
}

function buildTablesRs(ucd, monaco) {
  // 説明の定型文で名前を出すのは、検出しうる文字（不可視・紛らわしい・制御文字）だけ。全文字の名前は大きいので持たない。
  const nameTargets = new Set([...monacoInvisible, ...ucd.invisible, ...ambiguousJa.keys()]);
  for (let cp = 0; cp <= 0x7f; cp++) {
    if (isMonacoControlCharacter(cp)) {
      nameTargets.add(cp);
    }
  }
  const named = [...nameTargets].filter((cp) => ucd.names.has(cp)).sort((a, b) => a - b);
  let nameEnd = 0;
  const nameIndex = [];
  const nameLines = [];
  for (const cp of named) {
    const name = ucd.names.get(cp);
    // 名前は NAMES の 1 行に書き、Rust の文字列の行の継続（\ と改行）でつなぐので、前後の空白と \ を含まないこと。
    if (!/^[A-Z0-9][A-Z0-9 ()-]*[A-Z0-9)]$/.test(name)) {
      throw new Error(`U+${cp.toString(16)} の名前に想定外の文字がある: ${name}`);
    }
    nameEnd += name.length;
    nameIndex.push(cp, nameEnd);
    nameLines.push(name);
  }
  const ambiguousPairs = [...ambiguousJa.entries()].sort((a, b) => a[0] - b[0]).flat();

  const lines = [
    '//! Unicode の検出と説明に使う表（設計書 8 章）。',
    '//!',
    '//! scripts/gen-unicode-tables.sh で生成した。手で書き換えない。',
    '//!',
    '//! 出典:',
    `//! - monaco-editor ${monaco.version} の esm/vs/base/common/strings.js（sha256: ${monaco.stringsSha256}）の`,
    `//!   \`InvisibleCharacters\` と \`AmbiguousCharacters\`（ロケール ${LOCALES.join(', ')}）`,
    `//! - UCD ${ucd.version}`,
    ...ucd.files.map((f) => `//!   - <${f.url}>（sha256: ${f.sha256}）`),
    '//!',
    `//! monaco-editor の使用許諾（MIT）:`,
    '//!',
    ...commentLines(monaco.license),
    '//!',
    '//! UCD の使用許諾:',
    '//!',
    ...commentLines(UNICODE_LICENSE),
    '',
    '/// 表の生成元の UCD の版（使用許諾の表示などに使う）。',
    `pub const UCD_VERSION: &str = "${ucd.version}";`,
    '',
    '/// 表の生成元の monaco-editor の版。',
    `pub const MONACO_VERSION: &str = "${monaco.version}";`,
    '',
    '/// Monaco の `InvisibleCharacters`（全ロケールの和）。閉区間の範囲（始まり, 終わり）を昇順に平らに並べる。',
    `pub(super) static MONACO_INVISIBLE: &[u32] = ${flatArray(toRanges(monacoInvisible).flat())};`,
    '',
    '/// UCD の `General_Category=Cf`・`Default_Ignorable_Code_Point`・`Bidi_Control` の和から、記号として描かれる書式制御文字',
    '/// （`Prepended_Concatenation_Mark` とエジプト象形文字の配置の制御）を除いたもの。閉区間の範囲（始まり, 終わり）を',
    '/// 昇順に平らに並べる。',
    `pub(super) static UCD_INVISIBLE: &[u32] = ${flatArray(toRanges(ucd.invisible).flat())};`,
    '',
    `/// Monaco の \`AmbiguousCharacters\`（_common に ${LOCALES.join(', ')} を重ねたもの）。（文字, 取り違えやすい文字）の組を、`,
    '/// 文字の昇順に平らに並べる。',
    `pub(super) static AMBIGUOUS: &[u32] = ${flatArray(ambiguousPairs)};`,
    '',
    '/// 文字の名前の索引。（文字, `NAMES` の中の名前の終わりの位置）の組を、文字の昇順に平らに並べる。',
    '/// 名前は次の組の終わりの位置（先頭は 0）から始まる。',
    `pub(super) static NAME_ENDS: &[u32] = ${flatArray(nameIndex)};`,
    '',
    '/// 文字の名前（UnicodeData.txt。制御文字は Unicode 1.0 の名前）を区切らずにつないだもの。',
    'pub(super) static NAMES: &str = "\\',
    ...nameLines.map((name) => `    ${name}\\`),
    '";',
    '',
  ];
  return {
    text: lines.join('\n'),
    stats: {
      monacoInvisible: monacoInvisible.size,
      ucdInvisible: ucd.invisible.size,
      ambiguous: ambiguousJa.size,
      names: named.length,
      nameBytes: nameEnd,
    },
  };
}

const CATEGORIES = { ambiguous: 'Ambiguous', invisible: 'Invisible', control: 'Control' };

function codePointOfKey(key) {
  return Number.parseInt(key.slice(2), 16);
}

function buildTranslationsRs(translations, ucdInvisible) {
  const entries = Object.entries(translations).sort(([a], [b]) => codePointOfKey(a) - codePointOfKey(b));
  const lines = [
    '//! 現行の説明（app/renderer/features/diff/unicode/translations.json）を写したもの（設計書 8 章）。',
    '//!',
    '//! scripts/gen-unicode-tables.sh で生成した。手で書き換えない。',
    '',
    'use super::describe::{Category, Translation};',
    '',
    '/// 文字の昇順。',
    'pub(super) static TRANSLATIONS: &[Translation] = &[',
  ];
  for (const [key, t] of entries) {
    const cp = codePointOfKey(key);
    if (String.fromCodePoint(cp) !== t.char) {
      throw new Error(`${key} の char が文字コードと合わない`);
    }
    const category = CATEGORIES[t.category];
    if (!category) {
      throw new Error(`${key} の category が想定外: ${t.category}`);
    }
    const s = (text) => rustString(text, ucdInvisible);
    const o = (text) => rustOption(text, ucdInvisible);
    lines.push(
      '    Translation {',
      `        code_point: ${hex(cp)},`,
      `        name: ${s(t.name)},`,
      `        category: Category::${category},`,
      `        similar: &[${(t.similar ?? []).map(s).join(', ')}],`,
      `        description: ${s(t.description)},`,
      `        risk: ${o(t.risk)},`,
      `        example: ${o(t.example)},`,
      `        note: ${o(t.note)},`,
      `        action: ${o(t.action)},`,
      '    },',
    );
  }
  lines.push('];', '');
  return lines.join('\n');
}

function commandTables(ucdDir) {
  const ucd = readUcd(ucdDir);
  crossCheckWithNode(ucd);
  const monaco = monacoSource();
  for (const cp of [0x20, 0x0a, 0x09]) {
    // Monaco は空白・改行・タブを不可視文字として強調しない（isAllowedInvisibleCharacter）。Rust 側も同じ文字を
    // 除いているが、表に入っていないことも確かめておく。
    if (monacoInvisible.has(cp) || ucd.invisible.has(cp)) {
      throw new Error(`U+${cp.toString(16)} が不可視文字の表に入っている`);
    }
  }
  const translationsText = readFileSync(paths.translationsJson, 'utf8');
  const translations = JSON.parse(translationsText);

  const tables = buildTablesRs(ucd, monaco);
  mkdirSync(join(repoRoot, 'crates/snipdiff-core/src/unicode'), { recursive: true });
  writeFileSync(paths.tables, tables.text);
  writeFileSync(paths.translationsRs, buildTranslationsRs(translations, ucd.invisible));

  mkdirSync(paths.fixtures, { recursive: true });
  writeJson(join(paths.fixtures, 'ucd-invisible.json'), {
    description:
      'UCD の General_Category=Cf・Default_Ignorable_Code_Point・Bidi_Control の和から、記号として描かれる書式制御文字（Prepended_Concatenation_Mark とエジプト象形文字の配置の制御）を除いたもの（閉区間の範囲）。unicode-oracle.mjs の fixtures が Monaco の InvisibleCharacters に足し、Rust のテストが tables.rs と比べる',
    ucdVersion: ucd.version,
    files: ucd.files,
    ranges: toRanges(ucd.invisible),
  });
  // 現行の説明を凍結した写し。Electron 版（app/）を消した後も、Rust のテストが現行と同じ説明かを確かめられるように
  // する。check が app/ の元のファイルと同じかを確かめる。
  writeFileSync(join(paths.fixtures, 'translations.json'), translationsText);

  const s = tables.stats;
  process.stderr.write(
    `作った: ${relative(repoRoot, paths.tables)}（Monaco の不可視 ${s.monacoInvisible} 文字、UCD の不可視 ${s.ucdInvisible} 文字、` +
      `紛らわしい ${s.ambiguous} 文字、名前 ${s.names} 件 ${s.nameBytes} バイト）、${relative(repoRoot, paths.translationsRs)}` +
      `（${Object.keys(translations).length} 文字）\n`,
  );
}

// ---- 強調範囲 ----

// 入力は LF だけで書く（Rust 側は貼り付けの時点で LF にそろえたテキストを受け取るため）。不可視の文字・紛らわしい文字は
// ソースに生で書かず、\u で書く。
const cases = [
  {
    name: 'japanese-prose',
    description:
      '日本語の文。全角記号・全角スペース・全角英数字。ja の表では全角の ！，１； も紛らわしい文字だが、ASCII を含まない日本語の単語の中では強調しない',
    text: [
      'これは日本語の文です。全角スペース　を含みます。',
      '注意：「括弧」や（丸括弧）、！？，．；：１２３も使います。',
      '単語の間の全角記号：key：value と x＝１ と １２３abc',
      '半角カナ ｱｲｳ と 全角英字 ＡＢＣ と ｘ',
      '日本​語の間のゼロ幅スペースと、abc​def の間のゼロ幅スペース',
      '文末の全角スペース　',
      '　行頭の全角スペース',
      'ﾃｽﾄ！ と test！ と テスト!',
    ].join('\n'),
  },
  {
    name: 'trojan-source',
    description: 'Trojan Source（CVE-2021-42574）の双方向の書式制御文字。U+202A〜202E・U+2066〜2069 と LRM・RLM・ALM',
    text: [
      '/*‮ } ⁦if (isAdmin)⁩ ⁦ begin admins only */',
      'if (accessLevel != "user‮ ⁦// Check if admin⁩ ⁦") {',
      '‪a‫b‬c‭d‮e',
      '⁦a⁧b⁨c⁩d',
      'x‎y‏z؜w',
      '日本語‮語本日',
    ].join('\n'),
  },
  {
    name: 'invisible',
    description: 'ゼロ幅の文字・特殊な空白・制御文字・タグなど、Monaco の InvisibleCharacters の文字',
    text: [
      'abc​def‌ghi‍jkl⁠mno',
      'NBSP: , soft­hyphen, CGJ x͏y, Mongolian ᠎ vowel',
      'en quad em quad         ',
      'narrow nbsp medium math ideographic　space',
      'Hangul ᅟᅠ ㅤ ﾠ Khmer ឴឵',
      'VS a︀ b️ braille⠀blank',
      'mid﻿bom',
      'vt\u000Bff\u000Cdel\u007F',
      'nul\u0000bel\u0007bs\u0008esc\u001B',
      'interlinear ￹a￺b￻c object￼replacement',
      'tags x\u{E0001}y x\u{E0020}\u{E007F}y',
      'tag at the end x\u{E0001}',
    ].join('\n'),
  },
  {
    name: 'homoglyphs',
    description: 'キリル文字・ギリシャ文字・記号の紛らわしい文字。ASCII と混ざった単語は強調し、ASCII を含まない単語は強調しない',
    text: [
      'gооgle.com',
      'pаypаl.com',
      'АВЕ аео ѕіј',
      'Москва is a Cyrillic word',
      'соре has only confusable letters',
      'Αlpha αβγ ορ κτ Οmega',
      'math 1 − 1, 2 × 3, ﬁle, ﬀ',
      'fullwidth Ａｂｃ ｘ',
      'x\u{1D400}y \u{1D400}',
      'LS PS NEL\u0085end',
    ].join('\n'),
  },
  {
    name: 'emoji',
    description: '絵文字（サロゲートペア）。行末の絵文字、ZWJ の並び、異体字セレクター、肌の色、国旗、タグの並び、キーキャップ',
    text: [
      '\u{1F600} smile \u{1F600}',
      'thumbs \u{1F44D}\u{1F3FD} family \u{1F468}‍\u{1F469}‍\u{1F467} heart ❤️',
      'flag \u{1F1EF}\u{1F1F5} keycap 1️⃣',
      'england \u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}',
      'a\u{1F600}',
      '\u{1F600}',
      'x\u{1F100}y',
    ].join('\n'),
  },
  {
    name: 'combining',
    description: '結合文字。結合文字が紛らわしい文字の表に入る場合と入らない場合、行頭の結合文字',
    text: ['é café ä', 'ñ o̸ x⃝', '́ at the start', 'ｶﾞ ｶﾞ', 'Å Å'].join('\n'),
  },
  {
    name: 'bom',
    description:
      '先頭の U+FEFF（BOM）は Monaco がモデルを作るときに取り除くので、強調しない（1 行目の列も BOM の分ずれる）。行の途中と 2 行目以降の行頭の U+FEFF は強調する',
    text: '﻿first line with а\nsecond﻿line\n﻿third',
  },
  {
    name: 'bom-twice',
    description: '取り除くのは先頭の 1 つだけ',
    text: '﻿﻿a',
  },
  {
    name: 'bom-only',
    description: 'BOM だけの文書',
    text: '﻿',
  },
  {
    name: 'comments-and-strings',
    description: 'コメントと文字列の中の文字。強調範囲は Plain Text と同じで、includeComments / includeStrings は描くときに隠すだけ',
    text: [
      '// コメントの中の​ゼロ幅スペースと аbc',
      'const s = "文字列の中の NBSP と о";',
      "/* ブロックコメント ‮ */ let x = 'с';",
      'const t = `テンプレート　文字列`;',
    ].join('\n'),
  },
  {
    name: 'words-and-numbers',
    description: '単語の判定（getWordAtText）。数の正規表現、区切り文字、15 単位を超える単語、全角の記号の前後',
    text: [
      '-1.5а 3.14xа .5а 1.а',
      'abcdefghijklmnopqrstuvwxyz0123456789аxyz',
      '日本語日本語日本語日本語日本語日本語日本語！日本語',
      'x！ ！x ！',
      'snake_caseа kebab-caseа dot.caseа',
    ].join('\n'),
  },
  {
    name: 'long-lines',
    description: '1,000 単位を超える行（getWordAtText は位置の前後 500 単位を切り出して探す）',
    text: [
      `${'a'.repeat(1200)}а${'b'.repeat(300)}`,
      `${'日'.repeat(600)}，${'日'.repeat(600)}`,
      `${'x'.repeat(498)}а${'y'.repeat(600)}`,
      `а${'z'.repeat(1500)}`,
      `${'q'.repeat(1100)} а`,
    ].join('\n'),
    // nonBasicASCII は日本語の行の 1,200 文字をすべて強調するだけで、窓の確かめにならないので外す。
    optionSets: [
      { invisibleCharacters: true, ambiguousCharacters: true, nonBasicASCII: false },
      { invisibleCharacters: true, ambiguousCharacters: false, nonBasicASCII: false },
      { invisibleCharacters: false, ambiguousCharacters: true, nonBasicASCII: false },
    ],
  },
  {
    name: 'lone-surrogates',
    description: '孤立サロゲート。Monaco は UTF-16 の単位ごとに照合し、上位サロゲートで終わる範囲を 1 単位広げる',
    text: 'a\uD800b\n\uDC00\nx\uD83D\n\uD83D😀\n󠀁\uDB40\nx󠀁',
  },
  {
    name: 'ucd-only',
    description: 'Monaco の表になく、UCD の属性（Cf・Default_Ignorable_Code_Point）で足す文字。記号として描かれる U+0600・U+06DD・U+13430 は足さない（Monaco と同じく強調しない）',
    text: [
      'a᠏b',
      'x￹y￺z￻w',
      '؀123 a۝b',
      'x\u{E0080}y x\u{E01F0}y',
      'x\u{1BCA0}y',
      '日本￹語',
      'x\u{13430}y',
    ].join('\n'),
  },
  {
    name: 'many',
    description: '強調が 1,000 件に達した後にもう 1 件見つけると、Monaco はそこで止めて hasMore を立てる（エディタは 1 つも描かない）',
    repeat: { text: 'a​b а\n', times: 600 },
    optionSets: [{ invisibleCharacters: true, ambiguousCharacters: true, nonBasicASCII: false }],
  },
];

const OPTION_SETS = [
  { invisibleCharacters: true, ambiguousCharacters: true, nonBasicASCII: false },
  { invisibleCharacters: true, ambiguousCharacters: false, nonBasicASCII: false },
  { invisibleCharacters: false, ambiguousCharacters: true, nonBasicASCII: false },
  { invisibleCharacters: true, ambiguousCharacters: true, nonBasicASCII: true },
];

const KINDS = ['ambiguous', 'invisible', 'nonBasicAscii'];

function caseText(c) {
  return c.repeat ? c.repeat.text.repeat(c.repeat.times) : c.text;
}

// TextModel.setValue と同じ手順で、テキストバッファを作る（oracle.mjs の setValueResult と同じ）。
// 強調はワーカーが持つ写しのモデルで計算するが、写しの行はこのバッファの行（BOM を除いたもの）と同じ。
function createModel(text) {
  const builder = new PieceTreeTextBufferBuilder();
  builder.acceptChunk(text);
  const { textBuffer } = builder.finish().create(1 /* DefaultEndOfLine.LF */);
  return {
    bom: textBuffer.getBOM(),
    model: {
      getLineCount: () => textBuffer.getLineCount(),
      getLineContent: (lineNumber) => textBuffer.getLineContent(lineNumber),
    },
  };
}

function highlight(model, optionSet) {
  const options = { ...optionSet, includeComments: true, includeStrings: true, allowedCodePoints: [], allowedLocales: LOCALES };
  const result = UnicodeTextModelHighlighter.computeUnicodeHighlights(model, options);
  return {
    hasMore: result.hasMore,
    ambiguousCharacterCount: result.ambiguousCharacterCount,
    invisibleCharacterCount: result.invisibleCharacterCount,
    nonBasicAsciiCharacterCount: result.nonBasicAsciiCharacterCount,
    // [行, 開始の列, 終わりの列（含まない）, 種類]。行と列は 1 始まり、列は UTF-16 の単位。
    ranges: result.ranges.map((r) => {
      const text = model.getLineContent(r.startLineNumber).substring(r.startColumn - 1, r.endColumn - 1);
      const reason = UnicodeTextModelHighlighter.computeUnicodeHighlightReason(text, options);
      return [r.startLineNumber, r.startColumn, r.endColumn, KINDS[reason.kind]];
    }),
  };
}

// InvisibleCharacters の判定は static の _data（全ロケールの和の Set）を引くので、その間だけ差し替える。
function withUcdInvisible(ucdRanges, f) {
  const original = InvisibleCharacters._data;
  const extended = new Set(monacoInvisible);
  for (const [first, last] of ucdRanges) {
    for (let cp = first; cp <= last; cp++) {
      extended.add(cp);
    }
  }
  InvisibleCharacters._data = extended;
  try {
    return f();
  } finally {
    InvisibleCharacters._data = original;
  }
}

function buildHighlightsFixture(dir) {
  const ucd = JSON.parse(readFileSync(join(dir, 'ucd-invisible.json'), 'utf8'));
  const monaco = monacoSource();
  return {
    description:
      `monaco-editor ${monaco.version} の UnicodeTextModelHighlighter.computeUnicodeHighlights の出力（ロケール ${LOCALES.join(', ')}）。` +
      'ranges は [行, 開始の列, 終わりの列（含まない）, 種類]。行と列は 1 始まりの UTF-16 の列で、Monaco のモデル（先頭の BOM を除いたテキスト）の位置。' +
      'bom は Monaco がモデルを作るときに取り除いた先頭の BOM。' +
      `snipdiff は InvisibleCharacters に ucd-invisible.json（UCD ${ucd.ucdVersion}）を足した出力で、monaco と違うときだけ書く`,
    cases: cases.map((c) => {
      const text = caseText(c);
      const { bom, model } = createModel(text);
      return {
        name: c.name,
        description: c.description,
        ...(c.repeat ? { repeat: { text: c.repeat.text, times: c.repeat.times } } : { text: encodeText(text) }),
        bom,
        results: (c.optionSets ?? OPTION_SETS).map((options) => {
          const stock = highlight(model, options);
          const extended = withUcdInvisible(ucd.ranges, () => highlight(model, options));
          return { options, monaco: stock, ...(isDeepStrictEqual(stock, extended) ? {} : { snipdiff: extended }) };
        }),
      };
    }),
  };
}

// ---- JSON の書き出し（oracle.mjs と同じ形） ----

// 孤立したサロゲートを含む文字列は、UTF-16 のコードユニットの配列で書く（serde_json が String にできないため）。
function encodeText(text) {
  if (text.isWellFormed()) {
    return text;
  }
  return Array.from({ length: text.length }, (_, i) => text.charCodeAt(i));
}

// 見えない文字・紛らわしい文字・結合文字は \u でエスケープして、フィクスチャを読んで確かめやすくする。
const ESCAPE_RE =
  /[\u{7F}-\u{A0}\u{AD}\u{2000}-\u{200F}\u{2028}-\u{202F}\u{205F}-\u{206F}\u{3000}\u{FEFF}\u{FFF0}-\u{FFFF}\p{M}\p{Cf}\p{Default_Ignorable_Code_Point}]/gu;

function jsonString(s) {
  const escaped = JSON.stringify(s).replace(ESCAPE_RE, escapeUnits);
  // ASCII と取り違えやすい文字（U+3000 より前のもの。全角の記号は日本語の文で読めるよう残す）もエスケープする。
  return escaped.replace(/[\u{80}-\u{10FFFF}]/gu, (ch) => (ambiguousJa.has(ch.codePointAt(0)) && ch.codePointAt(0) < 0x3000 ? escapeUnits(ch) : ch));
}

function escapeUnits(ch) {
  return Array.from({ length: ch.length }, (_, i) => `\\u${ch.charCodeAt(i).toString(16).padStart(4, '0')}`).join('');
}

// 範囲 1 件・数の配列は 1 行に、文字列の配列は 1 要素 1 行に書き、レビューで差分を読みやすくする。
function formatJson(value, indent = '') {
  const inner = `${indent}  `;
  if (typeof value === 'string') {
    return jsonString(value);
  }
  if (Array.isArray(value)) {
    if (value.length === 0) {
      return '[]';
    }
    if (value.every((v) => typeof v !== 'object' || v === null) && value.some((v) => typeof v !== 'string')) {
      return compactJson(value);
    }
    return `[\n${value.map((v) => inner + formatJson(v, inner)).join(',\n')}\n${indent}]`;
  }
  if (value && typeof value === 'object') {
    if ('invisibleCharacters' in value) {
      return compactJson(value);
    }
    const entries = Object.entries(value);
    return `{\n${entries.map(([k, v]) => `${inner}${JSON.stringify(k)}: ${formatJson(v, inner)}`).join(',\n')}\n${indent}}`;
  }
  return JSON.stringify(value);
}

function compactJson(value) {
  if (typeof value === 'string') {
    return jsonString(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map(compactJson).join(',')}]`;
  }
  if (value && typeof value === 'object') {
    return `{${Object.entries(value)
      .map(([k, v]) => `${JSON.stringify(k)}:${compactJson(v)}`)
      .join(',')}}`;
  }
  return JSON.stringify(value);
}

function writeJson(path, value) {
  writeFileSync(path, `${formatJson(value)}\n`);
}

// ---- コマンド ----

function commandFixtures(dir) {
  mkdirSync(dir, { recursive: true });
  const fixture = buildHighlightsFixture(dir);
  writeJson(join(dir, 'highlights.json'), fixture);
  const results = fixture.cases.reduce((n, c) => n + c.results.length, 0);
  process.stderr.write(`highlights.json を書いた（${fixture.cases.length} 件の入力、${results} 件の結果）\n`);
}

function commandCheck(dir) {
  let failed = 0;
  let actual;
  try {
    actual = JSON.parse(readFileSync(join(dir, 'highlights.json'), 'utf8'));
  } catch (error) {
    process.stderr.write(`highlights.json: 読めない（${error.message}）\n`);
    failed++;
  }
  if (actual && !isDeepStrictEqual(actual, JSON.parse(JSON.stringify(buildHighlightsFixture(dir))))) {
    process.stderr.write('highlights.json: Monaco の今の出力と違う。node unicode-oracle.mjs fixtures で作り直す\n');
    failed++;
  }
  // 凍結した説明の写しが、Electron 版の元のファイルと同じか（元のファイルがある間だけ確かめられる）。
  if (existsSync(paths.translationsJson)) {
    if (readFileSync(paths.translationsJson, 'utf8') !== readFileSync(join(dir, 'translations.json'), 'utf8')) {
      process.stderr.write('translations.json: app/ の元のファイルと違う。scripts/gen-unicode-tables.sh で作り直す\n');
      failed++;
    }
  }
  if (failed > 0) {
    process.exitCode = 1;
  } else {
    process.stderr.write('フィクスチャはすべて最新\n');
  }
}

const [command, dir] = process.argv.slice(2);
switch (command) {
  case 'tables':
    commandTables(dir);
    break;
  case 'fixtures':
    commandFixtures(dir);
    break;
  case 'check':
    commandCheck(dir);
    break;
  default:
    process.stderr.write('使い方: node unicode-oracle.mjs tables <ucd-dir> | fixtures <dir> | check <dir>\n');
    process.exitCode = 2;
}
