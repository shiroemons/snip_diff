//! 入力ペインのデリゲート（`NSTextViewDelegate` と `NSTextStorageDelegate`）。
//!
//! 踏み台だけを置き、中身は `crate::input` に渡す（設計書 6 章の 1・7）。

use std::cell::{Cell, RefCell};
use std::rc::Weak;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSTextDelegate, NSTextInputClient as _, NSTextStorage, NSTextStorageDelegate,
    NSTextStorageEditActions, NSTextView, NSTextViewDelegate,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSAttributedStringKey, NSDictionary, NSInteger, NSNotification,
    NSObject, NSObjectProtocol, NSRange, NSString, NSValue,
};

use snipdiff_core::view::Side;

use super::text_view::SnipTextView;
use super::{appkit, guarded, guarded_or};
use crate::input;
use crate::window::WindowController;

#[derive(Debug)]
pub(crate) struct InputIvars {
    pub(crate) side: Side,
    pub(crate) view: Retained<SnipTextView>,
    pub(crate) storage: Retained<NSTextStorage>,
    /// 入力の文字に常に付ける属性（等幅フォント・固定の行の高さ・外観に追従する色）。
    /// 文字の大きさを変えると差し替える。
    pub(crate) typing_attributes: RefCell<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>>,
    /// 編集を知らせる先。ウィンドウがデリゲートを持つので、循環しないよう弱参照にする。
    pub(crate) controller: Weak<WindowController>,
    /// まだ送っていない編集があるか。同じ操作の中の編集をまとめ、操作の終わり（textDidChange:）か
    /// 次のランループのどちらか先の方で 1 回だけ送るための印。
    flush_scheduled: Cell<bool>,
    /// 直前の字下げの編集で自動で入れた、空白だけの行の先頭（core の `Edit::auto_whitespace`）。次の
    /// 字下げの編集と一緒に空にする。ほかの編集が入れば位置が古くなるので消す。
    pub(crate) auto_whitespace: Cell<Option<usize>>,
}

impl InputIvars {
    pub(crate) fn new(
        side: Side,
        view: Retained<SnipTextView>,
        storage: Retained<NSTextStorage>,
        typing_attributes: Retained<NSDictionary<NSAttributedStringKey, AnyObject>>,
        controller: Weak<WindowController>,
    ) -> Self {
        Self {
            side,
            view,
            storage,
            typing_attributes: RefCell::new(typing_attributes),
            controller,
            flush_scheduled: Cell::new(false),
            auto_whitespace: Cell::new(None),
        }
    }
}

