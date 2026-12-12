//! 入力ペインと差分ペインの `NSTextView` のサブクラス。
//!
//! - コピー時の改行コード（設計書 6 章の 8）: ⌘C はメニューから `copy:` が直接届き、デリゲートを
//!   通らない。コピー・カット・ドラッグ・サービスはすべて `writeSelectionToPasteboard:types:` を
//!   通るので、ここで 1 か所にまとめる。
//! - 文書の端のすき間（設計書 4 章）: 差分ペインのすき間は段落の前後の間隔で取るが、TextKit は
//!   文書の先頭の段落の前の間隔を捨て、文字のない最後の行（extra line fragment）の後ろの間隔を
//!   入れない。そこで、1 行目の前のすき間はテキストコンテナの上の余白で、空の最後の行の後ろの
//!   すき間はビューの下の余白で取り、どちらもビューの背景として描く。
//! - 不可視・紛らわしい文字の枠（設計書 5 章の前景）: 文字を描いた後に、描き直す範囲の分だけ描く。
//!   枠の元（検出の結果と、表示中のテキストとの位置の対応）は、ウィンドウが渡してビューが持つ。

use std::cell::{Cell, RefCell};
use std::ops::Range;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread as _, DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSDragOperation, NSDraggingInfo, NSEvent, NSLayoutManager, NSPasteboard, NSPasteboardType,
    NSPasteboardTypeString, NSResponder, NSText, NSTextContainer, NSTextView, NSTrackingArea,
    NSTrackingAreaOptions, NSView,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
    ns_string,
};

use super::diff_layout::DiffLayoutManager;
use super::{guarded, guarded_or};
use crate::control_glyphs::ControlStyle;
use snipdiff_core::text::Eol;
use snipdiff_core::unicode::{Mark, PaneMarks};

#[derive(Debug)]
pub(crate) struct TextViewIvars {
    /// コピー時に付ける改行コード。入力ペインと Side by Side の差分ペインはその側、
    /// Unified の差分ビューは After 側の値を入れる。正本は session で、変わったら写す。
    eol: Cell<Eol>,
    /// 文書の端のすき間の高さ（pt）。入力ペインは両方 0。
    edges: Cell<EdgeGaps>,
    /// 制御文字の記号の描き方。ウィンドウが書式（`TextStyle`）から写す。
    controls: Cell<ControlStyle>,
    /// 枠を描く文字。検出の結果がまだないか、検出しない設定なら `None`。
    unicode: RefCell<Option<PaneMarks>>,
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

        // ドラッグ＆ドロップは文字列だけを受け付ける（設計書 6 章の 6）。書式なしのテキストビューは、
        // 既定ではファイルのドロップも受け、ファイルのパスを入れる。現行版もファイルを開かせないために
        // D&D を止めている。選択した文字列のドラッグ（移動）は文字列の型で動く。
        // SAFETY: シグネチャは NSTextView の acceptableDragTypes と一致している（引数なし、配列を返す）。
        #[unsafe(method_id(acceptableDragTypes))]
        fn acceptable_drag_types(&self) -> Retained<NSArray<NSPasteboardType>> {
            super::pasteboard::droppable_types()
        }

        // ⌘V（paste:）はここを通る。大きな文字列は確かめてから貼る（設計書 6 章の 5）。
        // SAFETY: シグネチャは NSTextView の readSelectionFromPasteboard: と一致している。
        #[unsafe(method(readSelectionFromPasteboard:))]
        fn read_selection_from_pasteboard(&self, pboard: &NSPasteboard) -> bool {
            // 確かめる処理で panic したら、貼り付けを止めない側に倒す。
            let proceed = guarded_or("readSelectionFromPasteboard:", true, || {
                crate::large_paste::confirm(self.mtm(), pboard)
            });
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            proceed && unsafe { msg_send![super(self), readSelectionFromPasteboard: pboard] }
        }

