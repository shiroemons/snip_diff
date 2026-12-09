//! コピー時の改行コードを付けるための `NSTextView` のサブクラス（設計書 6 章の 8）。
//!
//! ⌘C はメニューから `copy:` が直接届き、デリゲートを通らない。コピー・カット・ドラッグ・
//! サービスはすべて `writeSelectionToPasteboard:types:` を通るので、ここで 1 か所にまとめる。

use objc2::rc::Retained;
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardType, NSPasteboardTypeString, NSResponder, NSText, NSTextContainer,
    NSTextView, NSView,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSObject, NSObjectProtocol, NSRect};

use super::guarded;
use snipdiff_core::text::Eol;

#[derive(Debug)]
pub(crate) struct TextViewIvars {
    /// コピー時に付ける改行コード。入力ペインと Side by Side の差分ペインはその側、
    /// Unified の差分ビューは After 側の値を入れる。
    eol: Eol,
}

define_class!(
    // SAFETY:
    // - NSTextView のサブクラス化に制約はない（AppKit がサブクラス化を想定している）。
    // - Drop を実装していない。
    #[unsafe(super(NSTextView, NSText, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TextViewIvars]
    #[derive(Debug)]
    pub(crate) struct SnipTextView;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for SnipTextView {}

    impl SnipTextView {
        // SAFETY: シグネチャは NSTextView の writeSelectionToPasteboard:types: と一致している。
        #[unsafe(method(writeSelectionToPasteboard:types:))]
        fn write_selection_to_pasteboard(
            &self,
            pboard: &NSPasteboard,
            _types: &NSArray<NSPasteboardType>,
        ) -> bool {
            guarded("writeSelectionToPasteboard:types:", || {
                self.write_selection_as_plain_text(pboard)
            })
        }

        // 計測用。入力ペインに文字が描かれた時刻と、描画の時間を取る（設計書 16 章の「入力ペインの描画」と
        // 「スクロール」）。
        #[cfg(feature = "e2e-driver")]
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            let started = std::time::Instant::now();
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), drawRect: dirty] }
            let drawing = started.elapsed();
            guarded("drawRect:", || crate::e2e::view_drawn(self, drawing));
        }

        // 計測用。`SNIPDIFF_NO_OVERDRAW=1` なら、レスポンシブスクロールの先描き（表示範囲の外を先に描いて
        // 溜めておくこと）を止め、表示範囲だけを用意する。前面でだけメモリが増える原因を切り分けるため。
        #[cfg(feature = "e2e-driver")]
        #[unsafe(method(prepareContentInRect:))]
        fn prepare_content_in_rect(&self, rect: NSRect) {
            let rect = if crate::e2e::overdraw_disabled() {
                self.visibleRect()
            } else {
                rect
            };
            // SAFETY: 親クラスの同じメソッドを、同じ型の引数で呼ぶ。
            unsafe { msg_send![super(self), prepareContentInRect: rect] }
        }
    }
);

impl SnipTextView {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        container: &NSTextContainer,
        eol: Eol,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TextViewIvars { eol });
        // SAFETY: initWithFrame:textContainer: は NSTextView の指定イニシャライザで、
        // 引数の型は宣言と一致している。テキストコンテナを渡すので TextKit 1 で動く。
        unsafe { msg_send![super(this), initWithFrame: frame, textContainer: Some(container)] }
    }

    /// 選択範囲を、改行コードを変換した文字列の型だけでペーストボードに書く。
    ///
    /// super は呼ばない。super に任せると RTF などほかの型に LF のまま載り、
    /// 型の間で改行が食い違うため。属性付きのコピーは差分ツールには要らない。
    fn write_selection_as_plain_text(&self, pboard: &NSPasteboard) -> bool {
        let Some(text) = crate::eol::selected_text_for_copy(self, self.ivars().eol) else {
            return false;
        };
        // SAFETY: 読み取るだけの extern static で、AppKit の読み込み後は常に有効。
        let string_type = unsafe { NSPasteboardTypeString };
        let types = NSArray::from_slice(&[string_type]);
        // SAFETY: types は NSPasteboardType の配列で、owner は使わない（遅延の書き込みをしない）。
        unsafe { pboard.declareTypes_owner(&types, None) };
        pboard.setString_forType(&text, string_type)
    }
}
