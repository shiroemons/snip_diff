//! Electron 版からの移行の後始末と案内のシート（設計書 9 章・13 章）。
//!
//! 最初のフレームの後に、この起動ですることを core の [`snipdiff_core::migration::plan_launch`] で決める。
//! 記録は `UserDefaults` に置く（config.json に入れない。Electron 版に戻したときの互換のため）。後始末は
//! バックグラウンドのスレッドで行い、完了の記録だけをメインスレッドに戻して書く。
//!
//! 台本のビルド（e2e-driver）は、利用者の Application Support・Caches・UserDefaults に触らない。
//! `SNIPDIFF_E2E_CONFIG_DIR` の置き場を Application Support の代わりに、その下の `Caches` を Caches の
//! 代わりに使い、記録も置き場のファイルに書く。指定がなければ何もせず、案内も出さない。

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2_app_kit::{NSAlert, NSModalResponseAbort, NSWindow};
use objc2_foundation::{MainThreadMarker, NSString};
use snipdiff_core::cleanup::{self, APP_SUPPORT_LEFTOVERS, CACHE_LEFTOVERS, Report};
use snipdiff_core::migration::{Plan, Record, plan_launch};

use crate::diag::log;
use crate::{ffi, settings_store, whats_new};

/// 案内のシートの文とボタン（追加した順）。
pub(crate) const WELCOME_TITLE: &str = "新しい SnipDiff になりました";
const WELCOME_DETAIL: &str = "操作をツールバーにまとめ、設定は変えるとすぐに反映するようになりました。更新の確認は macOS の標準の画面で行います。\n\nなくなった機能: ミニマップ、単語補完、括弧の強調と自動で閉じる、複数カーソル、行の移動・複製、アクセントカラーの設定、構文の色つきのコピー。\n\n詳しくは、ヘルプ > このバージョンの変更点 で見られます。";
pub(crate) const WELCOME_BUTTONS: [&str; 2] = ["OK", "変更点を見る"];

thread_local! {
    /// この起動の記録。後始末の完了と案内を閉じたときに、ここを進めてから書く（2 つの順が入れ替わっても、
    /// 片方の更新を失わないため）。
    static RECORD: Cell<Option<Record>> = const { Cell::new(None) };

    /// 開いている案内のシート。更新を入れて再起動する前に閉じるために持つ。
    static WELCOME_ALERT: RefCell<Option<Retained<NSAlert>>> = const { RefCell::new(None) };
}

/// 後始末する場所。
struct Places {
    app_support: PathBuf,
    caches: PathBuf,
}

fn places() -> Option<Places> {
    let app_support = settings_store::config_dir()?;
    let caches = cfg_select! {
        feature = "e2e-driver" => { app_support.join("Caches") }
        _ => { std::env::home_dir()?.join("Library/Caches") }
    };
    Some(Places {
        app_support,
        caches,
    })
}

/// 最初のフレームの後に呼ぶ。この起動の後始末を始め、Electron 版から更新した利用者には `window` に
/// 案内のシートを出す。シートを出したら真を返し、閉じたら `closed` を呼ぶ。
pub(crate) fn on_launch(
    mtm: MainThreadMarker,
    window: &NSWindow,
    closed: impl Fn() + 'static,
) -> bool {
    let Some(places) = places() else {
        return false;
    };
    let plan = plan_launch(store::load(), || {
        cleanup::has_electron_leftovers(&places.app_support)
    });
    remember(plan.record);
    if plan.cleans() {
        clean_in_background(places, plan);
    }
    if plan.show_welcome {
        show_welcome(mtm, window, closed);
    }
    plan.show_welcome
}

fn remember(record: Record) {
    RECORD.set(Some(record));
    store::save(record);
}

/// この起動の記録を `step` で進めて書く。
fn advance(step: impl FnOnce(Record) -> Record) {
    if let Some(record) = RECORD.get() {
        remember(step(record));
    }
}

fn clean_in_background(places: Places, plan: Plan) {
    let spawned = std::thread::Builder::new()
        .name("migration-cleanup".to_owned())
        .spawn(move || {
            let mut reports = Vec::new();
            if plan.clean_app_support {
                reports.push(cleanup::remove_leftovers(
                    &places.app_support,
                    &APP_SUPPORT_LEFTOVERS,
                ));
            }
            if plan.clean_caches {
                reports.push(cleanup::remove_leftovers(&places.caches, &CACHE_LEFTOVERS));
            }
            DispatchQueue::main().exec_async(move || {
                ffi::guarded("後始末の記録", || {
                    reports.iter().for_each(log_report);
                    // 消せなかった項目があっても進める。毎回やり直しても消せないものは消せないので、
                    // ログに残して先へ進む（設計書 13 章）。
                    advance(Record::after_cleanup);
                });
            });
        });
    if let Err(error) = spawned {
        // 記録は進めないので、次の起動でやり直す。
        log!("[migration] 後始末のスレッドを作れなかった: {error}");
    }
}

