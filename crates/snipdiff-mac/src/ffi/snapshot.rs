//! 画面の見た目を確かめるための、ビューの画像の書き出し（feature `e2e-driver`）。
//!
//! 画面収録の許可を要らなくするため、画面を撮らずにビュー自身に描かせる。

use objc2::rc::Retained;
use objc2_app_kit::{NSBitmapImageFileType, NSView};
use objc2_foundation::{NSData, NSDictionary};

/// ウィンドウの中身のビューの親（タイトルバーとツールバーを含むウィンドウ全体を描くビュー）。
pub(crate) fn frame_view(content: &NSView) -> Option<Retained<NSView>> {
    // SAFETY: superview は親を保持せずに返すが、objc2 は戻り値を retain して `Retained` にする。中身の
    // ビューの親はウィンドウが持ち続けるので、retain する時点で解放されていない。
    unsafe { content.superview() }
}

/// ビューの見えている全体を描かせ、PNG にする。
pub(crate) fn png_of_view(view: &NSView) -> Option<Retained<NSData>> {
    let bounds = view.bounds();
    let image = view.bitmapImageRepForCachingDisplayInRect(bounds)?;
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &image);
    // SAFETY: 空の辞書は、キーと値の型の条件をそのまま満たす。
    unsafe {
        image.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
}
