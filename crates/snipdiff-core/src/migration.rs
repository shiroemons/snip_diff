//! Electron 版からの移行の段取り（設計書 13 章の「初回起動の順」）。
//!
//! 起動ごとに、前の起動までの記録と Electron 版の残りの有無から、この起動ですること（後始末と案内の
//! シート）を決める。記録の置き場（UserDefaults）と後始末の実行（[`crate::cleanup`]）は mac の側が持つ。
//!
//! 段取り:
//! 1. 記録がない最初の起動で、Electron 版の残りの有無を調べ、移行した利用者かを決めて記録する。
//! 2. 移行した利用者なら、1 回目と 2 回目の起動で Application Support の残りを消す。2 回目は、更新の直後に
//!    終了中の旧 Electron のプロセスが書き直した分を消すため。Caches の残り（electron-updater と
//!    Squirrel）は、1 回目は Squirrel が更新を終えるのに使っているかもしれないので、2 回目に消す。
//!    後始末を終えたら回数を記録し、2 回で完了とする。途中で終わったら、次の起動でやり直す。
//! 3. 移行した利用者には、案内のシートを閉じるまで、起動のたびにシートを出す。

/// 後始末をする起動の回数。
pub const CLEANUP_LAUNCHES: u8 = 2;

/// 移行の記録。mac は `UserDefaults` に置き、`config.json` には入れない（Electron 版に戻したときに、
/// 知らないキーを残さないため）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Record {
    /// Electron 版から更新した利用者か（最初の起動で残りを見つけたか）。
    pub from_electron: bool,
    /// 後始末を終えた起動の回数。[`CLEANUP_LAUNCHES`] で完了。
    pub cleanups: u8,
    /// 案内のシートを閉じたか。
    pub welcomed: bool,
}

impl Record {
    /// この起動の後始末を終えた後の記録。
    #[must_use]
    pub fn after_cleanup(self) -> Self {
        Self {
            cleanups: self.cleanups.saturating_add(1).min(CLEANUP_LAUNCHES),
            ..self
        }
    }

    /// 案内のシートを閉じた後の記録。
    #[must_use]
    pub const fn after_welcome(self) -> Self {
        Self {
            welcomed: true,
            ..self
        }
    }
}

/// この起動ですること。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Plan {
    /// 後始末の前に書く記録。
    pub record: Record,
    /// `~/Library/Application Support/SnipDiff` の残り（[`crate::cleanup::APP_SUPPORT_LEFTOVERS`]）を消すか。
    pub clean_app_support: bool,
    /// `~/Library/Caches` の残り（[`crate::cleanup::CACHE_LEFTOVERS`]）を消すか。
    pub clean_caches: bool,
    /// 案内のシートを出すか。
    pub show_welcome: bool,
}

impl Plan {
    /// 後始末をするか。
    #[must_use]
    pub const fn cleans(&self) -> bool {
        self.clean_app_support || self.clean_caches
    }
}

/// 前の起動までの記録 `previous`（なければ `None`）から、この起動ですることを決める。
/// `has_leftovers` は Electron 版の残りがあるか（[`crate::cleanup::has_electron_leftovers`]）で、
/// 記録がない最初の起動でだけ呼ぶ。移行の後に Electron 版へ戻して残りが作り直されても、もう一度
/// 移行した利用者として扱わないため。
pub fn plan_launch(previous: Option<Record>, has_leftovers: impl FnOnce() -> bool) -> Plan {
    let record = previous.unwrap_or_else(|| Record {
        from_electron: has_leftovers(),
        ..Record::default()
    });
    let cleaning = record.from_electron && record.cleanups < CLEANUP_LAUNCHES;
    Plan {
        record,
        clean_app_support: cleaning,
        clean_caches: cleaning && record.cleanups >= 1,
        show_welcome: record.from_electron && !record.welcomed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 最初の起動の後は、残りを調べ直さない。
    fn never_checked() -> bool {
        panic!("記録があるのに Electron 版の残りを調べた")
    }

    /// 1 回目の起動を終えた（後始末を終え、シートは閉じていない）ときの記録。
    fn after_first_launch() -> Record {
        plan_launch(None, || true).record.after_cleanup()
    }

    #[test]
    fn the_first_launch_after_electron_cleans_app_support_and_welcomes() {
        let plan = plan_launch(None, || true);
        assert!(plan.record.from_electron);
        assert_eq!(plan.record.cleanups, 0);
        assert!(plan.clean_app_support);
        // Squirrel が更新を終えるのに使っているかもしれないので、1 回目は消さない。
        assert!(!plan.clean_caches);
        assert!(plan.show_welcome);
    }

    #[test]
    fn a_new_user_gets_no_cleanup_and_no_welcome() {
        let plan = plan_launch(None, || false);
        assert!(!plan.record.from_electron);
        assert!(!plan.cleans());
        assert!(!plan.show_welcome);
        let next = plan_launch(Some(plan.record), never_checked);
        assert!(!next.cleans());
        assert!(!next.show_welcome);
    }

    #[test]
    fn the_second_launch_also_cleans_caches_and_then_cleanup_is_done() {
        let second = plan_launch(Some(after_first_launch().after_welcome()), never_checked);
        assert!(second.clean_app_support);
        assert!(second.clean_caches);
        assert!(!second.show_welcome);
        let third = plan_launch(Some(second.record.after_cleanup()), never_checked);
        assert_eq!(third.record.cleanups, CLEANUP_LAUNCHES);
        assert!(!third.cleans());
        assert!(!third.show_welcome);
    }

    #[test]
    fn an_unfinished_cleanup_is_repeated_as_the_same_launch() {
        // 1 回目の後始末を終える前に終了した（回数を記録していない）。
        let unfinished = plan_launch(None, || true).record;
        let plan = plan_launch(Some(unfinished), never_checked);
        assert!(plan.clean_app_support);
        assert!(!plan.clean_caches);
    }

    #[test]
    fn the_welcome_is_shown_until_it_is_closed() {
        let open_at_quit = plan_launch(Some(after_first_launch()), never_checked);
        assert!(open_at_quit.show_welcome);
        let closed = plan_launch(
            Some(open_at_quit.record.after_cleanup().after_welcome()),
            never_checked,
        );
        assert!(!closed.show_welcome);
    }

    #[test]
    fn the_cleanup_count_stops_at_the_last_launch() {
        let done = Record {
            from_electron: true,
            cleanups: CLEANUP_LAUNCHES,
            welcomed: true,
        };
        assert_eq!(done.after_cleanup(), done);
    }
}
