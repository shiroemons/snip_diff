//! 自動更新（Sparkle 2）。`Sparkle.framework` を `NSBundle` で読み込み、最初のフレームの後に始める
//! （設計書 12 章）。

use std::path::Path;

use objc2_foundation::{MainThreadMarker, NSBundle};

use crate::diag::log;
use crate::ffi::sparkle::{self, Updater};

/// `Sparkle.framework` の置き場。`Bundle.main` の `Contents/Frameworks` に固定する。
/// 環境変数や外部のパスは使わない（差し替えられた Sparkle を読み込まないため）。
const FRAMEWORK_RELATIVE_PATH: &str = "Contents/Frameworks/Sparkle.framework";

/// 最初のフレームを描いた後に呼ぶ。読み込めなかったときは、ログに残して `None` を返す。
/// 返した `Updater` はアプリの終了まで持つこと。
pub(crate) fn start_after_first_frame(mtm: MainThreadMarker) -> Option<Updater> {
    let bundle_path = NSBundle::mainBundle().bundlePath().to_string();
    // cargo run のようにバンドルなしで起動したときは、Sparkle も Info.plist もない。
    let is_app_bundle = Path::new(&bundle_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
    if !is_app_bundle {
        log!("[updater] .app ではない起動のため Sparkle を読み込まない");
        return None;
    }
    let framework_path = format!("{bundle_path}/{FRAMEWORK_RELATIVE_PATH}");
    // 設定ファイルとの同期は後の段階。今は常に自動確認を有効にする。
    match sparkle::load_and_start(mtm, &framework_path, true) {
        Ok(updater) => {
            log!("[updater] Sparkle を読み込んで開始した");
            Some(updater)
        }
        Err(reason) => {
            // 起動は続ける。設定の「更新機能が使えません」表示は後の段階。
            log!("[updater] Sparkle を使えない: {reason}");
            None
        }
    }
}
