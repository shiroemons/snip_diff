//! 行番号のガター（`NSRulerView` のサブクラス）。踏み台だけを置き、描く中身は `crate::gutter` が決める。

use objc2::rc::Retained;
use objc2::{MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSResponder, NSRulerOrientation, NSRulerView, NSScrollView, NSView};
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSRect};

use super::guarded;
use crate::gutter::{self, Gutter};

define_class!(
    // SAFETY:
    // - NSRulerView のサブクラス化に制約はない（AppKit がサブクラス化を想定している）。
    // - Drop を実装していない。
    #[unsafe(super(NSRulerView, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Gutter]
    #[derive(Debug)]
    pub(crate) struct GutterRuler;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for GutterRuler {}

    impl GutterRuler {
        // 背景も含めてすべて描く。親クラスの描画（目盛りと区切り線）は使わない。
        // SAFETY: シグネチャは NSView の drawRect: と一致している。
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            guarded("drawRect:", || {
                gutter::draw(self, dirty);
                #[cfg(feature = "e2e-driver")]
                crate::e2e::record_drawing_appearance(self);
            });
        }

        // 描く矩形を背景の色で塗りつぶすので、後ろのビューを描かせない。
        // SAFETY: シグネチャは NSView の isOpaque と一致している。
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }
    }
);

impl GutterRuler {
    /// `scroll` の縦のルーラーにする。付けるのは呼び出し側（`NSScrollView` の設定）。
    pub(crate) fn new(
        mtm: MainThreadMarker,
        scroll: &NSScrollView,
        gutter: Gutter,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(gutter);
        // SAFETY: initWithScrollView:orientation: は NSRulerView の指定イニシャライザで、
        // 引数の型は宣言と一致している。
        let this: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithScrollView: Some(scroll),
                orientation: NSRulerOrientation::VerticalRuler,
            ]
        };
        // 目盛りの印と付属のビューは使わないので、その場所を取らせない。
        this.setReservedThicknessForMarkers(0.0);
        this.setReservedThicknessForAccessoryView(0.0);
        // macOS 14 以降は、ビューが既定で自分の範囲に描画を切り抜かず、drawRect: に渡る矩形も範囲の外へ
        // 広がる。切り抜かないと、背景の塗りが隣の本文と入力ペインの上のバーを覆い隠す（親クラスの描画でも
        // 同じだった）。macOS 13 は既定で切り抜く。
        if objc2::available!(macos = 14.0) {
            this.setClipsToBounds(true);
        }
        this
    }
}
