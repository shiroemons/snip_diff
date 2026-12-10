//! ステータスバーに出す差分の状態（設計書 6 章の 4）。

use std::time::Duration;

/// 表示中の差分が今の入力より古いまま、この時間がたったら「差分を更新中…」を出す。
///
/// 1 回の計算の長さで判定すると、打ち続けて取り消しが続く間は 1 回が上限に達しないまま古い表示が続き、
/// 利用者が古い差分を最新と取り違えるため、古くなってからの時間で判定する。
pub const UPDATING_AFTER: Duration = Duration::from_millis(300);

/// ステータスバーに出す差分の状態。複数が当てはまるときは、上にあるものを出す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffStatus {
    /// 入力のどちらかが変換中で、差分に送っていない。
    Composing,
    /// 表示中の差分が古いまま `UPDATING_AFTER` たった。
    Updating,
    /// 表示中の差分は、時間の上限に当たって範囲をまとめた粗い結果。次の編集の結果が届くまで続く
    /// （Monaco と同じく、自動では計算し直さない）。
    Simplified,
    /// Compact の文字の強調の一部が、計算の上限に当たって Monaco の文字範囲のまま粗く塗られている
    /// （設計書 3 章の Compact の上限）。行の差分そのものは正しいので、`Simplified` より優先は低い。
    CompactSimplified,
    /// 差分パネルの幅が狭いので、利用者が選んだ Side by Side の代わりに Unified で出している
    /// （Monaco の useInlineViewWhenSpaceIsLimited）。
    Narrow,
    UpToDate,
}

impl DiffStatus {
    /// `stale_for` は、表示中の差分が今の入力より古くなってからの時間（古くなければ `None`）。
    /// `simplified` は、表示中の差分が粗い結果か。
    #[must_use]
    pub fn new(composing: bool, stale_for: Option<Duration>, simplified: bool) -> Self {
        if composing {
            Self::Composing
        } else if stale_for.is_some_and(|stale| stale >= UPDATING_AFTER) {
            Self::Updating
        } else if simplified {
            Self::Simplified
        } else {
            Self::UpToDate
        }
    }

    /// ほかに出す状態がなければ、Compact の文字の強調を粗く塗ったことを出す。`coarse` は、表示中の
    /// Compact の範囲に上限で粗く塗った文字の変更があるか。
    #[must_use]
    pub fn or_compact_simplified(self, coarse: bool) -> Self {
        if coarse && self == Self::UpToDate {
            Self::CompactSimplified
        } else {
            self
        }
    }

    /// ほかに出す状態がなければ、幅が狭いために Unified で出していることを出す。幅の状態は差分の新しさと
    /// 関係なく続くので、優先は最も低い。
    #[must_use]
    pub fn or_narrow(self, narrow: bool) -> Self {
        if narrow && self == Self::UpToDate {
            Self::Narrow
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JUST_BEFORE: Duration = Duration::from_millis(299);

    #[test]
    fn a_fresh_diff_shows_nothing() {
        assert_eq!(DiffStatus::new(false, None, false), DiffStatus::UpToDate);
    }

    #[test]
    fn a_stale_diff_shows_updating_only_after_the_threshold() {
        assert_eq!(
            DiffStatus::new(false, Some(JUST_BEFORE), false),
            DiffStatus::UpToDate
        );
        assert_eq!(
            DiffStatus::new(false, Some(UPDATING_AFTER), false),
            DiffStatus::Updating
        );
    }

    #[test]
    fn a_simplified_diff_stays_simplified_until_the_threshold() {
        assert_eq!(
            DiffStatus::new(false, Some(JUST_BEFORE), true),
            DiffStatus::Simplified
        );
        assert_eq!(
            DiffStatus::new(false, Some(UPDATING_AFTER), true),
            DiffStatus::Updating
        );
    }

    #[test]
    fn narrow_shows_only_when_nothing_else_does() {
        assert_eq!(
            DiffStatus::new(false, None, false).or_narrow(true),
            DiffStatus::Narrow
        );
        assert_eq!(
            DiffStatus::new(false, None, false).or_narrow(false),
            DiffStatus::UpToDate
        );
        assert_eq!(
            DiffStatus::new(false, None, true).or_narrow(true),
            DiffStatus::Simplified
        );
        assert_eq!(
            DiffStatus::new(true, None, false).or_narrow(true),
            DiffStatus::Composing
        );
    }

    #[test]
    fn coarse_compact_shows_below_simplified_and_above_narrow() {
        let fresh = || DiffStatus::new(false, None, false);
        assert_eq!(
            fresh().or_compact_simplified(true).or_narrow(true),
            DiffStatus::CompactSimplified
        );
        assert_eq!(
            fresh().or_compact_simplified(false).or_narrow(true),
            DiffStatus::Narrow
        );
        assert_eq!(
            DiffStatus::new(false, None, true).or_compact_simplified(true),
            DiffStatus::Simplified
        );
        assert_eq!(
            DiffStatus::new(false, Some(UPDATING_AFTER), false).or_compact_simplified(true),
            DiffStatus::Updating
        );
    }

    #[test]
    fn composing_wins_over_everything() {
        assert_eq!(
            DiffStatus::new(true, Some(UPDATING_AFTER), true),
            DiffStatus::Composing
        );
    }
}
