//! ヘルプ > このバージョンの変更点（設計書 9 章）。Electron 版から変わったことと、なくなった機能を書く。
//! Electron 版から更新した最初の起動の案内のシート（[`crate::migration`]）の「変更点を見る」からも開く。
//!
//! 中身は設計書 10 章と 18 章で「リリースノートに書く」「変更点のヘルプに書く」とした項目。

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2_app_kit::{NSColor, NSFont, NSMutableParagraphStyle};
use objc2_foundation::{MainThreadMarker, NSAttributedString, NSMutableAttributedString, NSSize};

use crate::ffi;
use crate::text_panel::TextPanel;

/// 見出しと項目。
const SECTIONS: [(&str, &[&str]); 3] = [
    (
        "新しくなったこと",
        &[
            "Rust と AppKit で作り直し、起動・貼り付け・打鍵の反応を速くし、使うメモリを減らしました。",
            "操作は、ウィンドウの上のツールバーにまとめました。",
            "設定は、変えるとすぐに反映します。保存のボタンはありません。各タブの「デフォルトに戻す…」で、そのタブの項目を最初の値に戻せます。",
            "更新の確認と案内は、macOS の標準の画面で行います。SnipDiff > 更新を確認… からも確かめられます。",
            "テーマは、表示メニュー・ツールバー・設定ウィンドウのどれで変えても保存します。",
            "貼り付けて置換・クリア・左右を入れ替えは、1 回の取り消しで戻せます。",
            "統計の変更の数を、差分から数えます。",
        ],
    ),
    (
        "変わったこと",
        &[
            "左右の改行コードは、貼り付けのときに改行を LF にそろえ、コピーのときに選んだ改行コードにします。貼り付けボタンと「貼り付けて置換」は、貼った文章の改行コードに設定を合わせます。⌘V は設定を変えません。Unified のコピーは After の設定に従います。",
            "Compact は、色だけで変更を示します。色の区別が難しい場合は、行番号の横に + と − の印が出る通常の表示を使ってください。",
            "構文の色は、同じ言語でも一部が前の版と違います。",
            "紛らわしい文字の検出は、OS の言語によらず、日本語の環境の規則に従います。",
            "空白文字の表示の「単語境界のみ可視化」は、中身に合わせて「単語間の 1 個以外」に名前を直しました。",
            "1,000 万バイトを超える貼り付けは、貼る前に確かめます。",
            "フルスクリーンのキーは 🌐F です（⌃⌘F でも切り替えられます）。",
        ],
    ),
    (
        "なくなった機能",
        &[
            "ミニマップ、単語補完、入力側のコードの折りたたみ",
            "括弧の対応の強調と自動で閉じる、同じ語の強調、現在行の強調",
            "複数カーソル、行の移動・複製・削除",
            "括弧の後の Enter で字下げを深くすること（前の行の字下げは引き継ぎます）",
            "検索の正規表現",
            "Unicode の文字の説明の「この文字を除外 / 無効化」",
            "アクセントカラーの設定（システムのアクセントカラーに従います）",
            "構文の色つきのコピー",
        ],
    ),
];

thread_local! {
    /// 変更点のパネル。最初に開いたときに作る。
    static PANEL: OnceCell<Option<TextPanel>> = const { OnceCell::new() };
}

/// 変更点のパネルを開く。
pub(crate) fn show(mtm: MainThreadMarker) {
    PANEL.with(|cell| {
        let created = || TextPanel::new(mtm, "このバージョンの変更点", NSSize::new(520.0, 600.0));
        match cell.get_or_init(created).as_ref() {
            Some(panel) => panel.show(&render()),
            None => crate::diag::log!("このバージョンの変更点のパネルを作れなかった"),
        }
    });
}

fn render() -> Retained<NSAttributedString> {
    let size = NSFont::systemFontSize();
    let color = NSColor::labelColor();
    let heading = ffi::appkit::font_attributes(&NSFont::boldSystemFontOfSize(size), &color);
    let paragraph = NSMutableParagraphStyle::new();
    // 折り返した行を、行頭の「・」の後ろにそろえる。
    paragraph.setHeadIndent(size);
    paragraph.setParagraphSpacing(4.0);
    let item = ffi::appkit::text_attributes(
        &NSFont::systemFontOfSize(size),
        &Retained::into_super(paragraph),
        0.0,
        &color,
    );
    let text = NSMutableAttributedString::new();
    let push = |part: &str, attributes| {
        let units: Vec<u16> = part.encode_utf16().collect();
        text.appendAttributedString(&ffi::appkit::attributed_string(&units, attributes));
    };
    for (index, (title, items)) in SECTIONS.iter().enumerate() {
        let gap = if index == 0 { "" } else { "\n" };
        push(&format!("{gap}{title}\n"), &heading);
        for line in *items {
            push(&format!("・{line}\n"), &item);
        }
    }
    text.into_super()
}

/// 開いている変更点の文字列。開いていなければ `None`。
#[cfg(feature = "e2e-driver")]
pub(crate) fn shown_text() -> Option<String> {
    PANEL.with(|cell| {
        cell.get()
            .and_then(Option::as_ref)
            .and_then(TextPanel::shown_text)
    })
}
