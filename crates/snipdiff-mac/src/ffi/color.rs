//! 外観（ライト / ダーク）に追従する `NSColor` を作る（設計書 5 章）。

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSColor};
use objc2_foundation::NSArray;

use crate::colors::Rgba;

fn srgb(color: Rgba) -> Retained<NSColor> {
    let unit = |value: u8| f64::from(value) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(
        unit(color.red),
        unit(color.green),
        unit(color.blue),
        unit(color.alpha),
    )
}

/// `appearance` をライトとダークに落としたときにダークか（計測の台本用）。`dynamic_color` と同じ決め方。
#[cfg(feature = "e2e-driver")]
pub(crate) fn is_dark(appearance: &NSAppearance) -> bool {
    // SAFETY: 2 つとも読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    appearance
        .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[aqua, dark_aqua]))
        .is_some_and(|name| *name == *dark_aqua)
}

/// 外観に追従する色。ライトとダークで同じ値なら、ふつうの色を返す。
///
/// provider は描画のたびに呼ばれるので軽くする。状態を持たず、外観は
/// `bestMatchFromAppearancesWithNames`（aqua と darkAqua）で決めて、高コントラストなどの
/// 派生した外観もライトかダークに落とす。
pub(crate) fn dynamic_color(light: Rgba, dark: Rgba) -> Retained<NSColor> {
    if light == dark {
        return srgb(light);
    }
    let light = srgb(light);
    let dark = srgb(dark);
    // SAFETY: 2 つとも読み取るだけの extern static で、AppKit の読み込み後は常に有効。
    let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let names = NSArray::from_slice(&[aqua, dark_aqua]);
    let provider = RcBlock::new(
        move |appearance: NonNull<NSAppearance>| -> NonNull<NSColor> {
            // SAFETY: AppKit が渡す外観は、この呼び出しの間は有効。
            let appearance = unsafe { appearance.as_ref() };
            let is_dark = appearance
                .bestMatchFromAppearancesWithNames(&names)
                .is_some_and(|name| *name == *dark_aqua);
            // ブロックの中で色を作って返すと、Retained が捨てられて dangling になる。
            // 先に作った色をブロックが持ち続け、そのポインタ（+0）を返す。
            NonNull::from(if is_dark { &*dark } else { &*light })
        },
    );
    // SAFETY: provider は +0 の NSColor を返し、その色は provider（を持つ NSColor）が生きている間有効。
    unsafe { NSColor::colorWithName_dynamicProvider(None, &provider) }
}
