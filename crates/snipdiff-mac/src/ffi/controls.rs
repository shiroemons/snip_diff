//! バー・ステータスバー・ツールバーの部品のアクションと外観（設計書 9 章）。

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSControl,
    NSFontWeight, NSFontWeightRegular, NSProgressIndicator, NSSegmentSwitchTracking,
    NSSegmentedControl, NSToolbarItem, NSWorkspace,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSString};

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

/// 利用者がクリックしたときと同じく、`button` を押す。宛先とアクションはボタンが持つもの（確認の
/// シートのボタンは、宛先が警告自身）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn click(button: &objc2_app_kit::NSButton) {
    // SAFETY: 送り主は渡さない（nil）。performClick: は送り主を読まず、ボタン自身からアクションを送る。
    unsafe { button.performClick(None) };
}

/// ツールバーの項目を押したときと同じく、項目のアクションを項目から送る（計測の台本用）。届いたら真。
#[cfg(feature = "e2e-driver")]
pub(crate) fn send_item_action(mtm: MainThreadMarker, item: &NSToolbarItem) -> bool {
    let Some(action) = item.action() else {
        return false;
    };
    // SAFETY: アクションは `send_item_to_responder_chain` で設定したもので、受け手の形は同じ。送り主は
    // 項目自身で、受け手はこの呼び出しの間だけ借りる。
    unsafe { NSApplication::sharedApplication(mtm).sendAction_to_from(action, None, Some(item)) }
}

/// メニューの項目のアクションを、`target` に直接送る。透明なウィンドウのモードではアプリが前面になく
/// キーウィンドウもないので、宛先のないアクションはファーストレスポンダーに届かない。キーウィンドウの
/// ときに AppKit が選ぶ受け手を、呼ぶ側が渡す。
#[cfg(feature = "e2e-driver")]
pub(crate) fn send_item_action_to(
    mtm: MainThreadMarker,
    item: &objc2_app_kit::NSMenuItem,
    target: &objc2_app_kit::NSResponder,
) -> bool {
    let Some(action) = item.action() else {
        return false;
    };
    // SAFETY: アクションはメニューを作るときに設定したもので、受け手は送り主 1 つを引数に取る。送り主と
    // 受け手は、この呼び出しの間だけ借りる。
    unsafe {
        NSApplication::sharedApplication(mtm).sendAction_to_from(action, Some(target), Some(item))
    }
}

/// 1 つだけを選べる分割コントロール。選ぶと、ターゲットなしで `action` を送る（`send_to_responder_chain`
/// と同じく、アプリのデリゲートが受ける）。
pub(crate) fn segmented(
    mtm: MainThreadMarker,
    labels: &[&str],
    action: Sel,
) -> Retained<NSSegmentedControl> {
    let labels: Vec<_> = labels
        .iter()
        .map(|label| NSString::from_str(label))
        .collect();
    let labels = NSArray::from_retained_slice(&labels);
    // SAFETY: ターゲットは None（レスポンダーチェーン）で、`action` はアプリのデリゲートが実装する。
    unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &labels,
            NSSegmentSwitchTracking::SelectOne,
            None,
            Some(action),
            mtm,
        )
    }
}

/// VoiceOver を使っているか。
pub(crate) fn voice_over_enabled() -> bool {
    NSWorkspace::sharedWorkspace().isVoiceOverEnabled()
}

/// キーボードの移動（Tab）で `view` の次に移るビュー。台本が、部品がキーボードで移る順に入っているかを
/// 確かめるために使う。
#[cfg(feature = "e2e-driver")]
pub(crate) fn next_key_view(
    view: &objc2_app_kit::NSView,
) -> Option<Retained<objc2_app_kit::NSView>> {
    // SAFETY: AppKit は nextKeyView を保持しないが、ビューが解放されるときは、ほかのビューからそのビューへの
    // つながりを外す（そのために previousKeyView も持つ）。台本はメインスレッドで、表示しているウィンドウの
    // ビューにだけ呼ぶので、返るビューは呼んだ時点で生きている。その後の寿命は、返す Retained が持つ。
    unsafe { view.nextKeyView() }
}
