// Rust 版の差分エンジン（crates/snipdiff-core/src/diff）の正解を、版を固定した Monaco から作るツール。
//
// 準備: tools/diff-oracle で `npm ci`（monaco-editor@0.54.0 と diff@8.0.2 を package-lock.json で固定）。
// Electron 版のリポジトリの node_modules には頼らない（Electron 版を消した後も動かすため）。
// diff（jsdiff）は Compact の文字範囲（crates/snipdiff-core/src/diff/compact.rs）の正解に使う。
//
// 使い方（tools/diff-oracle で実行する）:
//   node oracle.mjs fixtures <dir>  <dir>/lines/*.json（cases.mjs の入力）、algorithms.json、eol.json、js-math.json を作り直す
//   node oracle.mjs check <dir>     <dir> のフィクスチャが今の Monaco の出力と一致するかを確かめる（違えば終了コード 1）
//   node oracle.mjs diff            標準入力の {"cases":[{"original","modified","options"}]} の差分を標準出力へ書く
//                                   （Rust のランダム入力の突き合わせ試験が使う）
//   node oracle.mjs compact-fixtures <dir>  <dir>/*.json（compact-cases.mjs の入力の Compact の装飾）を作り直す
//   node oracle.mjs compact-check <dir>     <dir> の Compact のフィクスチャが今の出力と一致するかを確かめる
//   node oracle.mjs compact         標準入力の {"cases":[...]}（diff と同じ形）の差分と Compact の装飾を標準出力へ書く
//
// 差分の設定は現行の差分エディタ（app/renderer/features/diff/components/ComparisonPanel.tsx）と同じにし、
// 時間切れだけをなくす: maxComputationTimeMs=0、computeMoves=false（showMoves の既定）、
// extendToSubwords=false（差分エディタは渡さない）。ignoreTrimWhitespace は両方を出す。
import { readFileSync, writeFileSync, mkdirSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { diffChars } from 'diff';
import { Position } from 'monaco-editor/esm/vs/editor/common/core/position.js';
import { Range } from 'monaco-editor/esm/vs/editor/common/core/range.js';
import { DynamicProgrammingDiffing } from 'monaco-editor/esm/vs/editor/common/diff/defaultLinesDiffComputer/algorithms/dynamicProgrammingDiffing.js';
import { MyersDiffAlgorithm } from 'monaco-editor/esm/vs/editor/common/diff/defaultLinesDiffComputer/algorithms/myersDiffAlgorithm.js';
import { DefaultLinesDiffComputer } from 'monaco-editor/esm/vs/editor/common/diff/defaultLinesDiffComputer/defaultLinesDiffComputer.js';
import {
  DetailedLineRangeMapping,
  RangeMapping,
} from 'monaco-editor/esm/vs/editor/common/diff/rangeMapping.js';
import { PieceTreeTextBufferBuilder } from 'monaco-editor/esm/vs/editor/common/model/pieceTreeTextBuffer/pieceTreeTextBufferBuilder.js';
import { TextModel } from 'monaco-editor/esm/vs/editor/common/model/textModel.js';
import { errorHandler } from 'monaco-editor/esm/vs/base/common/errors.js';
import { cases, generateLines } from './cases.mjs';
import { compactCases } from './compact-cases.mjs';

// ---- 差分 ----

// Monaco の内部の検査（assertFn）は、失敗しても例外を投げずに onUnexpectedError へ知らせ、結果はそのまま返す。
// 既定の処理は setTimeout の中で投げ直してプロセスを落とすので、ここで受け止めて結果に印を付ける。
// エディタでも結果はそのまま表示されるので、正解としては Monaco が返した結果を使う。
let unexpectedErrors = [];
errorHandler.unexpectedErrorHandler = (error) => {
  unexpectedErrors.push(String(error));
};

function runMonacoDiff(original, modified, options) {
  unexpectedErrors = [];
  const result = new DefaultLinesDiffComputer().computeDiff(original, modified, {
    ignoreTrimWhitespace: options.ignoreTrimWhitespace,
    maxComputationTimeMs: 0,
    computeMoves: false,
    extendToSubwords: options.extendToSubwords ?? false,
  });
  return { result, assertionFailures: unexpectedErrors };
}

function computeDiff(original, modified, options) {
  const { result, assertionFailures } = runMonacoDiff(original, modified, options);
  return diffJson(result, assertionFailures);
}

function diffJson(result, assertionFailures) {
  return {
    ...(assertionFailures.length > 0 ? { monacoAssertionFailed: assertionFailures } : {}),
    hitTimeout: result.hitTimeout,
    // editorWebWorker.js の getLineChanges と同じ並び（行は 1 始まり、列は UTF-16 の 1 始まり）
    changes: result.changes.map((c) => ({
      original: [c.original.startLineNumber, c.original.endLineNumberExclusive],
      modified: [c.modified.startLineNumber, c.modified.endLineNumberExclusive],
      innerChanges: c.innerChanges
        ? c.innerChanges.map((m) => [
            m.originalRange.startLineNumber,
            m.originalRange.startColumn,
            m.originalRange.endLineNumber,
            m.originalRange.endColumn,
            m.modifiedRange.startLineNumber,
            m.modifiedRange.startColumn,
            m.modifiedRange.endLineNumber,
            m.modifiedRange.endColumn,
          ])
        : null,
    })),
  };
}

// 行は文字列か、UTF-16 のコードユニットの配列（孤立したサロゲートを含む行）で受け渡す。
// serde_json は孤立したサロゲートの \u エスケープを String にできないため。
function decodeLine(line) {
  return typeof line === 'string' ? line : String.fromCharCode(...line);
}

function encodeLine(line) {
  if (line.isWellFormed()) {
    return line;
  }
  return Array.from({ length: line.length }, (_, i) => line.charCodeAt(i));
}

function resolveInput(c) {
  if (c.generator) {
    return {
      original: generateLines(c.generator.original),
      modified: generateLines(c.generator.modified),
    };
  }
  return { original: c.original, modified: c.modified };
}

function buildLinesFixture(c) {
  const { original, modified } = resolveInput(c);
  return {
    description: c.description,
    input: c.generator
      ? { generator: c.generator }
      : { original: original.map(encodeLine), modified: modified.map(encodeLine) },
    results: c.options.map((options) => ({ options, ...computeDiff(original, modified, options) })),
  };
}

// ---- アルゴリズム単体（Myers と DP） ----

// 差分の全体の出力では、後段の結合（removeShortMatches など）で Myers の細かい経路の違いが見えなくなる。
// そこで Myers と DP の生の出力も比べる。特に Monaco の Myers は、片方の列が短いときに対角線の範囲の偶奇がずれ、
// 伸長前の配列の外（undefined）を読んで NaN の経路を作ることがある。その経路も同じに再現できているかを確かめる。
// 列は xorshift32 の乱数から作る（Rust のテストも同じ規則で作り直す。algorithmSequences を見る）。
const algorithmCases = [
  { algorithm: 'myers', seed: 1, len1: 9, len2: 600, alphabet: 3 },
  { algorithm: 'myers', seed: 2, len1: 19, len2: 600, alphabet: 2 },
  { algorithm: 'myers', seed: 3, len1: 39, len2: 700, alphabet: 3 },
  { algorithm: 'myers', seed: 4, len1: 79, len2: 900, alphabet: 4 },
  { algorithm: 'myers', seed: 5, len1: 600, len2: 5, alphabet: 3 },
  { algorithm: 'myers', seed: 6, len1: 600, len2: 7, alphabet: 2 },
  { algorithm: 'myers', seed: 7, len1: 1000, len2: 9, alphabet: 3 },
  { algorithm: 'myers', seed: 8, len1: 1200, len2: 3, alphabet: 5 },
  { algorithm: 'myers', seed: 9, len1: 600, len2: 6, alphabet: 3 },
  { algorithm: 'myers', seed: 10, len1: 5, len2: 5, alphabet: 2 },
  { algorithm: 'myers', seed: 11, len1: 100, len2: 100, alphabet: 3 },
  { algorithm: 'myers', seed: 12, len1: 300, len2: 280, alphabet: 4 },
  { algorithm: 'myers', seed: 13, len1: 1, len2: 40, alphabet: 2 },
  { algorithm: 'myers', seed: 14, len1: 40, len2: 1, alphabet: 2 },
  { algorithm: 'myers', seed: 15, len1: 0, len2: 10, alphabet: 2 },
  { algorithm: 'myers', seed: 16, len1: 50, len2: 50, alphabet: 1 },
  // 長さが近く、d が大きい組。経路の共有と使い回しが多く、経路の持ち方の誤りが出やすい。
  // 長さの偶奇の 4 通りと n = m ± 1 を含め、d が FastInt32Array の伸びの境目（10 → 20 → 40）をまたぐ。
  { algorithm: 'myers', seed: 31, len1: 400, len2: 400, alphabet: 2 },
  { algorithm: 'myers', seed: 32, len1: 401, len2: 400, alphabet: 3 },
  { algorithm: 'myers', seed: 33, len1: 400, len2: 401, alphabet: 4 },
  { algorithm: 'myers', seed: 34, len1: 401, len2: 401, alphabet: 2 },
  { algorithm: 'myers', seed: 35, len1: 1200, len2: 1199, alphabet: 3 },
  { algorithm: 'myers', seed: 36, len1: 999, len2: 1000, alphabet: 4 },
  { algorithm: 'myers', seed: 37, len1: 60, len2: 61, alphabet: 2 },
  { algorithm: 'myers', seed: 38, len1: 41, len2: 40, alphabet: 3 },
  { algorithm: 'dp', seed: 21, len1: 30, len2: 40, alphabet: 3 },
  { algorithm: 'dp', seed: 22, len1: 100, len2: 120, alphabet: 4 },
  { algorithm: 'dp', seed: 23, len1: 1, len2: 30, alphabet: 2 },
  { algorithm: 'dp', seed: 24, len1: 30, len2: 0, alphabet: 2 },
  { algorithm: 'dp', seed: 25, len1: 60, len2: 60, alphabet: 1 },
];

// xorshift32 で len1 + len2 個の数を作り、前の len1 個を列 1、残りを列 2 にする。
function algorithmSequences({ seed, len1, len2, alphabet }) {
  let state = seed >>> 0;
  const next = () => {
    state ^= state << 13;
    state >>>= 0;
    state ^= state >>> 17;
    state ^= state << 5;
    state >>>= 0;
    return state % alphabet;
  };
  const seq1 = Array.from({ length: len1 }, next);
  const seq2 = Array.from({ length: len2 }, next);
  return { seq1, seq2 };
}

function asSequence(arr) {
  return { getElement: (i) => arr[i], length: arr.length };
}

function buildAlgorithmsFixture() {
  return {
    description:
      'Monaco の MyersDiffAlgorithm と DynamicProgrammingDiffing（equalityScore なし）の生の出力。列は xorshift32 の乱数から作る',
    cases: algorithmCases.map((c) => {
      const { seq1, seq2 } = algorithmSequences(c);
      const algorithm = c.algorithm === 'myers' ? new MyersDiffAlgorithm() : new DynamicProgrammingDiffing();
      const result = algorithm.compute(asSequence(seq1), asSequence(seq2));
      return {
        ...c,
        hitTimeout: result.hitTimeout,
        diffs: result.diffs.map((d) => [d.seq1Range.start, d.seq1Range.endExclusive, d.seq2Range.start, d.seq2Range.endExclusive]),
      };
    }),
  };
}

// ---- Compact の文字範囲（設計書 3 章） ----

// 現行の Compact と同じ手順で、差分エディタの 2 つのモデルに付ける装飾を作る:
// Monaco の差分 → 差分エディタの整え（normalizeDocumentDiff）→ getLineChanges → charChange ごとの diffChars
// → splitRangeToSingleLine。差分エディタの部品はモジュールの外に出ていないか DOM に依存するので、該当する
// 関数を写す（写した元は関数ごとに書く）。モデルの位置と範囲の検証は TextModel のコードをそのまま使う。

// 差分エディタのモデル（TextModel）のうち、Compact が呼ぶ getValueInRange・getOffsetAt・getPositionAt・
// getLineMaxColumn だけを使う。コンストラクタは言語・取り消し・設定のサービスを要るので呼ばず、プロトタイプの
// メソッドをテキストバッファの上で動かす（範囲の検証とサロゲートペアの扱いは TextModel の実装のまま）。
// バッファの作り方は setValueResult と同じ（standalone のモデルの defaultEOL は LF）。
function createModel(lines) {
  const builder = new PieceTreeTextBufferBuilder();
  builder.acceptChunk(lines.join('\n'));
  const { textBuffer } = builder.finish().create(1);
  const model = Object.create(TextModel.prototype);
  model._buffer = textBuffer;
  model._isDisposed = false;
  model._isTooLargeForHeapOperation = false;
  // 差分はモデルの行から計算されるので、行が入力と違うと正解にならない（compact-cases.mjs の冒頭を見る）。
  if (!isDeepStrictEqual(model.getLinesContent(), lines)) {
    throw new Error('モデルの行が入力と違う（行の中の CR か、1 行目の先頭の U+FEFF を含む）');
  }
  return model;
}

// diffEditorViewModel.js の normalizeDocumentDiff・normalizeRangeMapping（どちらも export されていない）。
// 行全体どうしの文字の変更を、次の行の 1 列目まで広げる。
function normalizeChanges(changes, original, modified) {
  return changes.map(
    (c) =>
      new DetailedLineRangeMapping(
        c.original,
        c.modified,
        c.innerChanges
          ? c.innerChanges.map((i) => normalizeRangeMapping(i, original, modified))
          : undefined
      )
  );
}

function normalizeRangeMapping(rangeMapping, original, modified) {
  let originalRange = rangeMapping.originalRange;
  let modifiedRange = rangeMapping.modifiedRange;
  if (
    originalRange.startColumn === 1 &&
    modifiedRange.startColumn === 1 &&
    (originalRange.endColumn !== 1 || modifiedRange.endColumn !== 1) &&
    originalRange.endColumn === original.getLineMaxColumn(originalRange.endLineNumber) &&
    modifiedRange.endColumn === modified.getLineMaxColumn(modifiedRange.endLineNumber) &&
    originalRange.endLineNumber < original.getLineCount() &&
    modifiedRange.endLineNumber < modified.getLineCount()
  ) {
    originalRange = originalRange.setEndPosition(originalRange.endLineNumber + 1, 1);
    modifiedRange = modifiedRange.setEndPosition(modifiedRange.endLineNumber + 1, 1);
  }
  return new RangeMapping(originalRange, modifiedRange);
}

// diffEditorWidget.js の toLineChanges（getLineChanges が返す形。モジュールは DOM に依存する）。
// 片側の行の範囲が空の変更（行の追加・削除だけ）は、charChanges を持たない。
function toLineChanges(changes) {
  return changes.map((m) => {
    let originalStartLineNumber;
    let originalEndLineNumber;
    let modifiedStartLineNumber;
    let modifiedEndLineNumber;
    let innerChanges = m.innerChanges;
    if (m.original.isEmpty) {
      originalStartLineNumber = m.original.startLineNumber - 1;
      originalEndLineNumber = 0;
      innerChanges = undefined;
    } else {
      originalStartLineNumber = m.original.startLineNumber;
      originalEndLineNumber = m.original.endLineNumberExclusive - 1;
    }
    if (m.modified.isEmpty) {
      modifiedStartLineNumber = m.modified.startLineNumber - 1;
      modifiedEndLineNumber = 0;
      innerChanges = undefined;
    } else {
      modifiedStartLineNumber = m.modified.startLineNumber;
      modifiedEndLineNumber = m.modified.endLineNumberExclusive - 1;
    }
    return {
      originalStartLineNumber,
      originalEndLineNumber,
      modifiedStartLineNumber,
      modifiedEndLineNumber,
      charChanges: innerChanges?.map((i) => ({
        originalStartLineNumber: i.originalRange.startLineNumber,
        originalStartColumn: i.originalRange.startColumn,
        originalEndLineNumber: i.originalRange.endLineNumber,
        originalEndColumn: i.originalRange.endColumn,
        modifiedStartLineNumber: i.modifiedRange.startLineNumber,
        modifiedStartColumn: i.modifiedRange.startColumn,
        modifiedEndLineNumber: i.modifiedRange.endLineNumber,
        modifiedEndColumn: i.modifiedRange.endColumn,
      })),
    };
  });
}

// app/renderer/features/diff/utils/diffUtils.ts の getTextFromModel（Electron 版を消した後も動くよう写す）。
function getTextFromModel(model, startLine, startColumn, endLine, endColumn) {
  if (!model) return '';
  if (startLine <= 0 || startColumn <= 0 || endLine <= 0 || endColumn <= 0) {
    return '';
  }
  return model.getValueInRange(new Range(startLine, startColumn, endLine, endColumn));
}

// 同じく diffUtils.ts の splitRangeToSingleLine。
function splitRangeToSingleLine(model, range) {
  if (range.startLineNumber === range.endLineNumber) {
    if (range.startColumn === range.endColumn) {
      return [];
    }
    return [range];
  }
  const ranges = [];
  for (let line = range.startLineNumber; line <= range.endLineNumber; line += 1) {
    const startColumn = line === range.startLineNumber ? range.startColumn : 1;
    const endColumn = line === range.endLineNumber ? range.endColumn : model.getLineMaxColumn(line);
    if (startColumn === endColumn) continue;
    ranges.push(new Range(line, startColumn, line, endColumn));
  }
  return ranges;
}

// app/renderer/features/diff/hooks/useCompactMode.ts の updateCompactDecorations のうち、装飾の範囲を決める部分。
// 装飾は [行, 開始列, 終了列, クラス名]（列は Monaco の 1 始まりの UTF-16 の列）で返す。
function compactDecorations(lineChanges, originalModel, modifiedModel) {
  const originalDecorations = [];
  const modifiedDecorations = [];
  // createDecorationsCollection はモデルの中に丸めた範囲で装飾を付ける（textModel.js の deltaDecorations）。
  const push = (decorations, model, range, className) => {
    const r = model._validateRangeRelaxedNoAllocations(range);
    if (r.startLineNumber !== r.endLineNumber) {
      throw new Error('装飾が 1 行に収まっていない');
    }
    decorations.push([r.startLineNumber, r.startColumn, r.endColumn, className]);
  };
  const pushWholeLines = (decorations, model, start, end, textClass, emptyClass) => {
    for (let line = start; line <= end; line += 1) {
      if (line <= 0) continue;
      const maxColumn = model.getLineMaxColumn(line);
      if (maxColumn > 1) {
        push(decorations, model, new Range(line, 1, line, maxColumn), textClass);
      } else {
        push(decorations, model, new Range(line, 1, line, 1), emptyClass);
      }
    }
  };
  // 文字の変更の中の部品 1 つを、変更の開始位置からのオフセットで装飾にする。
  const pushPart = (decorations, model, startLine, startColumn, offset, length, className) => {
    const base = model.getOffsetAt(new Position(startLine, startColumn));
    const startPos = model.getPositionAt(base + offset);
    const endPos = model.getPositionAt(base + offset + length);
    const range = new Range(startPos.lineNumber, startPos.column, endPos.lineNumber, endPos.column);
    for (const r of splitRangeToSingleLine(model, range)) {
      push(decorations, model, r, className);
    }
  };

  for (const lineChange of lineChanges) {
    if (!lineChange) {
      continue;
    }
    if (!lineChange.charChanges || lineChange.charChanges.length === 0) {
      pushWholeLines(
        originalDecorations,
        originalModel,
        lineChange.originalStartLineNumber,
        lineChange.originalEndLineNumber,
        'compact-diff-delete',
        'compact-diff-empty-line-delete'
      );
      pushWholeLines(
        modifiedDecorations,
        modifiedModel,
        lineChange.modifiedStartLineNumber,
        lineChange.modifiedEndLineNumber,
        'compact-diff-insert',
        'compact-diff-empty-line-insert'
      );
      continue;
    }
    for (const charChange of lineChange.charChanges) {
      const originalText = getTextFromModel(
        originalModel,
        charChange.originalStartLineNumber,
        charChange.originalStartColumn,
        charChange.originalEndLineNumber,
        charChange.originalEndColumn
      );
      const modifiedText = getTextFromModel(
        modifiedModel,
        charChange.modifiedStartLineNumber,
        charChange.modifiedStartColumn,
        charChange.modifiedEndLineNumber,
        charChange.modifiedEndColumn
      );
      const charDiffs = diffChars(originalText, modifiedText);
      let originalOffset = 0;
      let modifiedOffset = 0;
      for (const part of charDiffs) {
        if (part.removed) {
          pushPart(
            originalDecorations,
            originalModel,
            charChange.originalStartLineNumber,
            charChange.originalStartColumn,
            originalOffset,
            part.value.length,
            'compact-diff-delete'
          );
        }
        if (part.added) {
          pushPart(
            modifiedDecorations,
            modifiedModel,
            charChange.modifiedStartLineNumber,
            charChange.modifiedStartColumn,
            modifiedOffset,
            part.value.length,
            'compact-diff-insert'
          );
        }
        if (!part.added) {
          originalOffset += part.value.length;
        }
        if (!part.removed) {
          modifiedOffset += part.value.length;
        }
      }
    }
  }
  return { original: originalDecorations, modified: modifiedDecorations };
}

// 差分エディタの設定は現行と同じで、時間切れだけをなくす（computeDiff と同じ）。部分語への拡張は差分エディタが
// 渡さないので使わない。差分の結果（changes）は整える前の Monaco の出力で、Rust の差分の移植の確認にも使う。
function computeCompact(original, modified, options) {
  const originalModel = createModel(original);
  const modifiedModel = createModel(modified);
  const { result, assertionFailures } = runMonacoDiff(original, modified, {
    ignoreTrimWhitespace: options.ignoreTrimWhitespace,
  });
  const changes = normalizeChanges(result.changes, originalModel, modifiedModel);
  return {
    ...diffJson(result, assertionFailures),
    decorations: compactDecorations(toLineChanges(changes), originalModel, modifiedModel),
  };
}

function buildCompactFixture(c) {
  const { original, modified } = resolveInput(c);
  return {
    description: c.description,
    input: c.generator
      ? { generator: c.generator }
      : { original: original.map(encodeLine), modified: modified.map(encodeLine) },
    results: c.options.map((options) => ({
      options,
      ...computeCompact(original, modified, options),
    })),
  };
}

// ---- 改行コード（設計書 6 章の 7） ----

// TextModel.setValue → createTextBuffer → createTextBufferFactory と同じ手順でテキストバッファを作る
// （textModel.js の createTextBufferFactory は PieceTreeTextBufferBuilder に 1 つの塊で渡して finish するだけ）。
// standalone のモデルの defaultEOL は macOS では LF（DefaultEndOfLine.LF = 1）。
function setValueResult(text) {
  const builder = new PieceTreeTextBufferBuilder();
  builder.acceptChunk(text);
  const { textBuffer } = builder.finish().create(1);
  return { eol: textBuffer.getEOL(), bom: textBuffer.getBOM(), lines: textBuffer.getLinesContent() };
}

const eolCases = [
  { name: 'empty', text: '' },
  { name: 'no-eol', text: 'single line' },
  { name: 'lf-only', text: 'a\nb\nc' },
  { name: 'crlf-only', text: 'a\r\nb\r\nc' },
  { name: 'cr-only', text: 'a\rb\rc' },
  { name: 'crlf-lf-tie', text: 'a\r\nb\nc' },
  { name: 'crlf-majority', text: 'a\r\nb\r\nc\nd' },
  { name: 'lf-majority', text: 'a\nb\nc\r\nd' },
  { name: 'cr-crlf-mixed', text: 'a\rb\r\nc' },
  { name: 'cr-lf-tie', text: 'a\rb\nc' },
  { name: 'cr-lf-crlf', text: 'a\rb\nc\r\nd' },
  { name: 'trailing-crlf', text: 'a\r\n' },
  { name: 'trailing-cr', text: 'a\r' },
  { name: 'only-crlf', text: '\r\n' },
  { name: 'lf-cr-pair', text: 'a\n\rb' },
  { name: 'bom-lf', text: '\u{FEFF}a\nb' },
  { name: 'bom-only', text: '\u{FEFF}' },
  { name: 'bom-twice', text: '\u{FEFF}\u{FEFF}a' },
  { name: 'unusual-terminators', text: 'a\u{2028}b\u{2029}c\u{85}d\ne' },
];

function buildEolFixture() {
  return {
    description: 'Monaco の TextModel.setValue の後の getEOL()・getBOM()・getLinesContent()（モデルの defaultEOL は LF）',
    cases: eolCases.map(({ name, text }) => ({ name, text: encodeLine(text), ...setValueResult(text) })),
  };
}

// ---- 数値関数（Rust の log が、このフィクスチャを作った Node の Math.log と同じかを確かめる） ----

// 行の対応づけの DP は 1 + Math.log(1 + 行の長さ) を足して比べるので、Rust の log が V8 と 1 ビットでも違うと
// 同点の判定が変わりうる。1 + n（n = 0〜LOG_LIMIT）の結果のビット列を FNV-1a（32 ビット、リトルエンディアンのバイト順）で
// まとめ、Rust の移植と比べる。
// Math.log の最後のビットは V8 のビルドで違う（fdlibm を clang がコンパイルするとき、arm64 では掛けて足す式が FMA に
// 融合される）。js-math.json は arm64 の macOS の Node で作ったもので、Rust の移植もそれに合わせてある
// （crates/snipdiff-core/src/diff/fdlibm.rs）。x86-64 の Node で check を実行すると、js-math.json だけが違うと出る。
const LOG_LIMIT = 1_000_000;
const LOG_SAMPLES = [0, 1, 2, 9, 99, 1000, 65535, 999999];

function float64Bytes(value) {
  const view = new DataView(new ArrayBuffer(8));
  view.setFloat64(0, value, true);
  return new Uint8Array(view.buffer);
}

function float64Hex(value) {
  const view = new DataView(new ArrayBuffer(8));
  view.setFloat64(0, value);
  return view.getBigUint64(0).toString(16).padStart(16, '0');
}

function buildJsMathFixture() {
  let hash = 0x811c9dc5;
  for (let n = 0; n <= LOG_LIMIT; n++) {
    for (const byte of float64Bytes(Math.log(1 + n))) {
      hash ^= byte;
      hash = Math.imul(hash, 0x01000193) >>> 0;
    }
  }
  return {
    description: 'V8 の Math.log(1 + n) の結果。n = 0〜logLimit のビット列の FNV-1a（32 ビット）と、いくつかの値の 16 進表記',
    logLimit: LOG_LIMIT,
    logFnv1a32: hash.toString(16).padStart(8, '0'),
    logSamples: LOG_SAMPLES.map((n) => [n, float64Hex(Math.log(1 + n))]),
  };
}

// ---- JSON の書き出し ----

// 見えない文字・紛らわしい文字・結合文字は \u でエスケープして、フィクスチャを読んで確かめやすくする。
// ソースにも生の文字を書かないよう、範囲は \u{...} で書く。結合文字（U+034F・U+17B4・U+17B5・U+180B〜U+180D・
// U+180F・U+FE00〜U+FE0F など）は \p{M} に入るので、個別には並べない（並べると Biome が、文字と結合文字を
// 1 つのクラスに入れたと指摘する）。
const ESCAPE_RE =
  /[\u{7F}-\u{A0}\u{AD}\u{61C}\u{115F}\u{1160}\u{180E}\u{2000}-\u{200F}\u{2028}-\u{202F}\u{205F}-\u{206F}\u{3000}\u{3164}\u{FEFF}\u{FFA0}\u{FFF0}-\u{FFFF}\p{M}]/gu;

function jsonString(s) {
  return JSON.stringify(s).replace(ESCAPE_RE, (ch) =>
    Array.from({ length: ch.length }, (_, i) => `\\u${ch.charCodeAt(i).toString(16).padStart(4, '0')}`).join(''),
  );
}

// 差分 1 件・数の配列は 1 行に、行の配列は 1 要素 1 行に書き、レビューで差分を読みやすくする。
function formatJson(value, indent = '') {
  const inner = `${indent}  `;
  if (typeof value === 'string') {
    return jsonString(value);
  }
  if (Array.isArray(value)) {
    if (value.length === 0) {
      return '[]';
    }
    // 数を含む短い組（[1, 2] や [n, "16 進"]）は 1 行に書く。文字列だけの配列（行）は 1 要素 1 行にする。
    if (value.every((v) => typeof v !== 'object' || v === null) && value.some((v) => typeof v !== 'string')) {
      return compactJson(value);
    }
    return `[\n${value.map((v) => inner + formatJson(v, inner)).join(',\n')}\n${indent}]`;
  }
  if (value && typeof value === 'object') {
    if ('innerChanges' in value || 'ignoreTrimWhitespace' in value) {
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
    return `{${Object.entries(value).map(([k, v]) => `${JSON.stringify(k)}:${compactJson(v)}`).join(',')}}`;
  }
  return JSON.stringify(value);
}

function writeJson(path, value) {
  writeFileSync(path, `${formatJson(value)}\n`);
}

// ---- コマンド ----

function allFixtures() {
  const files = new Map();
  for (const c of cases) {
    files.set(join('lines', `${c.name}.json`), buildLinesFixture(c));
  }
  files.set('algorithms.json', buildAlgorithmsFixture());
  files.set('eol.json', buildEolFixture());
  files.set('js-math.json', buildJsMathFixture());
  return files;
}

function commandFixtures(dir) {
  mkdirSync(join(dir, 'lines'), { recursive: true });
  const fixtures = allFixtures();
  const expected = new Set([...fixtures.keys()].filter((p) => p.startsWith('lines')).map((p) => p.slice('lines/'.length)));
  for (const name of readdirSync(join(dir, 'lines'))) {
    if (!expected.has(name)) {
      process.stderr.write(`cases.mjs にないフィクスチャが残っている: lines/${name}\n`);
    }
  }
  for (const [path, value] of fixtures) {
    writeJson(join(dir, path), value);
  }
  process.stderr.write(`${fixtures.size} 個のフィクスチャを書いた\n`);
}

function commandCheck(dir) {
  checkFixtures(dir, allFixtures());
}

function compactFixtures() {
  return new Map(compactCases.map((c) => [`${c.name}.json`, buildCompactFixture(c)]));
}

function commandCompactFixtures(dir) {
  mkdirSync(dir, { recursive: true });
  const fixtures = compactFixtures();
  for (const name of readdirSync(dir)) {
    if (!fixtures.has(name)) {
      process.stderr.write(`compact-cases.mjs にないフィクスチャが残っている: ${name}\n`);
    }
  }
  for (const [path, value] of fixtures) {
    writeJson(join(dir, path), value);
  }
  process.stderr.write(`${fixtures.size} 個の Compact のフィクスチャを書いた\n`);
}

function checkFixtures(dir, fixtures) {
  let failed = 0;
  for (const [path, value] of fixtures) {
    let actual;
    try {
      actual = JSON.parse(readFileSync(join(dir, path), 'utf8'));
    } catch (error) {
      process.stderr.write(`${path}: 読めない（${error.message}）\n`);
      failed++;
      continue;
    }
    if (!isDeepStrictEqual(actual, JSON.parse(JSON.stringify(value)))) {
      process.stderr.write(
        `${path}: Monaco の今の出力と違う。fixtures か compact-fixtures で作り直す\n`
      );
      failed++;
    }
  }
  if (failed > 0) {
    process.exitCode = 1;
  } else {
    process.stderr.write('フィクスチャはすべて最新\n');
  }
}

// Monaco が例外を投げた組は {"error": メッセージ} を返し、ほかの組の結果は返す
// （どの入力で投げたかを Rust の側で表示できるように）。
// 行の配列は 1 行以上にすること。エディタのモデルは空の文書も [""] で渡すので、[] は Monaco が想定しない入力で、
// toRangeMapping2 が BugIndicatingError を投げることがある。
function commandDiff(compute) {
  const input = JSON.parse(readFileSync(0, 'utf8'));
  const results = input.cases.map((c) => {
    try {
      return compute(c.original.map(decodeLine), c.modified.map(decodeLine), c.options);
    } catch (error) {
      return { error: String(error) };
    }
  });
  process.stdout.write(`${JSON.stringify({ results })}\n`);
}

const [command, dir] = process.argv.slice(2);
switch (command) {
  case 'fixtures':
    commandFixtures(dir);
    break;
  case 'check':
    commandCheck(dir);
    break;
  case 'diff':
    commandDiff(computeDiff);
    break;
  case 'compact-fixtures':
    commandCompactFixtures(dir);
    break;
  case 'compact-check':
    checkFixtures(dir, compactFixtures());
    break;
  case 'compact':
    commandDiff(computeCompact);
    break;
  default:
    process.stderr.write(
      '使い方: node oracle.mjs fixtures <dir> | check <dir> | diff | compact-fixtures <dir> | compact-check <dir> | compact\n'
    );
    process.exitCode = 2;
}
