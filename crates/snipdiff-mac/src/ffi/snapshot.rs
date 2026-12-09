//! 画面の見た目を確かめるための、ビューの画像の書き出しと外観の切り替え（feature `e2e-driver`）。
//!
//! 画面収録の許可を要らなくするため、画面を撮らずにビュー自身に描かせる。

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSBitmapImageFileType, NSView,
};
use objc2_foundation::{MainThreadMarker, NSData, NSDictionary};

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

/// アプリの外観をライトかダークに固定する（システムの設定は変えない）。
pub(crate) fn set_app_appearance(mtm: MainThreadMarker, dark: bool) {
    // SAFETY: AppKit が定義する定数の文字列を読むだけ。
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    let appearance = NSAppearance::appearanceNamed(name);
    NSApplication::sharedApplication(mtm).setAppearance(appearance.as_deref());
}
