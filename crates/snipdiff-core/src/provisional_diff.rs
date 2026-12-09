//! 仮の差分（feature `provisional-similar` のときだけ入る）。similar で行の差分と、変更ブロックの中の
//! UTF-16 の文字単位の差分を取り、`diff::LinesDiff` を返す。
//!
//! Monaco の移植（`diff::compute_lines_diff`）が揃うまで、GUI の判定（設計書 17 章の段階 1）だけに使う。
//! 製品には入れない（段階 2 で cargo-deny の bans により similar を禁止する）。結果は Monaco と一致しない
//! （単語境界への拡張や短い一致の結合をしない）ので、フィクスチャとの照合には使わない。

use std::ops::Range as Span;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, DiffTag};

use crate::diff::{
    DetailedLineRangeMapping, DiffOptions, LineRange, LinesDiff, Position, Range, RangeMapping,
    Timeout,
};
use crate::text::{LF, LineIndex, js_trim, saturating_u32};

/// 行の差分を計算する。入口の形は Monaco の移植（`diff::compute_lines_diff`）と同じ。
///
/// - `original`・`modified` は LF を含まない各行の中身（`text::LineIndex::lines` で作れる）。
/// - `options.ignore_trim_whitespace` が真なら、前後の空白（JS の `trim` と同じ文字）を除いて等しい行は
///   変更にしない。`extend_to_subwords` は使わない。
/// - `options.max_computation_time_ms` は similar の期限に渡す（0 は期限なし）。期限を過ぎたら
///   `hit_timeout` を真にする（similar は期限で打ち切ったかを返さないので、終わった時刻で判定する）。
/// - `cancel` が無効になったら `None` を返す。判定は変更ブロックの間でだけ行い、similar の計算の途中では
///   止まらない（移植版は途中でも止まる）。
/// - 両側に行がある変更ブロックにだけ文字単位の変更（`inner_changes`）を付ける。純粋な追加・削除は
///   `None`（表示では行全体を塗るので要らない）。
#[must_use]
pub fn compute_lines_diff(
    original: &[&[u16]],
    modified: &[&[u16]],
    options: &DiffOptions,
    cancel: &dyn Timeout,
) -> Option<LinesDiff> {
    if !cancel.is_valid() {
        return None;
    }
    let deadline = (options.max_computation_time_ms > 0)
        .then(|| Instant::now() + Duration::from_millis(options.max_computation_time_ms));
    let line_ops = if options.ignore_trim_whitespace {
        similar::capture_diff_slices_by_key_deadline(
            Algorithm::Myers,
            original,
            modified,
            trimmed,
            deadline,
        )
    } else {
        similar::capture_diff_slices_deadline(Algorithm::Myers, original, modified, deadline)
    };
    let mut changes = Vec::new();
    for (original_lines, modified_lines) in changed_blocks(&line_ops) {
        if !cancel.is_valid() {
            return None;
        }
        let inner_changes = (!original_lines.is_empty() && !modified_lines.is_empty()).then(|| {
            char_changes(
                &original[original_lines.clone()],
                &modified[modified_lines.clone()],
                (
                    line_number(original_lines.start),
                    line_number(modified_lines.start),
                ),
                deadline,
            )
        });
        changes.push(DetailedLineRangeMapping {
            original: line_range(&original_lines),
            modified: line_range(&modified_lines),
            inner_changes,
        });
    }
    if !cancel.is_valid() {
        return None;
    }
    Some(LinesDiff {
        changes,
        hit_timeout: deadline.is_some_and(|deadline| Instant::now() > deadline),
    })
}

fn trimmed<'a>(line: &&'a [u16]) -> &'a [u16] {
    js_trim(line)
}

/// 0 始まりの添字を、1 始まりの行番号にする。
fn line_number(index: usize) -> u32 {
    saturating_u32(index).saturating_add(1)
}

fn line_range(lines: &Span<usize>) -> LineRange {
    LineRange::new(line_number(lines.start), line_number(lines.end))
}

