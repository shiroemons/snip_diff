//! 入力ペインと差分ペインの `NSTextView` のサブクラス。
//!
//! - コピー時の改行コード（設計書 6 章の 8）: ⌘C はメニューから `copy:` が直接届き、デリゲートを
//!   通らない。コピー・カット・ドラッグ・サービスはすべて `writeSelectionToPasteboard:types:` を
//!   通るので、ここで 1 か所にまとめる。
//! - 文書の端のすき間（設計書 4 章）: 差分ペインのすき間は段落の前後の間隔で取るが、TextKit は
//!   文書の先頭の段落の前の間隔を捨て、文字のない最後の行（extra line fragment）の後ろの間隔を
//!   入れない。そこで、1 行目の前のすき間はテキストコンテナの上の余白で、空の最後の行の後ろの
//!   すき間はビューの下の余白で取り、どちらもビューの背景として描く。

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::{DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSEvent, NSPasteboard, NSPasteboardType, NSPasteboardTypeString, NSResponder, NSText,
    NSTextContainer, NSTextView, NSView,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize,
};

use super::diff_layout::DiffLayoutManager;
use super::guarded;
use snipdiff_core::text::Eol;

#[derive(Debug)]
pub(crate) struct TextViewIvars {
    /// コピー時に付ける改行コード。入力ペインと Side by Side の差分ペインはその側、
    /// Unified の差分ビューは After 側の値を入れる。正本は session で、変わったら写す。
    eol: Cell<Eol>,
    /// 文書の端のすき間の高さ（pt）。入力ペインは両方 0。
    edges: Cell<EdgeGaps>,
}

/// 差分ペインの文書の端のすき間の高さ（pt）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct EdgeGaps {
    /// 1 行目の前。テキストコンテナの上の余白にする。
    pub(crate) top: f64,
    /// 文字のない最後の行の後ろ。ビューの下の余白にする。
    pub(crate) bottom: f64,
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

        // 差分ペインの折りたたみの帯は、テキストにない段（すき間）に描いた絵なので、押したことは
        // ここで拾う。帯の上でなければ、選択などはテキストビューに任せる。
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let handled = guarded("mouseDown:", || {
                crate::window::fold_band_clicked(self, event.locationInWindow())
            });
            if !handled {
                // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
                unsafe { msg_send![super(self), mouseDown: event] }
            }
        }

        // 文書の先頭のすき間の分だけ、テキストコンテナを下げる。行の y（line fragment の矩形は
        // コンテナの座標）とスクロールの位置の計算は、この原点から測る。
        #[unsafe(method(textContainerOrigin))]
        fn text_container_origin(&self) -> NSPoint {
            // SAFETY: 親クラスの同じメソッドを呼ぶ（引数なし、NSPoint を返す）。
            let origin: NSPoint = unsafe { msg_send![super(self), textContainerOrigin] };
            NSPoint::new(origin.x, origin.y + self.ivars().edges.get().top)
        }

        // TextKit はレイアウトに合わせてビューの高さを決めるとき、レイアウトした高さと
        // textContainerInset だけを見る。上下の余白の分を足す。
        #[unsafe(method(setConstrainedFrameSize:))]
        fn set_constrained_frame_size(&self, desired: NSSize) {
            let edges = self.ivars().edges.get();
            let size = NSSize::new(desired.width, desired.height + edges.top + edges.bottom);
            // SAFETY: 親クラスの同じメソッドを、高さだけ変えた引数で呼ぶ。
            unsafe { msg_send![super(self), setConstrainedFrameSize: size] }
        }

        // 文書の端（1 行目の前のすき間と、空の最後の行の前後）は、ここで描く。グリフのある行の矩形の
        // 外にあるので、レイアウトマネージャーの描画（グリフの範囲ごと）は、空の文書では呼ばれず、
        // 端だけが描き直しになったときにも呼ばれない。空の最後の行の前のすき間は余白でなく行の矩形で
        // 取るので、余白の有無にかかわらず呼ぶ。
        #[unsafe(method(drawViewBackgroundInRect:))]
        fn draw_view_background(&self, rect: NSRect) {
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), drawViewBackgroundInRect: rect] }
            guarded("drawViewBackgroundInRect:", || self.draw_edge_gaps());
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
    }
);

impl SnipTextView {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        container: &NSTextContainer,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TextViewIvars {
            // ウィンドウが session の値を写すまでの初期値。
            eol: Cell::new(Eol::Lf),
            edges: Cell::default(),
        });
        // SAFETY: initWithFrame:textContainer: は NSTextView の指定イニシャライザで、
        // 引数の型は宣言と一致している。テキストコンテナを渡すので TextKit 1 で動く。
        unsafe { msg_send![super(this), initWithFrame: frame, textContainer: Some(container)] }
    }

    /// コピー時に付ける改行コード。
    pub(crate) fn eol(&self) -> Eol {
        self.ivars().eol.get()
    }

    pub(crate) fn set_eol(&self, eol: Eol) {
        self.ivars().eol.set(eol);
    }

    /// 文書の端のすき間の高さを変える。
    pub(crate) fn set_edge_gaps(&self, gaps: EdgeGaps) {
        let edges = &self.ivars().edges;
        if edges.get() == gaps {
            return;
        }
        edges.set(gaps);
        self.invalidateTextContainerOrigin();
        self.fit_height();
        self.setNeedsDisplay(true);
    }

    /// テキストが変わらなくても、余白に合わせてビューの高さを決め直す（`setConstrainedFrameSize:` で
    /// 余白を足す）。
    ///
    /// `sizeToFit` は文書の全体をレイアウトする（2 万行で約 230ms）ので使わない。TextKit がビューの
    /// 高さを決めるときと同じく、いまの使用領域（連続しないレイアウトでは推定を含む）から求める。
    fn fit_height(&self) {
        // SAFETY: テキストビューはレイアウトマネージャーを保持しないが、ペインがビューと同じ間だけ
        // 保持しているので、この呼び出しの間は生きている。
        let layout = unsafe { self.layoutManager() };
        // SAFETY: テキストコンテナも同じく、ペインがビューと同じ間だけ保持している。
        let container = unsafe { self.textContainer() };
        let (Some(layout), Some(container)) = (layout, container) else {
            return;
        };
        let used = layout.usedRectForTextContainer(&container);
        let inset = self.textContainerInset();
        self.setConstrainedFrameSize(NSSize::new(
            self.frame().size.width,
            2.0f64.mul_add(inset.height, used.size.height),
        ));
    }

    fn draw_edge_gaps(&self) {
        // すき間を持つのは差分ペインだけで、そのレイアウトマネージャーはすき間を知っている。
        // SAFETY: テキストビューはレイアウトマネージャーを保持しないが、ペイン（`TextPane` と
        // `DiffPane`）がビューと同じ間だけ保持しているので、描いている間は生きている。
        let layout = unsafe { self.layoutManager() };
        let Some(layout) = layout.and_then(|layout| layout.downcast::<DiffLayoutManager>().ok())
        else {
            return;
        };
        layout.draw_edge_gaps(self.textContainerOrigin());
    }

    /// 選択範囲を、改行コードを変換した文字列の型だけでペーストボードに書く。
    ///
    /// super は呼ばない。super に任せると RTF などほかの型に LF のまま載り、
    /// 型の間で改行が食い違うため。属性付きのコピーは差分ツールには要らない。
    fn write_selection_as_plain_text(&self, pboard: &NSPasteboard) -> bool {
        let Some(text) = crate::eol::selected_text_for_copy(self, self.eol()) else {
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
