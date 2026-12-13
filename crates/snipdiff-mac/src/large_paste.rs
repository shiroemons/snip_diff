//! 大きな文字列の貼り付けの確認（設計書 6 章の 5）。
//!
//! 貼り付け（⌘V と、貼り付けて置換のボタンとメニュー）の文字列が 10 MB を超えたら、確かめてから
//! 貼る。差分の計算とハイライトに時間がかかり、取り消しの記録にも全文が残るため。

use objc2_app_kit::NSPasteboard;
use objc2_foundation::MainThreadMarker;

use crate::ffi;

/// 確かめる大きさ（UTF-8 のバイト数）。これを超えたら確かめる。Finder の表示と同じく、
/// 1 MB を 1,000,000 バイトで数える。
const CONFIRM_BYTES: usize = 10_000_000;

/// `pasteboard` の文字列を貼ってよいか。大きければ利用者に確かめる。文字列の型がなければ `true`
/// （貼り付けは何もしないので、確かめることがない）。
pub(crate) fn confirm(mtm: MainThreadMarker, pasteboard: &NSPasteboard) -> bool {
    let Some(bytes) = ffi::pasteboard::string_utf8_len(pasteboard) else {
        return true;
    };
    if bytes <= limit() {
        return true;
    }
    cfg_select! {
        feature = "e2e-driver" => {
            if let Some(answer) = script::answer() {
                return answer;
            }
        }
        _ => {}
    }
    ffi::appkit::confirm(
        mtm,
        "大きなテキストを貼り付けますか？",
        &format!(
            "貼り付ける文字列は {} あります。差分の計算と表示に時間がかかることがあります。",
            size_label(bytes)
        ),
        "貼り付ける",
        "キャンセル",
    )
}

fn limit() -> usize {
    cfg_select! {
        feature = "e2e-driver" => { script::limit().unwrap_or(CONFIRM_BYTES) }
        _ => { CONFIRM_BYTES }
    }
}

/// 大きさの表示（「12.3 MB」）。確かめるのは 10 MB を超えたときだけなので、MB だけで足りる。
/// Finder と同じく 10 進の MB で、小数 1 桁に四捨五入する。
fn size_label(bytes: usize) -> String {
    let tenths = bytes.saturating_add(50_000) / 100_000;
    format!("{}.{} MB", tenths / 10, tenths % 10)
}

/// 台本が、確認の上限と答えを決める（ダイアログは台本から押せないため）。
#[cfg(feature = "e2e-driver")]
pub(crate) mod script {
    use std::cell::Cell;

    thread_local! {
        /// （上限のバイト数, 答え）。`None` なら本物の上限で、ダイアログを出す。
        static SCRIPT: Cell<Option<(usize, bool)>> = const { Cell::new(None) };
        /// 確かめた回数。
        static ASKED: Cell<u32> = const { Cell::new(0) };
    }

    /// 上限を `limit` バイトにし、確かめたら `answer` を返す。確かめた回数は 0 に戻す。
    pub(crate) fn set(limit: usize, answer: bool) {
        SCRIPT.set(Some((limit, answer)));
        ASKED.set(0);
    }

    /// 本物の上限とダイアログに戻す。
    pub(crate) fn clear() {
        SCRIPT.set(None);
    }

    /// `set` の後に確かめた回数。
    pub(crate) fn asked() -> u32 {
        ASKED.get()
    }

    pub(super) fn limit() -> Option<usize> {
        SCRIPT.get().map(|(limit, _)| limit)
    }

    pub(super) fn answer() -> Option<bool> {
        let (_, answer) = SCRIPT.get()?;
        ASKED.set(ASKED.get() + 1);
        Some(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_is_shown_in_decimal_megabytes_with_one_decimal_place() {
        assert_eq!(size_label(10_000_001), "10.0 MB");
        assert_eq!(size_label(12_345_678), "12.3 MB");
        assert_eq!(size_label(12_350_000), "12.4 MB");
        assert_eq!(size_label(105_000_000), "105.0 MB");
    }
}