/// 等しくない操作が続く範囲をまとめ、（元の添字の範囲, 変更後の添字の範囲）の並びにする。
fn changed_blocks(ops: &[DiffOp]) -> Vec<(Span<usize>, Span<usize>)> {
    let mut blocks: Vec<(Span<usize>, Span<usize>)> = Vec::new();
    let mut in_block = false;
    for op in ops {
        let (tag, old, new) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            in_block = false;
            continue;
        }
        match blocks.last_mut() {
            Some((block_old, block_new)) if in_block => {
                block_old.end = old.end;
                block_new.end = new.end;
            }
            _ => blocks.push((old, new)),
        }
        in_block = true;
    }
    blocks
}

/// 変更ブロックの中の文字単位の変更。ブロックの行を LF でつなぎ、UTF-16 のコードユニットで比べる
/// （Monaco と同じ単位。サロゲートペアの途中で切れることもある）。
fn char_changes(
    original: &[&[u16]],
    modified: &[&[u16]],
    (first_original_line, first_modified_line): (u32, u32),
    deadline: Option<Instant>,
) -> Vec<RangeMapping> {
    let original_text = original.join(&LF);
    let modified_text = modified.join(&LF);
    let original_index = LineIndex::new(&original_text);
    let modified_index = LineIndex::new(&modified_text);
    let ops = similar::capture_diff_slices_deadline(
        Algorithm::Myers,
        &original_text,
        &modified_text,
        deadline,
    );
    changed_blocks(&ops)
        .into_iter()
        .map(|(old, new)| RangeMapping {
            original: document_range(&original_index, first_original_line, &old),
            modified: document_range(&modified_index, first_modified_line, &new),
        })
        .collect()
}

