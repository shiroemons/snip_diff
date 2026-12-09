//! 自動更新（Sparkle 2）。`Sparkle.framework` を `NSBundle` で読み込み、最初のフレームの後に始める
//! （設計書 12 章）。

use objc2_foundation::MainThreadMarker;

/// 最初のフレームを描いた後に呼ぶ。
pub(crate) const fn start_after_first_frame(_mtm: MainThreadMarker) {}