define_class!(
    // SAFETY:
    // - 親クラスの NSObject にサブクラス化の制約はない。
    // - Drop を実装していない。
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = InputIvars]
    #[derive(Debug)]
    pub(crate) struct InputDelegate;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for InputDelegate {}

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSTextDelegate for InputDelegate {
        /// 利用者の 1 回の操作（打鍵・貼り付け・取り消し）による編集を終えたときに呼ばれる。
        ///
        /// 変換中でなければ、次のランループを待たずにその場で送る。次のランループまで待つと、その前に
        /// 入力ペインの描画が入り、差分の計算の始まりが描画の分（前面の 2 万行で p50 約 2ms）遅れていた。
        /// 変換中と報告されたときは、今までどおり次のランループの `flushEdits:` に任せる。
        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, _notification: &NSNotification) {
            guarded("textDidChange:", || {
                let ivars = self.ivars();
                if ivars.flush_scheduled.get() && !ivars.view.hasMarkedText() {
                    ivars.flush_scheduled.set(false);
                    input::edits_settled(ivars);
                }
            });
        }
    }

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSTextViewDelegate for InputDelegate {
        #[unsafe(method(textView:shouldChangeTextInRanges:replacementStrings:))]
        fn should_change_text(
            &self,
            view: &NSTextView,
            ranges: &NSArray<NSValue>,
            strings: Option<&NSArray<NSString>>,
        ) -> bool {
            // panic したときは変更を通す。false を返すと打鍵が止まるため。
            guarded_or(
                "textView:shouldChangeTextInRanges:replacementStrings:",
                true,
                || input::should_change_text(view, self.ivars(), ranges, strings),
            )
        }

        #[unsafe(method(textView:doCommandBySelector:))]
        fn do_command_by_selector(&self, view: &NSTextView, command: Sel) -> bool {
            // panic したときは AppKit の既定の動作に任せる。
            guarded_or("textView:doCommandBySelector:", false, || {
                input::do_command(view, self.ivars(), command)
            })
        }

        #[unsafe(method_id(textView:shouldChangeTypingAttributes:toAttributes:))]
        fn should_change_typing_attributes(
            &self,
            _view: &NSTextView,
            _old: &NSDictionary<NSString, AnyObject>,
            _new: &NSDictionary<NSAttributedStringKey, AnyObject>,
        ) -> Retained<NSDictionary<NSAttributedStringKey, AnyObject>> {
            // NSTextView は選択が動くたびに直前の文字の属性を写すので、常に固定の属性を返す。
            // 写すだけで panic しないので、guarded は通さない。
            self.ivars().typing_attributes.borrow().clone()
        }
    }

    // SAFETY: 実装したメソッドのシグネチャは AppKit の宣言と一致している。
    unsafe impl NSTextStorageDelegate for InputDelegate {
        #[unsafe(method(textStorage:willProcessEditing:range:changeInLength:))]
        fn will_process_editing(
            &self,
            storage: &NSTextStorage,
            mask: NSTextStorageEditActions,
            range: NSRange,
            _delta: NSInteger,
        ) {
            // 編集を処理する直前なので、直した属性も同じ編集に含まれ、レイアウトマネージャーにまとめて届く。
            if mask.contains(NSTextStorageEditActions::EditedCharacters) {
                guarded("textStorage:willProcessEditing:range:changeInLength:", || {
                    input::conform_style(self.ivars(), storage, range);
                });
            }
        }

        #[unsafe(method(textStorage:didProcessEditing:range:changeInLength:))]
        fn did_process_editing(
            &self,
            _storage: &NSTextStorage,
            mask: NSTextStorageEditActions,
            range: NSRange,
            delta: NSInteger,
        ) {
            // 属性だけの変更は無視し、再計算の繰り返しを防ぐ。
            if mask.contains(NSTextStorageEditActions::EditedCharacters) {
                self.ivars().auto_whitespace.set(None);
                guarded("textStorage:didProcessEditing:range:changeInLength:", || {
                    input::storage_edited(self.ivars(), range, delta);
                });
                self.schedule_flush();
            }
        }
    }

    impl InputDelegate {
        #[unsafe(method(flushEdits:))]
        fn flush_edits(&self, _sender: Option<&AnyObject>) {
            guarded("flushEdits:", || {
                let ivars = self.ivars();
                // textDidChange: で送り済みなら何もしない。同じ入力を 2 回送ると、新しい世代が
                // 計算中の差分を取り消してしまう。
                if ivars.flush_scheduled.replace(false) {
                    input::edits_settled(ivars);
                }
            });
        }
    }
);

impl InputDelegate {
    pub(crate) fn new(mtm: MainThreadMarker, ivars: InputIvars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSObject の init は引数なしで自身を返す。
        unsafe { msg_send![super(this), init] }
    }

    /// 次のランループで `flushEdits:` を 1 回だけ呼ぶ。
    ///
    /// 変換中かどうか（`hasMarkedText`）は、いま処理中の編集が終わるまで確定しないため、
    /// その場では扱わない（設計書 6 章の 1）。
    fn schedule_flush(&self) {
        if !self.ivars().flush_scheduled.replace(true) {
            appkit::perform_after_delay(self.mtm(), self, sel!(flushEdits:), 0.0);
        }
    }
}
