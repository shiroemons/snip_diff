//! objc2 で unsafe になっている AppKit の呼び出しを、安全な関数に包む。

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{AnyThread as _, MainThreadOnly as _};
use objc2_app_kit::{
    NSAccessibilityAnnouncementKey, NSAccessibilityAnnouncementRequestedNotification,
    NSAccessibilityPostNotificationWithUserInfo, NSAccessibilityPriorityKey,
    NSAccessibilityPriorityLevel, NSAlert, NSAlertFirstButtonReturn, NSBackingStoreType,
    NSBaselineOffsetAttributeName, NSColor, NSFont, NSFontAttributeName,
    NSFontCascadeListAttribute, NSFontDescriptor, NSFontWeightRegular,
    NSForegroundColorAttributeName, NSMenuItem, NSModalResponse, NSPanel, NSParagraphStyle,
    NSParagraphStyleAttributeName, NSStringDrawing as _, NSTextView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSAttributedString, NSAttributedStringKey, NSDictionary,
    NSMutableAttributedString, NSNumber, NSObject, NSObjectNSDelayedPerforming as _, NSPoint,
    NSRange, NSRect, NSSize, NSString, NSValue, ns_string,
};

/// 標準のスタイル（タイトル・閉じる・しまう・拡大縮小）のウィンドウを作る。
pub(crate) fn new_window(mtm: MainThreadMarker, size: NSSize) -> Retained<NSWindow> {
    // SAFETY: 下で setReleasedWhenClosed(false) にし、解放は Retained に任せる。
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), size),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: ウィンドウコントローラーを使わずに作ったウィンドウは、閉じたときに
    // AppKit 側で解放されると Retained と二重解放になるため、自動解放を止める。
    unsafe { window.setReleasedWhenClosed(false) };
    window
}

/// 確認のダイアログを作る。最初のボタンが `proceed`、2 つ目が `cancel` で、`cancel` には esc を
/// 割り当てる。英語の「Cancel」でないと、AppKit は esc を自動では付けない。
pub(crate) fn confirmation(
    mtm: MainThreadMarker,
    message: &str,
    detail: &str,
    proceed: &str,
    cancel: &str,
) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(message));
    alert.setInformativeText(&NSString::from_str(detail));
    alert.addButtonWithTitle(&NSString::from_str(proceed));
    alert
        .addButtonWithTitle(&NSString::from_str(cancel))
        .setKeyEquivalent(ns_string!("\u{1b}"));
    alert
}

/// 確認のダイアログを出し、利用者が最初のボタン（`proceed`）を選んだら `true`。
pub(crate) fn confirm(
    mtm: MainThreadMarker,
    message: &str,
    detail: &str,
    proceed: &str,
    cancel: &str,
) -> bool {
    confirmation(mtm, message, detail, proceed, cancel).runModal() == NSAlertFirstButtonReturn
}

/// `alert` を `window` のシートとして出す。閉じたら、選んだボタンの番号（追加した順で、最初が 0）で
/// `done` を呼ぶ。シートを出している間の警告は AppKit が持つので、呼び出し側は手放してよい。
pub(crate) fn begin_sheet(alert: &NSAlert, window: &NSWindow, done: impl Fn(isize) + 'static) {
    let handler =
        RcBlock::new(move |response: NSModalResponse| done(response - NSAlertFirstButtonReturn));
    alert.beginSheetModalForWindow_completionHandler(window, Some(&handler));
}

/// タイトル付きで、閉じる・大きさを変えられるパネルを作る（キーボードショートカット一覧）。
pub(crate) fn new_titled_panel(mtm: MainThreadMarker, size: NSSize) -> Retained<NSPanel> {
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        NSRect::new(NSPoint::ZERO, size),
        NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: 閉じたときに AppKit 側で解放されると、Retained と二重解放になるため止める。
    unsafe { panel.setReleasedWhenClosed(false) };
    panel
}

/// 枠がなく、出してもアプリを前面にしないパネルを作る（文字の説明の浮き窓）。
pub(crate) fn new_floating_panel(mtm: MainThreadMarker) -> Retained<NSPanel> {
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        NSRect::ZERO,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: 閉じたときに AppKit 側で解放されると、Retained と二重解放になるため止める。
    unsafe { panel.setReleasedWhenClosed(false) };
    panel
}