/// ブロックの中のオフセットの範囲を、文書の（行, 列）の範囲にする。
fn document_range(index: &LineIndex, first_line: u32, offsets: &Span<usize>) -> Range {
    let position = |offset: usize| {
        let in_block = index.position_of_offset(offset);
        Position {
            line: first_line + in_block.line - 1,
            column: in_block.column,
        }
    };
    Range {
        start: position(offsets.start),
        end: position(offsets.end),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::InfiniteTimeout;

    const OPTIONS: DiffOptions = DiffOptions {
        ignore_trim_whitespace: false,
        max_computation_time_ms: 0,
        extend_to_subwords: false,
    };

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn diff_with(original: &str, modified: &str, options: &DiffOptions) -> LinesDiff {
        let (original, modified) = (utf16(original), utf16(modified));
        let original_index = LineIndex::new(&original);
        let modified_index = LineIndex::new(&modified);
        let original_lines: Vec<&[u16]> = original_index.lines(&original).collect();
        let modified_lines: Vec<&[u16]> = modified_index.lines(&modified).collect();
        compute_lines_diff(&original_lines, &modified_lines, options, &InfiniteTimeout)
            .expect("取り消していない")
    }

    fn diff(original: &str, modified: &str) -> LinesDiff {
        diff_with(original, modified, &OPTIONS)
    }

    fn range(start: (u32, u32), end: (u32, u32)) -> Range {
        Range {
            start: Position {
                line: start.0,
                column: start.1,
            },
            end: Position {
                line: end.0,
                column: end.1,
            },
        }
    }

    #[test]
    fn identical_texts_have_no_changes() {
        assert_eq!(diff("a\nb\n", "a\nb\n"), LinesDiff::default());
        assert_eq!(diff("", ""), LinesDiff::default());
    }

    #[test]
    fn inserted_and_deleted_lines_have_no_inner_changes() {
        assert_eq!(
            diff("a\nc", "a\nb\nc").changes,
            [DetailedLineRangeMapping {
                original: LineRange::new(2, 2),
                modified: LineRange::new(2, 3),
                inner_changes: None,
            }]
        );
        assert_eq!(
            diff("a\nb\nc", "a\nc").changes,
            [DetailedLineRangeMapping {
                original: LineRange::new(2, 3),
                modified: LineRange::new(2, 2),
                inner_changes: None,
            }]
        );
    }

    #[test]
    fn modified_lines_have_char_changes() {
        assert_eq!(
            diff("x\nabc\ny", "x\naXc\ny").changes,
            [DetailedLineRangeMapping {
                original: LineRange::new(2, 3),
                modified: LineRange::new(2, 3),
                inner_changes: Some(vec![RangeMapping {
                    original: range((2, 2), (2, 3)),
                    modified: range((2, 2), (2, 3)),
                }]),
            }]
        );
    }

    #[test]
    fn char_changes_span_the_lines_of_a_block() {
        let changes = diff("a1\na2", "b1\nb2").changes;
        assert_eq!(
            changes[0].inner_changes,
            Some(vec![
                RangeMapping {
                    original: range((1, 1), (1, 2)),
                    modified: range((1, 1), (1, 2)),
                },
                RangeMapping {
                    original: range((2, 1), (2, 2)),
                    modified: range((2, 1), (2, 2)),
                },
            ])
        );
        // 空のテキストから複数行へ。
        assert_eq!(
            diff("", "a\nb").changes,
            [DetailedLineRangeMapping {
                original: LineRange::new(1, 2),
                modified: LineRange::new(1, 3),
                inner_changes: Some(vec![RangeMapping {
                    original: range((1, 1), (1, 1)),
                    modified: range((1, 1), (2, 2)),
                }]),
            }]
        );
    }

    #[test]
    fn char_changes_are_in_utf16_columns() {
        // 絵文字は 2 単位なので、"a" と "b" は 3 列目。
        let changes = diff("😀a", "😀b").changes;
        assert_eq!(
            changes[0].inner_changes,
            Some(vec![RangeMapping {
                original: range((1, 3), (1, 4)),
                modified: range((1, 3), (1, 4)),
            }])
        );
        // 上位サロゲートが同じ絵文字の置換は、サロゲートペアの途中で切れる（Monaco と同じ単位）。
        let changes = diff("😀", "😁").changes;
        assert_eq!(
            changes[0].inner_changes,
            Some(vec![RangeMapping {
                original: range((1, 2), (1, 3)),
                modified: range((1, 2), (1, 3)),
            }])
        );
    }

    #[test]
    fn ignore_trim_whitespace_skips_lines_equal_after_trimming() {
        let ignoring = DiffOptions {
            ignore_trim_whitespace: true,
            ..OPTIONS
        };
        assert_eq!(diff_with("  a\nb\t", "a\n\u{3000}b", &ignoring).changes, []);
        assert_eq!(diff_with("a b", "a  b", &ignoring).changes.len(), 1);
        assert_eq!(diff("  a", "a").changes.len(), 1);
    }

    #[test]
    fn cancelled_computation_returns_none() {
        struct Cancelled;
        impl Timeout for Cancelled {
            fn is_valid(&self) -> bool {
                false
            }
        }
        let line = utf16("a");
        assert_eq!(
            compute_lines_diff(&[&line], &[&line], &OPTIONS, &Cancelled),
            None
        );
    }

    #[test]
    fn the_result_projects_into_an_aligned_side_by_side_model() {
        let (original, modified) = (utf16("a\nb\nc\nd"), utf16("a\nB\nX\nc"));
        let (original_index, modified_index) =
            (LineIndex::new(&original), LineIndex::new(&modified));
        let original_lines: Vec<&[u16]> = original_index.lines(&original).collect();
        let modified_lines: Vec<&[u16]> = modified_index.lines(&modified).collect();
        let diff = compute_lines_diff(&original_lines, &modified_lines, &OPTIONS, &InfiniteTimeout)
            .expect("取り消していない");
        let model = crate::view::project_side_by_side(&diff, &original_index, &modified_index);
        assert_eq!(model.original().total_rows(), model.modified().total_rows());
    }
}
