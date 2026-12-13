//! 設定ファイルの置き場と、変更のまとめ書き（設計書 11 章）。
//!
//! 読み書きの決まり（大きさの上限、シンボリックリンクを辿らない、一時ファイルと rename）は core の
//! `settings` が持つ。ここは置き場を決め、変更をバックグラウンドのキューで少し待ってから書き、
//! 終了時に残りを書く。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dispatch2::{
    DispatchQoS, DispatchQueue, DispatchQueueAttr, DispatchRetained, DispatchTime,
    GlobalQueueIdentifier,
};
use snipdiff_core::settings::{self, LoadStatus, Settings, Unusable, Writer};

use crate::diag::log;

/// 変更から書き出すまで待つ時間。続けて変えたとき（ポップアップを何度も選び直すなど）に、まとめて
/// 1 回で書く。
const WRITE_DELAY: Duration = Duration::from_millis(500);

pub(crate) struct SettingsStore {
    writer: Arc<Writer>,
    /// 書き出しのキュー。メインスレッドでファイルを書かないため。
    queue: DispatchRetained<DispatchQueue>,
}

impl SettingsStore {
    /// 設定を読む。置き場がないとき（台本のビルドで置き場を指定しなかったとき）は既定値で始め、書かない。
    pub(crate) fn open() -> (Settings, Option<Self>) {
        let Some(dir) = config_dir() else {
            return (Settings::default(), None);
        };
        let (settings, status) = settings::load(&dir);
        report(&status);
        let target = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
            DispatchQoS::Utility,
        ));
        let queue = DispatchQueue::new_with_target(
            "com.shiroemons.snipdiff.settings",
            DispatchQueueAttr::SERIAL,
            Some(&target),
        );
        let store = Self {
            writer: Arc::new(Writer::new(dir)),
            queue,
        };
        (settings, Some(store))
    }

    /// `settings` を書く内容にし、少し待ってから書く。待つ間に次の変更が来たら、新しい内容だけを書く。
    pub(crate) fn save(&self, settings: &Settings) {
        self.writer.submit(settings.to_json());
        let Ok(when) = DispatchTime::try_from(WRITE_DELAY) else {
            // 予約できなくても、内容は終了時に書く。
            log!("設定の書き出しを予約できなかった");
            return;
        };
        let writer = Arc::clone(&self.writer);
        if let Err(error) = self.queue.after(when, move || write(&writer)) {
            log!("設定の書き出しを予約できなかった: {error:?}");
        }
    }

    /// まだ書いていない変更を、今のスレッドで書く（終了時）。
    pub(crate) fn flush(&self) {
        write(&self.writer);
    }
}

fn write(writer: &Writer) {
    if let Err(error) = writer.write_pending() {
        log!("設定を書き出せなかった: {error}");
    }
}

/// 設定ファイルの置き場。Electron 版（electron-store）と同じ `~/Library/Application Support/SnipDiff`。
pub(crate) fn config_dir() -> Option<PathBuf> {
    cfg_select! {
        feature = "e2e-driver" => {
            // 台本と計測は、利用者の設定に左右されず、利用者の設定を書き換えないよう、指定した置き場
            // だけを使う。
            std::env::var_os("SNIPDIFF_E2E_CONFIG_DIR").map(PathBuf::from)
        }
        _ => {
            let dir = std::env::home_dir().map(|home| home.join("Library/Application Support/SnipDiff"));
            if dir.is_none() {
                log!("ホームディレクトリが分からないので、設定を読み書きしない");
            }
            dir
        }
    }
}

/// 読み込みの結果のうち、利用者の設定が使われなかったものをログに残す。
fn report(status: &LoadStatus) {
    match status {
        LoadStatus::Missing => {}
        LoadStatus::Read { invalid_keys } => {
            if !invalid_keys.is_empty() {
                log!(
                    "設定の不正な項目を既定値にした: {}",
                    invalid_keys.join(", ")
                );
            }
        }
        LoadStatus::Symlink => log!("config.json がシンボリックリンクなので読まなかった"),
        LoadStatus::NotAFile => log!("config.json が通常のファイルでないので読まなかった"),
        LoadStatus::Unusable { reason, backup } => {
            let reason = match reason {
                Unusable::TooLarge => "大きすぎる",
                Unusable::NotJsonObject => "JSON のオブジェクトとして読めない",
            };
            match backup {
                Ok(()) => log!("config.json を使えない（{reason}）。config.json.bak に写した"),
                Err(error) => log!("config.json を使えない（{reason}）。写せなかった: {error}"),
            }
        }
        LoadStatus::Failed(error) => log!("config.json を読めなかった: {error}"),
    }
}