/// nil ターゲット（レスポンダチェーン）へ action を送るメニュー項目を作る。
pub(crate) fn new_menu_item(
    mtm: MainThreadMarker,
    title: &str,
    action: Sel,
    key: &str,
) -> Retained<NSMenuItem> {
    // SAFETY: ターゲットは nil。受け手が応答しない場合、AppKit は項目を無効にするだけで送信しない。
    // action は受け手が id 1 つを受けるメソッドとして実装しているものだけを渡す。
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    }
}

/// `NSString` の中身を UTF-16 のまま写す（memcpy 相当。`to_string` は 2 万行で 9〜13ms かかった）。
///
/// ワーカーは Objective-C のオブジェクトに触らないので、渡す前にここで写す（設計書 6 章の 1）。
pub(crate) fn copy_utf16(string: &NSString) -> Vec<u16> {
    copy_utf16_range(string, NSRange::new(0, string.length()))
}

/// `NSString` の範囲を UTF-16 のまま写す。範囲が文字列の外に出るときは、内側に切り詰める。
pub(crate) fn copy_utf16_range(string: &NSString, range: NSRange) -> Vec<u16> {
    let total = string.length();
    let location = range.location.min(total);
    let len = range.length.min(total - location);
    let mut buffer = Vec::<u16>::with_capacity(len);
    let dest = NonNull::from_mut(buffer.spare_capacity_mut()).cast::<u16>();
    // SAFETY: dest は len 個以上の u16 を書ける領域の先頭で、範囲は上で文字列の内側に切り詰めた。
    // len が 0 のときは何も書かない。
    unsafe { string.getCharacters_range(dest, NSRange::new(location, len)) };
    // SAFETY: 直前の getCharacters:range: が、先頭から len 個のコードユニットをすべて書いた。
    unsafe { buffer.set_len(len) };
    buffer
}

/// SF Mono にない日本語の文字を描くフォント（ヒラギノ角ゴシック W4）。
///
/// 太さは、macOS が SF の標準の太さに組み合わせるヒラギノ（`.HiraKakuInterface-W4`）と
/// 同じ W4 にする。W3 では英数字より細く見える。
pub(crate) const JAPANESE_FONT: &str = "HiraginoSans-W4";

/// 等幅のシステムフォント（SF Mono）に、日本語のフォントを代わりの候補の先頭として付けたもの。
///
/// 代わりのフォントをシステムに任せると、言語の設定で漢字の字形が変わる
/// （中国語を優先すると `PingFang` で描く）ため、日本語のフォントを固定する（設計書 5 章）。
pub(crate) fn monospaced_font(size: f64) -> Retained<NSFont> {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let (regular, cascade_key) = unsafe { (NSFontWeightRegular, NSFontCascadeListAttribute) };
    let base = NSFont::monospacedSystemFontOfSize_weight(size, regular);
    let japanese =
        NSFontDescriptor::fontDescriptorWithName_size(&NSString::from_str(JAPANESE_FONT), size);
    let cascade = NSArray::from_retained_slice(&[japanese]);
    let attributes = NSDictionary::from_slices(&[cascade_key], &[cascade.as_ref()]);
    // SAFETY: カスケードリストの属性の値は、NSFontDescriptor の配列。
    let descriptor = unsafe {
        base.fontDescriptor()
            .fontDescriptorByAddingAttributes(&attributes)
    };
    NSFont::fontWithDescriptor_size(&descriptor, size).unwrap_or(base)
}

/// フォントと文字の色の属性。
pub(crate) fn font_attributes(
    font: &NSFont,
    color: &NSColor,
) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
    // SAFETY: 2 つとも読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let values: [&AnyObject; 2] = [font.as_ref(), color.as_ref()];
    NSDictionary::from_slices(&keys, &values)
}

/// 文字の色だけの属性（ハイライトの色を描く直前に返す）。
pub(crate) fn foreground_attributes(
    color: &NSColor,
) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
    // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let key = unsafe { NSForegroundColorAttributeName };
    let value: &AnyObject = color.as_ref();
    NSDictionary::from_slices(&[key], &[value])
}

/// 入力と差分ビューの文字に付ける属性（フォント・段落スタイル・文字の色・ベースラインの補正）。
///
/// 文字の色は外観に追従する動的な色（本文は `textColor`）を渡す。属性を付け直さずにライト / ダークが切り替わる。
pub(crate) fn text_attributes(
    font: &NSFont,
    paragraph: &NSParagraphStyle,
    baseline_offset: f64,
    color: &NSColor,
) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
    // SAFETY: 4 つとも読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let keys = unsafe {
        [
            NSFontAttributeName,
            NSParagraphStyleAttributeName,
            NSForegroundColorAttributeName,
            NSBaselineOffsetAttributeName,
        ]
    };
    let offset = NSNumber::new_f64(baseline_offset);
    let values: [&AnyObject; 4] = [
        font.as_ref(),
        paragraph.as_ref(),
        color.as_ref(),
        offset.as_ref(),
    ];
    NSDictionary::from_slices(&keys, &values)
}

