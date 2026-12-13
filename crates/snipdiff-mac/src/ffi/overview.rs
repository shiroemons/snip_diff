//! overview ruler（`NSView` のサブクラス）。踏み台だけを置き、描く中身と操作は `crate::overview` が決める。

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread as _, DefinedClass as _, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSEvent, NSResponder, NSTrackingArea, NSTrackingAreaOptions, NSView};
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSRect, NSSize};

use super::guarded;
use crate::overview::{self, Overview};

define_class!(
    // SAFETY:
    // - NSView のサブクラス化に制約はない。
    // - Drop を実装していない。
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Overview]
    #[derive(Debug)]
    pub(crate) struct OverviewView;

    // SAFETY: NSObjectProtocol に追加の要件はない。
    unsafe impl NSObjectProtocol for OverviewView {}

    impl OverviewView {
        // 帯の位置は上から測るので、座標を上から下へ取る。
        // SAFETY: シグネチャは NSView の isFlipped と一致している。
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        // SAFETY: シグネチャは NSView の drawRect: と一致している。
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            guarded("drawRect:", || {
                overview::draw(self, dirty);
                #[cfg(feature = "e2e-driver")]
                crate::e2e::record_drawing_appearance(self);
            });
        }

        // 高さが変わると、帯の位置もつまみの位置も変わる。
        // SAFETY: シグネチャは NSView の setFrameSize: と一致している。
        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: 親クラスの同じメソッドを同じ引数で呼ぶ。
            let () = unsafe { msg_send![super(self), setFrameSize: size] };
            guarded("setFrameSize:", || overview::resized(self));
        }

        // 前面でないウィンドウでも、スクロールバーと同じく 1 回目のクリックで動かす。
        // SAFETY: シグネチャは NSView の acceptsFirstMouse: と一致している。
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // SAFETY: シグネチャは NSResponder の mouseDown: と一致している。
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            guarded("mouseDown:", || overview::mouse_down(self, event));
        }

        // SAFETY: シグネチャは NSResponder の mouseDragged: と一致している。
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            guarded("mouseDragged:", || overview::mouse_dragged(self, event));
        }

        // SAFETY: シグネチャは NSResponder の mouseUp: と一致している。
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            guarded("mouseUp:", || overview::mouse_up(self));
        }

        // つまみの上に入った・出た（追跡領域はつまみに付けてある）。
        // SAFETY: シグネチャは NSResponder の mouseEntered: と一致している。
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            guarded("mouseEntered:", || overview::hover(self, true));
        }

        // SAFETY: シグネチャは NSResponder の mouseExited: と一致している。
        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            guarded("mouseExited:", || overview::hover(self, false));
        }

        // ホイールは変更後の側の差分ペインに渡す（Monaco と同じ）。
        // SAFETY: シグネチャは NSResponder の scrollWheel: と一致している。
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            guarded("scrollWheel:", || overview::scroll_wheel(event));
        }
    }
);

impl OverviewView {
    pub(crate) fn new(mtm: MainThreadMarker, frame: NSRect, overview: Overview) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(overview);
        // SAFETY: initWithFrame: は NSView の指定イニシャライザで、引数の型は宣言と一致している。
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        // 帯の外（隣の差分ペイン）に塗りがはみ出さないようにする（macOS 14 以降は既定で切り抜かない）。
        if objc2::available!(macos = 14.0) {
            this.setClipsToBounds(true);
        }
        overview::attach(&this);
        this
    }

    pub(crate) fn overview(&self) -> &Overview {
        self.ivars()
    }

    /// ポインタの出入りをこのビューに知らせる追跡領域。範囲は付けた先のビューの見えている部分
    /// （`InVisibleRect`）なので、付けた先が動いても付け直さなくてよい。
    pub(crate) fn tracking_area(&self, options: NSTrackingAreaOptions) -> Retained<NSTrackingArea> {
        let owner: &AnyObject = self;
        // SAFETY: owner は追跡領域を付ける子のビューの親で、子より長く生きる（AppKit は owner を
        // 保持しない）。userInfo は使わない。
        unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(owner),
                None,
            )
        }
    }
}