        // Finder からのファイルのドラッグにはファイル名の文字列の型も付くことがあるので、型を絞るだけ
        // では断れない。ファイルの URL を含むドラッグは、文字列の型があっても受け付けない。
        // SAFETY: シグネチャは NSTextView の dragOperationForDraggingInfo:type: と一致している。
        #[unsafe(method(dragOperationForDraggingInfo:type:))]
        fn drag_operation(
            &self,
            info: &ProtocolObject<dyn NSDraggingInfo>,
            kind: &NSPasteboardType,
        ) -> NSDragOperation {
            // 判定で panic したら、断る側に倒す。
            if guarded_or("dragOperationForDraggingInfo:type:", true, || {
                super::pasteboard::has_file(&info.draggingPasteboard())
            }) {
                return NSDragOperation::None;
            }
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), dragOperationForDraggingInfo: info, type: kind] }
        }

        // 差分ペインの折りたたみの帯は、テキストにない段（すき間）に描いた絵なので、押したことは
        // ここで拾う。帯の上でなければ、選択などはテキストビューに任せる。
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            crate::unicode::hide_description();
            let handled = guarded("mouseDown:", || {
                crate::window::fold_band_clicked(self, event.locationInWindow())
            });
            if !handled {
                // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
                unsafe { msg_send![super(self), mouseDown: event] }
            }
        }

        // 文字の説明の浮き窓（設計書 8 章）: 説明のある文字の上にポインタが来たら出し、ほかの所へ動くか、
        // ビューから出るか、打鍵・スクロール・クリックで閉じる。
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), mouseMoved: event] }
            guarded("mouseMoved:", || {
                let point = self.convertPoint_fromView(event.locationInWindow(), None);
                crate::unicode::pointer_moved(self, point);
            });
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) {
            crate::unicode::hide_description();
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), mouseExited: event] }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            crate::unicode::hide_description();
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), scrollWheel: event] }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            crate::unicode::hide_description();
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), keyDown: event] }
        }

        // 編集メニューの「カーソル位置の文字の説明を表示」。キーボードの利用者がマウスを置かずに説明を
        // 読めるよう、浮き窓に出し、VoiceOver にも読ませる。
        #[unsafe(method(showCharacterDescription:))]
        fn show_character_description(&self, _sender: Option<&AnyObject>) {
            guarded("showCharacterDescription:", || {
                crate::unicode::describe_caret(self);
            });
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

        // 描く前に、表示範囲を描く内部のレイヤーの形式を 1 画素 4 バイトにする（`limit_backing_format`）。
        // AppKit が形式を選び直したとき（画面を移ったときなど）にも戻せるよう、描くたびに確かめる。
        #[unsafe(method(viewWillDraw))]
        fn view_will_draw(&self) {
            // SAFETY: 親クラスの同じメソッドを呼ぶ。
            unsafe { msg_send![super(self), viewWillDraw] }
            guarded("viewWillDraw", || limit_backing_format(self));
        }

        // 文字を描いた後に、不可視・紛らわしい文字の枠を描く。計測用のビルドでは、入力ペインに文字が
        // 描かれた時刻と描画の時間も取る（設計書 16 章の「入力ペインの描画」と「スクロール」）。
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            #[cfg(feature = "e2e-driver")]
            let started = std::time::Instant::now();
            // SAFETY: 親クラスの同じメソッドを、受け取った引数のまま呼ぶ。
            unsafe { msg_send![super(self), drawRect: dirty] }
            guarded("drawRect:", || {
                self.draw_control_glyphs(dirty);
                self.draw_unicode_marks(dirty);
            });
            cfg_select! {
                feature = "e2e-driver" => {
                    let drawing = started.elapsed();
                    guarded("drawRect:", || {
                        crate::e2e::record_drawing_appearance(self);
                        crate::e2e::view_drawn(self, drawing);
                    });
                }
                _ => {}
            }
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
            controls: Cell::default(),
            unicode: RefCell::new(None),
        });
        // SAFETY: initWithFrame:textContainer: は NSTextView の指定イニシャライザで、
        // 引数の型は宣言と一致している。テキストコンテナを渡すので TextKit 1 で動く。
        let view: Retained<Self> =
            unsafe { msg_send![super(this), initWithFrame: frame, textContainer: Some(container)] };
        // ポインタの動きを受け取る（文字の説明の浮き窓）。範囲は見えている部分なので、スクロールしても
        // 付け直さなくてよい。前面のアプリのときだけ受ける（ツールチップと同じ）。
        let owner: &AnyObject = &view;
        // SAFETY: owner は追跡領域を付けるビュー自身で、追跡領域（ビューが持つ）より長く生きる。
        // userInfo は使わない。
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                NSTrackingAreaOptions::MouseMoved
                    | NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveInActiveApp
                    | NSTrackingAreaOptions::InVisibleRect,
                Some(owner),
                None,
            )
        };
        view.addTrackingArea(&area);
        view
    }

    /// レイアウトマネージャーとテキストコンテナを借りて `f` を呼ぶ。どちらかがなければ `None`。
    pub(crate) fn with_layout<R>(
        &self,
        f: impl FnOnce(&NSLayoutManager, &NSTextContainer) -> R,
    ) -> Option<R> {
        // SAFETY: テキストビューはレイアウトマネージャーとテキストコンテナを保持しないが、ペイン
        // （`TextPane`）がビューと同じ間だけ保持しているので、呼んでいる間は生きている。
        let layout = unsafe { self.layoutManager() }?;
        // SAFETY: 同上。
        let container = unsafe { self.textContainer() }?;
        Some(f(&layout, &container))
    }

    /// 位置 `offset` の文字の枠。
    pub(crate) fn unicode_mark_at(&self, offset: usize) -> Option<Mark> {
        self.ivars()
            .unicode
            .borrow()
            .as_ref()
            .and_then(|marks| marks.at(offset))
    }

    /// コピー時に付ける改行コード。
    pub(crate) fn eol(&self) -> Eol {
        self.ivars().eol.get()
    }

    pub(crate) fn set_eol(&self, eol: Eol) {
        self.ivars().eol.set(eol);
    }

    /// 制御文字の記号の描き方を差し替える。記号の幅が変わるときのレイアウトのやり直しは、書式を付け直す
    /// 呼び出し側が頼む。
    pub(crate) fn set_control_style(&self, controls: ControlStyle) {
        self.ivars().controls.set(controls);
    }

    fn draw_control_glyphs(&self, dirty: NSRect) {
        let controls = self.ivars().controls.get();
        self.with_layout(|layout, container| {
            crate::control_glyphs::draw(self, layout, container, controls, dirty);
        });
    }

    /// 枠を描く文字を差し替える。見えている範囲の枠が変わるときだけ、見えている範囲を描き直す。
    /// 検出の結果は打鍵ごとに届くが、枠のない文書や枠の動かない編集では何も変わらず、毎回描き直すと
    /// 打鍵の描画が延びる（変わらなかったペインまで全体を描き直していた）。
    pub(crate) fn set_unicode_marks(&self, marks: Option<PaneMarks>) {
        let visible = self.visible_chars();
        let shown = |marks: Option<&PaneMarks>| {
            marks.map_or_else(Vec::new, |marks| marks.in_range(visible.clone()))
        };
        let before = shown(self.ivars().unicode.borrow().as_ref());
        let after = shown(marks.as_ref());
        self.ivars().unicode.replace(marks);
        if before != after {
            self.setNeedsDisplayInRect(self.visibleRect());
        }
    }

    /// 見えている範囲の文字。まだレイアウトしていない所は描かれていないので、レイアウトを足さずに引く
    /// （その所は、レイアウトして描くときに新しい枠を読む）。
    fn visible_chars(&self) -> Range<usize> {
        self.with_layout(|layout, container| {
            let origin = self.textContainerOrigin();
            let visible = self.visibleRect();
            let rect = NSRect::new(
                NSPoint::new(visible.origin.x - origin.x, visible.origin.y - origin.y),
                visible.size,
            );
            let glyphs = layout
                .glyphRangeForBoundingRectWithoutAdditionalLayout_inTextContainer(rect, container);
            let chars = super::diff_layout::char_range_for_glyphs(layout, glyphs);
            chars.location..chars.end()
        })
        .unwrap_or(0..0)
    }

    /// 表示中のテキストに編集が 1 つ加わった（`EditWindow::record` と同じ引数）。描き直しは、
    /// 編集した行を AppKit が描き直すので頼まない。
    pub(crate) fn record_unicode_edit(&self, at: usize, removed: usize, inserted: usize) {
        if let Some(marks) = self.ivars().unicode.borrow_mut().as_mut() {
            marks.record(at, removed, inserted);
        }
    }

    /// 全文で枠を描く文字の範囲と、その文字。枠の元がなければ `None`。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn unicode_mark_ranges(&self) -> Option<Vec<(Range<usize>, u32)>> {
        let length = self.string().length();
        self.ivars().unicode.borrow().as_ref().map(|marks| {
            marks
                .in_range(0..length)
                .into_iter()
                .map(|mark| (mark.range, mark.code_point))
                .collect()
        })
    }

    fn draw_unicode_marks(&self, dirty: NSRect) {
        let marks = self.ivars().unicode.borrow();
        let Some(marks) = marks.as_ref() else {
            return;
        };
        self.with_layout(|layout, container| {
            crate::unicode::draw_marks(self, layout, container, marks, dirty);
        });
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

/// テキストのビューの表示範囲を描く内部のレイヤーを、1 成分 8 ビット（1 画素 4 バイト）の形式にする。
///
/// AppKit は、ビューが描く中身を、ビューのレイヤーの下の内部のレイヤーに描き、その形式を自動にする。
/// 自動の形式は画面が対応する形式から選ばれ、HDR の画面（Pro Display XDR や、ノート型の内蔵の XDR の画面）では
/// 1 成分 16 ビットの浮動小数点（1 画素 8 バイト）になる。テキストのビューが描くのは EDR の明るさを使わない
/// 色だけなので、8 ビットで足りる。ウィンドウの大きさで決まる表示用のバッファー（4 枚のペインで約 35 MiB）が
/// 半分になる（設計書 16 章）。
///
/// 描く色、ウィンドウの色の深さと色空間、ビューのレイヤーの形式とダイナミックレンジを変えても、この形式は
/// 変わらなかった。公開 API でこの形式を指定する方法はない。そこで、自動の形式になっている下のレイヤーの
/// うち、サブビューのものでない（delegate がない）ものにだけ、公開の `CALayer` の API で形式を指定する。
/// 将来の macOS で内部の作りが変わったときは、何もせず、今の形式のまま描く。
fn limit_backing_format(view: &NSView) {
    for layer in automatic_backing_layers(view) {
        // SAFETY: CALayer の contentsFormat の setter で、引数は CA の形式の名前の文字列。
        // kCAContentsFormatRGBA8Uint の値は "RGBA8"。
        let _: () = unsafe { msg_send![&*layer, setContentsFormat: ns_string!("RGBA8")] };
    }
}

/// ビューのレイヤーの直下で、AppKit の自動の形式のままになっている内部のレイヤー。
pub(crate) fn automatic_backing_layers(view: &NSView) -> Vec<Retained<AnyObject>> {
    // SAFETY: NSView の layer は CALayer か nil を返す。
    let layer: Option<Retained<AnyObject>> = unsafe { msg_send![view, layer] };
    let Some(layer) = layer else {
        return Vec::new();
    };
    // SAFETY: CALayer の sublayers は CALayer の配列か nil を返す。
    let sublayers: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![&*layer, sublayers] };
    let Some(sublayers) = sublayers else {
        return Vec::new();
    };
    sublayers
        .iter()
        .filter(|sublayer| {
            // サブビューのレイヤーは、delegate にそのビューを持つ。
            // SAFETY: CALayer の delegate は CALayerDelegate か nil を返す。
            let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&**sublayer, delegate] };
            // SAFETY: CALayer の contentsFormat は形式の名前の文字列を返す。
            let format: Option<Retained<NSString>> =
                unsafe { msg_send![&**sublayer, contentsFormat] };
            // AppKit が内部のレイヤーに付ける自動の形式の名前。描く画面が対応する形式から選ぶ。
            delegate.is_none()
                && format
                    .is_some_and(|format| format.isEqualToString(ns_string!("AutomaticAppKit")))
        })
        .collect()
}
