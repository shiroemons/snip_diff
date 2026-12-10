//! 入力ペインの編集の扱い（設計書 6 章の 1・7）。

use objc2::rc::Retained;
use objc2_app_kit::{NSTextInputClient as _, NSTextStorage, NSTextView};
use objc2_foundation::{NSArray, NSAttributedString, NSRange, NSString, NSValue};
use snipdiff_core::text::{self, LF};

use crate::eol;
use crate::ffi;
use crate::ffi::input_delegate::InputIvars;

/// 置き換えの直前に呼ばれる。CR を含む置き換えは LF に直して自分で書き込み、`false` を返す。
///
/// 複数形の `textView:shouldChangeTextInRanges:replacementStrings:` を実装すると、AppKit は
/// 単数形の代わりにこちらを呼ぶので、貼り付け・ドロップ・IME の確定がすべてここを通る。
pub(crate) fn should_change_text(
    view: &NSTextView,
    ivars: &InputIvars,
    ranges: &NSArray<NSValue>,
    strings: Option<&NSArray<NSString>>,
) -> bool {
    // 置き換え文字列がないのは属性だけの変更。変換中の文字列は確定した後の挿入で直す。
    let Some(strings) = strings else {
        return true;
    };
    if view.hasMarkedText() {
        return true;
    }
    let replacements: Vec<_> = strings
        .iter()
        .map(|string| ffi::appkit::copy_utf16(&string))
        .collect();
    if !replacements.iter().any(|units| text::contains_cr(units)) {
        return true;
    }
    let affected = ffi::appkit::ranges_from_values(ranges);
    let current = ivars.storage.string();
    let normalized: Vec<_> = affected
        .iter()
        .zip(&replacements)
        .map(|(range, units)| {
            let next = ffi::appkit::copy_utf16_range(&current, NSRange::new(range.end(), 1));
            eol::normalize_insertion(units, next == [LF]).into_owned()
        })
        .collect();
    replace_with_normalized(view, ivars, ranges, &affected, &normalized);
    false
}

/// 正規化した文字列で置き換える。取り消しは 1 回で戻る単位にし、操作名は「ペースト」にする。
///
/// 文字は入力の書式（`typing_attributes`）を付けて入れる。`replaceCharactersInRange:withString:` は前後の
/// 文字の属性を引き継ぐので、空のペインに入れると属性がなく、既定のフォント（12pt）になる。
fn replace_with_normalized(
    view: &NSTextView,
    ivars: &InputIvars,
    ranges: &NSArray<NSValue>,
    affected: &[NSRange],
    normalized: &[Vec<u16>],
) {
    let replacements: Vec<Retained<NSAttributedString>> = normalized
        .iter()
        .map(|units| ffi::appkit::attributed_string(units, &ivars.typing_attributes.borrow()))
        .collect();
    let strings: Vec<Retained<NSString>> = replacements
        .iter()
        .map(|replacement| replacement.string())
        .collect();
    view.breakUndoCoalescing();
    // 取り消しの登録は shouldChangeTextInRanges が行う。ここでデリゲートがもう一度呼ばれるが、
    // CR はもうないのでそのまま通る。
    let replacement_strings = NSArray::from_retained_slice(&strings);
    if !view.shouldChangeTextInRanges_replacementStrings(ranges, Some(&replacement_strings)) {
        return;
    }
    let storage = &ivars.storage;
    storage.beginEditing();
    // 後ろから置き換えると、前の範囲の位置がずれない（AppKit が渡す範囲は昇順で重ならない）。
    for (range, replacement) in affected.iter().zip(&replacements).rev() {
        storage.replaceCharactersInRange_withAttributedString(*range, replacement);
    }
    storage.endEditing();
    view.didChangeText();
    view.breakUndoCoalescing();
    if let Some(undo) = view.undoManager() {
        undo.setActionName(&NSString::from_str("ペースト"));
    }
    // 自分で置き換えると選択が挿入した文字列の後ろに移らないので、末尾に置く。
    if let Some(caret) = caret_after(affected, normalized) {
        let at = NSRange::new(caret, 0);
        view.setSelectedRange(at);
        view.scrollRangeToVisible(at);
    }
}