/// テキストビューの文字列を、属性付きの文字列で置き換える（読み取り専用の一覧の表示）。
pub(crate) fn set_attributed_text(view: &NSTextView, text: &NSAttributedString) {
    // SAFETY: textStorage はテキストビューが持つストレージを返し、ビューが生きている間は有効。
    // ストレージの差し替えはメインスレッドで行う（NSTextView は MainThreadOnly）。
    if let Some(storage) = unsafe { view.textStorage() } {
        storage.setAttributedString(text);
    }
}

/// 入力の属性を固定する（`typingAttributes` の設定）。
pub(crate) fn set_typing_attributes(
    view: &NSTextView,
    attributes: &NSDictionary<NSAttributedStringKey, AnyObject>,
) {
    // SAFETY: 値の型は属性名ごとに AppKit が期待するもの（text_attributes で組み立てた）。
    unsafe { view.setTypingAttributes(attributes) };
}

/// UTF-16 の列から `NSString` を作る。
pub(crate) fn ns_string_from_utf16(units: &[u16]) -> Retained<NSString> {
    // SAFETY: ポインタは units の先頭で、units.len() 個のコードユニットを読める。
    // initWithCharacters:length: は読むだけで、中身を複製するので units の寿命に依存しない。
    unsafe {
        NSString::initWithCharacters_length(
            NSString::alloc(),
            NonNull::from_ref(units).cast::<u16>(),
            units.len(),
        )
    }
}

/// UTF-16 の文字列に、`text_attributes` で作った属性を付ける。
pub(crate) fn attributed_string(
    units: &[u16],
    attributes: &NSDictionary<NSAttributedStringKey, AnyObject>,
) -> Retained<NSAttributedString> {
    let string = ns_string_from_utf16(units);
    // SAFETY: 属性は text_attributes で作ったもので、各キーの値はそのキーが求める型のオブジェクト。
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &string,
            Some(attributes),
        )
    }
}

/// 文字列の `index` の文字に付いたフォント。レイアウトの後に読めば、フォントの置き換えの後の値になる。
pub(crate) fn font_at(string: &NSAttributedString, index: usize) -> Option<Retained<NSFont>> {
    // SAFETY: 属性が続く範囲は受け取らない（null を渡してよい引数）。キーは AppKit の定数。
    let value = unsafe {
        string.attribute_atIndex_effectiveRange(NSFontAttributeName, index, std::ptr::null_mut())
    }?;
    value.downcast::<NSFont>().ok()
}

/// 文字列の `index` の文字に付いた属性の並び（計測の台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn attributes_at(
    string: &NSAttributedString,
    index: usize,
) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
    // SAFETY: 属性が続く範囲は受け取らない（null を渡してよい引数）。`index` は呼び出し側が範囲内にする。
    unsafe { string.attributesAtIndex_effectiveRange(index, std::ptr::null_mut()) }
}

/// 属性の並びのフォント。
pub(crate) fn font_in(
    attributes: &NSDictionary<NSAttributedStringKey, AnyObject>,
) -> Option<Retained<NSFont>> {
    // SAFETY: AppKit の定数を読むだけ。
    let key = unsafe { NSFontAttributeName };
    attributes.objectForKey(key)?.downcast::<NSFont>().ok()
}

/// 文字列の `range` の属性を、`attributes` だけにする。
pub(crate) fn set_attributes(
    string: &NSMutableAttributedString,
    attributes: &NSDictionary<NSAttributedStringKey, AnyObject>,
    range: NSRange,
) {
    // SAFETY: 属性は text_attributes で作ったもので、各キーの値はそのキーが求める型のオブジェクト。
    unsafe { string.setAttributes_range(Some(attributes), range) };
}

/// `NSValue` の配列を `NSRange` の列にする。
pub(crate) fn ranges_from_values(values: &NSArray<NSValue>) -> Vec<NSRange> {
    values
        .iter()
        // SAFETY: AppKit が NSRange を包んだ NSValue だけを渡す配列（選択範囲・変更範囲）にだけ使う。
        .map(|value| unsafe { value.rangeValue() })
        .collect()
}

