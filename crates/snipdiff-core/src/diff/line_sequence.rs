// 移植元: monaco-editor 0.54.0 の
//   esm/vs/editor/common/diff/defaultLinesDiffComputer/lineSequence.js
// Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.

//! 行の列。Monaco の `LineSequence`。

use super::js;
use super::sequence::{OffsetRange, Sequence};

/// 行の列。比較には前後の空白を除いた行の番号（同じ内容なら同じ番号）を使い、
/// 「元の内容で等しいか」は空白を含めた行で比べる。
pub(crate) struct LineSequence<'a> {
    trimmed_hash: Vec<u32>,
    lines: &'a [&'a [u16]],
}

impl<'a> LineSequence<'a> {
    pub(crate) const fn new(trimmed_hash: Vec<u32>, lines: &'a [&'a [u16]]) -> Self {
        Self {
            trimmed_hash,
            lines,
        }
    }

    /// `getText(range).replace(/\s/g, '').length <= limit` を、文字列を作らずに判定する。
    ///
    /// 行の間の改行も `\s` なので数えない。Monaco は範囲の行をすべてつないでから数えるが、
    /// 上限を超えた時点でやめても結果は同じ。
    pub(crate) fn non_whitespace_len_at_most(&self, range: OffsetRange, limit: usize) -> bool {
        let start = usize::try_from(range.start)
            .unwrap_or(0)
            .min(self.lines.len());
        let end = usize::try_from(range.end_exclusive)
            .unwrap_or(0)
            .clamp(start, self.lines.len());
        let mut count = 0;
        for line in &self.lines[start..end] {
            count += line
                .iter()
                .filter(|&&unit| !js::is_js_whitespace(unit))
                .count();
            if count > limit {
                return false;
            }
        }
        true
    }

    fn line(&self, offset: isize) -> Option<&'a [u16]> {
        usize::try_from(offset)
            .ok()
            .and_then(|i| self.lines.get(i).copied())
    }
}

impl Sequence for LineSequence<'_> {
    fn len(&self) -> usize {
        self.trimmed_hash.len()
    }

    fn element(&self, offset: isize) -> Option<u32> {
        usize::try_from(offset)
            .ok()
            .and_then(|i| self.trimmed_hash.get(i).copied())
    }

    /// 字下げが浅いところほど区切りに向く。
    fn boundary_score(&self, length: isize) -> i32 {
        let indentation_before = if length == 0 {
            0
        } else {
            self.line(length - 1).map_or(0, indentation)
        };
        let indentation_after = if length == js::signed(self.lines.len()) {
            0
        } else {
            self.line(length).map_or(0, indentation)
        };
        1000 - (indentation_before + indentation_after)
    }

    fn is_strongly_equal(&self, offset1: isize, offset2: isize) -> bool {
        self.line(offset1) == self.line(offset2)
    }
}

/// 行頭のスペースとタブの数。
fn indentation(line: &[u16]) -> i32 {
    let count = line
        .iter()
        .take_while(|&&unit| unit == u16::from(b' ') || unit == u16::from(b'\t'))
        .count();
    i32::try_from(count).unwrap_or(i32::MAX)
}