/// 全文を置き換える（貼り付けて置換・クリア・入替）。取り消しは 1 回で戻る単位にし、カーソルは先頭に
/// 置いて先頭を表示する（Monaco の `setValue` と同じ）。
///
/// 文字は `replacement` の属性で入れる。`replaceCharactersInRange:withString:` は前後の文字の属性を
/// 引き継ぐので、空のペインに入れると属性がなく、等幅フォントにならない。
pub(crate) fn replace_all(
    view: &NSTextView,
    storage: &NSTextStorage,
    replacement: &NSAttributedString,
) {
    commit_marked_text(view);
    let whole = NSRange::new(0, storage.length());
    view.breakUndoCoalescing();
    // 取り消しの登録は shouldChangeTextInRange が行う。デリゲートも呼ばれるが、改行は LF にしてあるので
    // そのまま通る。
    if !view.shouldChangeTextInRange_replacementString(whole, Some(&replacement.string())) {
        return;
    }
    storage.replaceCharactersInRange_withAttributedString(whole, replacement);
    view.didChangeText();
    view.breakUndoCoalescing();
    let start = NSRange::new(0, 0);
    view.setSelectedRange(start);
    view.scrollRangeToVisible(start);
}

/// 変換中の文字があれば、インプットメソッドに変換を終えさせ、今の文字のまま確定する。
///
/// メニューの ⌘ のキーは変換中でもインプットメソッドより先に届く。変換中の範囲を残したまま全文を
/// 置き換えると、その範囲が文書の外を指す。
pub(crate) fn commit_marked_text(view: &NSTextView) {
    if !view.hasMarkedText() {
        return;
    }
    if let Some(context) = view.inputContext() {
        context.discardMarkedText();
    }
    view.unmarkText();
}

/// 置き換えた後の、最後に挿入した文字列の末尾の位置。
fn caret_after(affected: &[NSRange], inserted: &[Vec<u16>]) -> Option<usize> {
    let ((last, earlier), (last_inserted, earlier_inserted)) =
        affected.split_last().zip(inserted.split_last())?;
    // 前の範囲はすべて last より前にあるので、削った長さの合計は last.location を超えない。
    let removed: usize = earlier.iter().map(|range| range.length).sum();
    let added: usize = earlier_inserted.iter().map(Vec::len).sum();
    Some(last.location - removed + added + last_inserted.len())
}

/// `NSTextStorage` が文字の編集を処理する直前に、入った文字の書式を入力の書式にそろえる。
///
/// 取り消しとやり直しは、消したときの書式のまま文字を戻す。文字の大きさを変えた後に戻すと、その文字
/// だけが古い大きさになる。書式なしのテキストなので、書式は全体で 1 つにする。フォントが同じなら
/// 触らない（打鍵のたびに属性を付け直さない。変換中の文字の下線も同じフォントで、残る）。
pub(crate) fn conform_style(ivars: &InputIvars, storage: &NSTextStorage, range: NSRange) {
    if range.length == 0 {
        return;
    }
    let attributes = ivars.typing_attributes.borrow();
    let font = ffi::appkit::font_in(&attributes);
    if ffi::appkit::font_at(storage, range.location) == font {
        return;
    }
    ffi::appkit::set_attributes(storage, &attributes, range);
}

/// `NSTextStorage` が文字の編集を処理した。`range` は編集の後の範囲、`delta` は長さの増減。
///
/// ハイライトの色の位置の対応を、その場で編集に合わせる（解析の結果が届くまでの間も、編集より
/// 後ろの文字に正しい色を引くため）。変換中の文字の編集も含める。
pub(crate) fn storage_edited(ivars: &InputIvars, range: NSRange, delta: isize) {
    let Some(controller) = ivars.controller.upgrade() else {
        return;
    };
    // 編集の前の長さ = 後の長さ − 増減。AppKit が渡す値なら負にならない。
    let Some(removed) = delta
        .checked_neg()
        .and_then(|shrink| range.length.checked_add_signed(shrink))
    else {
        crate::diag::log!("編集の範囲が不正: {range:?}, 増減 {delta}");
        return;
    };
    controller.input_edited(ivars.side, range.location, removed, range.length);
}

/// 編集が落ち着いたとき（次のランループ）に呼ばれる。変換中でなければ全文を写して知らせる。
pub(crate) fn edits_settled(ivars: &InputIvars) {
    let Some(controller) = ivars.controller.upgrade() else {
        return;
    };
    // 変換中は送らず、ステータスバーに「変換中…」を出す。確定すると文字の変更として届くので、そのときに
    // 送る。
    if ivars.view.hasMarkedText() {
        controller.composition_changed();
        return;
    }
    let units = ffi::appkit::copy_utf16(&ivars.storage.string());
    controller.input_changed(ivars.side, units);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 置き換えた後のカーソルは最後に挿入した文字列の末尾() {
        // [0, 1) を 3 文字に、[5, 7) を 1 文字に置き換える。後ろの範囲は 5 - 1 + 3 = 7 から始まる。
        let affected = [NSRange::new(0, 1), NSRange::new(5, 2)];
        let inserted = [vec![1, 2, 3], vec![4]];
        assert_eq!(caret_after(&affected, &inserted), Some(8));
    }

    #[test]
    fn 置き換えがなければカーソルは動かさない() {
        assert_eq!(caret_after(&[], &[]), None);
    }
}
