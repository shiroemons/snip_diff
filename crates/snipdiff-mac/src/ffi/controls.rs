//! バー・ステータスバー・ツールバーの部品のアクションと外観（設計書 9 章）。

use objc2::runtime::Sel;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSControl,
    NSFontWeight, NSFontWeightRegular, NSProgressIndicator, NSToolbarItem,
};
use objc2_foundation::MainThreadMarker;

/// `control` のアクションを、ターゲットなしで `action` に送るようにする。
///
/// ターゲットを持たせると、ボタンとメニューで受け手が分かれる。ターゲットなしなら、メニューの項目と
/// 同じくレスポンダーチェーンの末尾のアプリのデリゲートが受けるので、処理が 1 か所にまとまる。
pub(crate) fn send_to_responder_chain(control: &NSControl, action: Sel) {
    // SAFETY: nil のターゲットは保持もしないので、寿命の条件がない。
    unsafe { control.setTarget(None) };
    // SAFETY: ターゲットが nil なら、AppKit はキーウィンドウのファーストレスポンダーからアプリの
    // デリゲートまでをたどり、`action` に応えるものに送り主 1 つを引数にして送る。ここで渡すアクションは
    // どれも `AppDelegate` が送り主（id）1 つを受けて何も返さない形で実装している。
    unsafe { control.setAction(Some(action)) };
}

/// ツールバーの項目のアクションを、ターゲットなしで `action` に送るようにする。
pub(crate) fn send_item_to_responder_chain(item: &NSToolbarItem, action: Sel) {
    // SAFETY: nil のターゲットは保持もしないので、寿命の条件がない。
    unsafe { item.setTarget(None) };
    // SAFETY: `send_to_responder_chain` と同じ。項目の検証（validateToolbarItem:）も、同じく
    // アクションに応える `AppDelegate` に届く。
    unsafe { item.setAction(Some(action)) };
}

/// インジケータを回すか止める。
pub(crate) fn set_spinning(indicator: &NSProgressIndicator, spinning: bool) {
    if spinning {
        // SAFETY: 送り主の引数は使われない（nil でよい）。インジケータはメインスレッドで操作している。
        unsafe { indicator.startAnimation(None) };
    } else {
        // SAFETY: 同上。
        unsafe { indicator.stopAnimation(None) };
    }
}

/// 標準の太さ。
pub(crate) fn font_weight_regular() -> NSFontWeight {
    // SAFETY: AppKit が定義する定数を読むだけ。
    unsafe { NSFontWeightRegular }
}

/// アプリの外観を変える。`None` はシステムの設定に従う。
pub(crate) fn set_app_appearance(mtm: MainThreadMarker, dark: Option<bool>) {
    let appearance = dark.and_then(|dark| {
        // SAFETY: AppKit が定義する定数の文字列を読むだけ。
        let name = unsafe {
            if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        NSAppearance::appearanceNamed(name)
    });
    NSApplication::sharedApplication(mtm).setAppearance(appearance.as_deref());
}

/// `control` のアクションに、レスポンダーチェーンで応えるものがあるか（押すと受け手に届くか）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn has_responder(mtm: MainThreadMarker, control: &NSControl) -> bool {
    let Some(action) = control.action() else {
        return false;
    };
    // SAFETY: アクションは `send_to_responder_chain` で設定したもので、送り主は control 自身。受け手を
    // 探すだけで送らない。
    let target = unsafe {
        NSApplication::sharedApplication(mtm).targetForAction_to_from(action, None, Some(control))
    };
    target.is_some()
}

/// 利用者がクリックしたときと同じく、`control` のアクションを送る。ポップアップは、選ぶ項目を先に
/// `selectItemWithTag` で選んでおく。
#[cfg(feature = "e2e-driver")]
pub(crate) fn send_action(mtm: MainThreadMarker, control: &NSControl) -> bool {
    let Some(action) = control.action() else {
        return false;
    };
    // SAFETY: アクションは `send_to_responder_chain` で設定したもので、受け手の形は同じ。送り主は
    // control 自身で、受け手はこの呼び出しの間だけ借りる。
    unsafe { NSApplication::sharedApplication(mtm).sendAction_to_from(action, None, Some(control)) }
}