/// `NSRange` の列を `NSValue` の配列にする（`shouldChangeTextInRanges:replacementStrings:` に渡す形）。
pub(crate) fn values_from_ranges(ranges: &[NSRange]) -> Retained<NSArray<NSValue>> {
    let values: Vec<Retained<NSValue>> = ranges
        .iter()
        // SAFETY: valueWithRange: は渡した NSRange を値として包むだけで、引数に前提はない。
        .map(|&range| unsafe { NSValue::valueWithRange(range) })
        .collect();
    NSArray::from_retained_slice(&values)
}

/// テキストビューの選択範囲（複数のことがある）。
pub(crate) fn selected_ranges(view: &NSTextView) -> Vec<NSRange> {
    ranges_from_values(&view.selectedRanges())
}

/// target の selector を、メインスレッドのランループのタイマーで delay 秒後に呼ぶ。
///
/// 呼ばれる側は、id 1 つを受けて戻り値のないメソッドとして定義しておくこと。
pub(crate) fn perform_after_delay(
    _mtm: MainThreadMarker,
    target: &NSObject,
    selector: Sel,
    delay: f64,
) {
    // SAFETY: メインスレッドから予約するので、メインスレッドのランループで呼ばれる。
    // selector は id 1 つを受けて戻り値のないメソッド（呼び出し側の取り決め）。
    unsafe { target.performSelector_withObject_afterDelay(selector, None, delay) };
}

/// `work` を、メインスレッドの実行ループの次の周回で呼ぶ（GCD のメインキューの処理の外で呼ばれる）。
///
/// 台本の `gallery` が、閉じるまで戻らない確認を出すのに使う。GCD のメインキューの処理の中で出すと、
/// 閉じるまで同じキューの次の処理が動かないため。
#[cfg(feature = "e2e-driver")]
pub(crate) fn perform_in_main_run_loop(_mtm: MainThreadMarker, work: fn()) {
    let block = RcBlock::new(work);
    // SAFETY: メインスレッドの実行ループに積むので、ブロックはメインスレッドで呼ばれる。捕まえているのは
    // 関数ポインタだけで、どのスレッドに渡ってもよい。
    unsafe { objc2_foundation::NSRunLoop::mainRunLoop().performBlock(&block) };
}

/// 文字列を `attributes` で描いたときの大きさ。
pub(crate) fn string_size(
    string: &NSString,
    attributes: &NSDictionary<NSAttributedStringKey, AnyObject>,
) -> NSSize {
    // SAFETY: 属性は font_attributes などで作ったもので、各キーの値はそのキーが求める型のオブジェクト。
    unsafe { string.sizeWithAttributes(Some(attributes)) }
}

/// 文字列を描く。`point` は描いているビューの座標で、文字列の左上（反転した座標）。
pub(crate) fn draw_string(
    string: &NSString,
    point: NSPoint,
    attributes: &NSDictionary<NSAttributedStringKey, AnyObject>,
) {
    // SAFETY: 属性は text_attributes で作ったもので、各キーの値はそのキーが求める型のオブジェクト。
    unsafe { string.drawAtPoint_withAttributes(point, Some(attributes)) };
}

/// VoiceOver に `text` を読み上げさせる（`element` はアクセシビリティの要素。ウィンドウを渡す）。
///
/// 優先度は高にする。移動を続けて押したとき、前の読み上げを遮って今の位置を読ませるため。
pub(crate) fn announce(element: &NSWindow, text: &str) {
    // SAFETY: 3 つとも読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let (notification, announcement_key, priority_key) = unsafe {
        (
            NSAccessibilityAnnouncementRequestedNotification,
            NSAccessibilityAnnouncementKey,
            NSAccessibilityPriorityKey,
        )
    };
    let text = NSString::from_str(text);
    let priority = NSNumber::new_isize(NSAccessibilityPriorityLevel::High.0);
    let values: [&AnyObject; 2] = [text.as_ref(), priority.as_ref()];
    let info = NSDictionary::from_slices(&[announcement_key, priority_key], &values);
    let element: &AnyObject = element.as_ref();
    // SAFETY: 要素はウィンドウで、アクセシビリティの要素として通知を送れる。利用者情報の値の型は
    // Apple の文書のとおり（読み上げの文は文字列、優先度は NSAccessibilityPriorityLevel の数値）。
    unsafe { NSAccessibilityPostNotificationWithUserInfo(element, notification, Some(&info)) };
}
