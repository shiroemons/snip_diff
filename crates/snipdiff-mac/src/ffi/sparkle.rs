//! Sparkle 2 の読み込みと起動。Sparkle はリンクせず、実行時に `NSBundle` で読み込む（設計書 12 章）。
//!
//! build.rs も rpath も使わないので、cargo run やテスト（バンドルなし）は Sparkle なしで動く。
//! `extern_class!` はメソッドの署名のずれを型で検出できない。Sparkle を上げるたびに、
//! 署名済みの .app で、読み込み・`startUpdater`・更新を確認…（`checkForUpdates:`）を確かめ直す
//! （scripts/fetch-sparkle.sh の版を上げるとき）。読み込みの時点でも、使うセレクタに応答するかを調べる。

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{MainThreadOnly, extern_class, extern_methods};
use objc2_foundation::{MainThreadMarker, NSBundle, NSString};

extern_class!(
    /// Sparkle の更新の調整役。標準の更新 UI を持つ。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SPUStandardUpdaterController"]
    #[derive(Debug)]
    struct SPUStandardUpdaterController;
);

impl SPUStandardUpdaterController {
    extern_methods!(
        #[unsafe(method(initWithStartingUpdater:updaterDelegate:userDriverDelegate:))]
        unsafe fn init_with_starting_updater(
            this: Allocated<Self>,
            start_updater: bool,
            updater_delegate: Option<&AnyObject>,
            user_driver_delegate: Option<&AnyObject>,
        ) -> Retained<Self>;

        #[unsafe(method(startUpdater))]
        unsafe fn start_updater(&self);

        #[unsafe(method(updater))]
        unsafe fn updater(&self) -> Retained<SPUUpdater>;

        #[unsafe(method(checkForUpdates:))]
        unsafe fn check_for_updates(&self, sender: Option<&AnyObject>);
    );
}

extern_class!(
    /// 更新の確認そのものを担うオブジェクト。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SPUUpdater"]
    struct SPUUpdater;
);

impl SPUUpdater {
    extern_methods!(
        #[unsafe(method(setAutomaticallyChecksForUpdates:))]
        unsafe fn set_automatically_checks_for_updates(&self, value: bool);

        #[unsafe(method(canCheckForUpdates))]
        unsafe fn can_check_for_updates(&self) -> bool;
    );
}

/// 動いている Sparkle の更新機能。アプリの終了まで持ち続ける。
///
/// 更新のスケジュールとウィンドウはコントローラーが持つので、drop すると更新が止まる。
/// 持ち主を型で決めておくことで、うっかり手放すことを防ぐ。
#[derive(Debug)]
pub(crate) struct Updater(Retained<SPUStandardUpdaterController>);

impl Updater {
    /// SnipDiff > 更新を確認…。Sparkle の標準の画面で、今すぐ確認する。
    pub(crate) fn check_now(&self) {
        // SAFETY: checkForUpdates: は SPUStandardUpdaterController.h の IBAction と一致し（引数は
        // nullable な id 1 つ）、メインスレッドで呼ぶ（MainThreadOnly の型が保証する）。
        unsafe { self.0.check_for_updates(None) };
    }

    /// 今すぐの確認を始められるか（確認の途中や、更新の画面を出している間は始められない）。
    pub(crate) fn can_check(&self) -> bool {
        // SAFETY: updater の型は SPUStandardUpdaterController.h の宣言と一致し、コントローラーが
        // 生きている間有効。
        let updater = unsafe { self.0.updater() };
        // SAFETY: canCheckForUpdates の型は SPUUpdater.h の宣言（読み取り専用の BOOL）と一致する。
        unsafe { updater.can_check_for_updates() }
    }

    /// 設定の autoUpdate を変えたときに、自動の確認の有無を合わせる（設計書 12 章）。
    pub(crate) fn set_automatically_checks(&self, on: bool) {
        // SAFETY: updater の型は SPUStandardUpdaterController.h の宣言と一致し、コントローラーが
        // 生きている間有効。
        let updater = unsafe { self.0.updater() };
        // SAFETY: setAutomaticallyChecksForUpdates: の型は SPUUpdater.h と一致し、
        // 呼び出しはメインスレッド（MainThreadOnly の型が保証する）。
        unsafe { updater.set_automatically_checks_for_updates(on) };
    }
}

/// Sparkle.framework を読み込み、更新を始める。
///
/// 手順は、読み込み → `startingUpdater:NO` で作る → 自動確認の設定 → startUpdater。
/// 設定を先に反映してから始めるのは、自動確認を切っている利用者に起動直後の確認を走らせないため。
/// 失敗は呼び出し側がログに残して起動を続ける。成功したら、戻り値を終了まで持つこと。
pub(crate) fn load_and_start(
    mtm: MainThreadMarker,
    framework_path: &str,
    automatically_checks: bool,
) -> Result<Updater, String> {
    let path = NSString::from_str(framework_path);
    let bundle = NSBundle::bundleWithPath(&path)
        .ok_or_else(|| format!("{framework_path} が見つからない"))?;
    // SAFETY: framework_path は呼び出し側が Bundle.main の Contents/Frameworks に固定した
    // 自分の同梱物。読み込むとクラスが登録されるだけで、他のコードが前提にする状態はない。
    // 署名が合わなければ（Library Validation）ここで Err になる。
    unsafe { bundle.loadAndReturnError() }
        .map_err(|e| format!("読み込みに失敗した: {}", e.localizedDescription()))?;

    let class = AnyClass::get(c"SPUStandardUpdaterController")
        .ok_or("SPUStandardUpdaterController が登録されていない")?;
    // 型の宣言と実物のずれ（別のクラスを掴んでいる）を早めに検出する。
    for selector in [objc2::sel!(startUpdater), objc2::sel!(checkForUpdates:)] {
        if !class.responds_to(selector) {
            return Err(format!(
                "SPUStandardUpdaterController に {} がない",
                selector.name().to_string_lossy()
            ));
        }
    }
    let updater_class = AnyClass::get(c"SPUUpdater").ok_or("SPUUpdater が登録されていない")?;
    if !updater_class.responds_to(objc2::sel!(canCheckForUpdates)) {
        return Err("SPUUpdater に canCheckForUpdates がない".to_owned());
    }

    // SAFETY: 宣言したセレクタの型は Sparkle 2.10 のヘッダ（SPUStandardUpdaterController.h）と
    // 一致する。delegate は nullable なので nil を渡してよい。メインスレッドで呼ぶ（mtm が証明する）。
    let controller = unsafe {
        SPUStandardUpdaterController::init_with_starting_updater(
            SPUStandardUpdaterController::alloc(mtm),
            false,
            None,
            None,
        )
    };
    // SAFETY: updater は controller が所有するオブジェクトで、controller が生きている間有効。
    // 型は SPUStandardUpdaterController.h の `updater` プロパティと一致する。
    let updater = unsafe { controller.updater() };
    // SAFETY: setAutomaticallyChecksForUpdates: の型は SPUUpdater.h と一致し、
    // 呼び出しはメインスレッド。
    unsafe { updater.set_automatically_checks_for_updates(automatically_checks) };
    // SAFETY: startUpdater は SPUStandardUpdaterController.h の宣言と一致し、メインスレッドで呼ぶ。
    unsafe { controller.start_updater() };
    Ok(Updater(controller))
}
