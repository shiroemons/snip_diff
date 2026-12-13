//! 読むだけの文章を出すパネル（ヘルプのキーボードショートカット一覧と、このバージョンの変更点）。

use objc2::rc::Retained;
use objc2_app_kit::{NSPanel, NSTextView};
use objc2_foundation::{MainThreadMarker, NSAttributedString, NSSize, NSString};

use crate::ffi;

/// 最初に開いたときに作り、閉じても持ち続ける。
pub(crate) struct TextPanel {
    panel: Retained<NSPanel>,
    view: Retained<NSTextView>,
}

impl TextPanel {
    pub(crate) fn new(mtm: MainThreadMarker, title: &str, size: NSSize) -> Option<Self> {
        let panel = ffi::appkit::new_titled_panel(mtm, size);
        panel.setTitle(&NSString::from_str(title));
        panel.setContentMinSize(NSSize::new(320.0, 240.0));
        let scroll = NSTextView::scrollableTextView(mtm);
        let view = scroll.documentView()?.downcast::<NSTextView>().ok()?;
        // 読むだけ。選んでコピーはできる。
        view.setEditable(false);
        view.setSelectable(true);
        view.setTextContainerInset(NSSize::new(12.0, 12.0));
        panel.setContentView(Some(&scroll));
        panel.center();
        cfg_select! {
            feature = "e2e-driver" => {
                crate::e2e::hide_window_if_requested(&panel);
            }
            _ => {}
        }
        Some(Self { panel, view })
    }

    /// 中身を `text` にして前に出す。
    pub(crate) fn show(&self, text: &NSAttributedString) {
        ffi::appkit::set_attributed_text(&self.view, text);
        self.panel.makeKeyAndOrderFront(None);
    }

    /// 開いていれば、出している文字列。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn shown_text(&self) -> Option<String> {
        self.panel
            .isVisible()
            .then(|| self.view.string().to_string())
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn close(&self) {
        self.panel.close();
    }
}