fn log_report(report: &Report) {
    log!(
        "[migration] 後始末: {:?}、消した項目 {} 個、消せなかった項目 {} 個",
        report.dir,
        report.removed.len(),
        report.failures.len()
    );
    for failure in &report.failures {
        log!(
            "[migration] 消せなかった: {}: {}",
            failure.path.display(),
            failure.error
        );
    }
}

fn show_welcome(mtm: MainThreadMarker, window: &NSWindow, closed: impl Fn() + 'static) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(WELCOME_TITLE));
    alert.setInformativeText(&NSString::from_str(WELCOME_DETAIL));
    for title in WELCOME_BUTTONS {
        alert.addButtonWithTitle(&NSString::from_str(title));
    }
    ffi::appkit::begin_sheet(&alert, window, move |button| {
        WELCOME_ALERT.set(None);
        // 更新の再起動のために閉じたときは、閉じたことを記録しない。再起動した後に、もう一度出す。
        if button < 0 {
            log!("[migration] 更新の再起動のため、案内のシートを閉じた");
            return;
        }
        advance(Record::after_welcome);
        if button == 1 {
            whats_new::show(mtm);
        }
        closed();
    });
    WELCOME_ALERT.set(Some(alert));
}

/// Sparkle が更新を入れて再起動する直前に呼ぶ。案内のシートが開いていれば閉じる。
///
/// シートを開いている間、AppKit は終了の Apple Event を断る。Sparkle はこの通知の後に、その Apple Event で
/// アプリに終了を求めるので、閉じないと「インストールして再起動」でも終了せず、更新は次に終了するまで
/// 入らない。
pub(crate) fn close_welcome_for_relaunch() {
    let Some(alert) = WELCOME_ALERT.take() else {
        return;
    };
    let sheet = alert.window();
    if let Some(parent) = sheet.sheetParent() {
        // ボタンの番号は NSModalResponseAbort から最初のボタンの値を引いた負の数になるので、
        // `show_welcome` の閉じたときの処理が見分けられる。
        parent.endSheet_returnCode(&sheet, NSModalResponseAbort);
    }
}

/// この起動の記録（台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn record() -> Option<Record> {
    RECORD.get()
}

/// 製品の記録の置き場: `UserDefaults`。
#[cfg(not(feature = "e2e-driver"))]
mod store {
    use objc2_foundation::{NSString, NSUserDefaults};
    use snipdiff_core::migration::Record;

    /// 記録があるかは、このキーがあるかで決める。
    const FROM_ELECTRON: &str = "MigrationFromElectron";
    const CLEANUPS: &str = "MigrationCleanups";
    const WELCOMED: &str = "MigrationWelcomed";

    pub(super) fn load() -> Option<Record> {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = |name: &str| NSString::from_str(name);
        defaults.objectForKey(&key(FROM_ELECTRON))?;
        Some(Record {
            from_electron: defaults.boolForKey(&key(FROM_ELECTRON)),
            cleanups: u8::try_from(defaults.integerForKey(&key(CLEANUPS))).unwrap_or(u8::MAX),
            welcomed: defaults.boolForKey(&key(WELCOMED)),
        })
    }

    pub(super) fn save(record: Record) {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = |name: &str| NSString::from_str(name);
        defaults.setBool_forKey(record.from_electron, &key(FROM_ELECTRON));
        defaults.setInteger_forKey(record.cleanups.into(), &key(CLEANUPS));
        defaults.setBool_forKey(record.welcomed, &key(WELCOMED));
    }
}

/// 台本のビルドの記録の置き場: 置き場の `migration-record` ファイル（1 行に 1 項目）。
#[cfg(feature = "e2e-driver")]
mod store {
    use std::path::PathBuf;

    use snipdiff_core::migration::Record;

    use crate::settings_store;

    fn file() -> Option<PathBuf> {
        settings_store::config_dir().map(|dir| dir.join("migration-record"))
    }

    pub(super) fn load() -> Option<Record> {
        let text = std::fs::read_to_string(file()?).ok()?;
        let value = |name: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
        };
        Some(Record {
            from_electron: value("from_electron")? == "true",
            cleanups: value("cleanups")?.parse().ok()?,
            welcomed: value("welcomed")? == "true",
        })
    }

    pub(super) fn save(record: Record) {
        let Some(file) = file() else {
            return;
        };
        let text = format!(
            "from_electron={}\ncleanups={}\nwelcomed={}\n",
            record.from_electron, record.cleanups, record.welcomed
        );
        if let Err(error) = std::fs::write(&file, text) {
            crate::diag::log!("[migration] 記録を書けなかった: {error}");
        }
    }
}

/// 後始末する場所の Application Support（台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn app_support() -> Option<PathBuf> {
    places().map(|places| places.app_support)
}

/// 後始末する場所の Caches（台本用）。
#[cfg(feature = "e2e-driver")]
pub(crate) fn caches() -> Option<PathBuf> {
    places().map(|places| places.caches)
}
