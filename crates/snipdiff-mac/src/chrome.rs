//! 入力ペインの上のバー・差分パネルのヘッダー・ステータスバー・ツールバー（設計書 9 章）。
//!
//! 部品のアクションはターゲットなしで送り、メニューと同じくアプリのデリゲートが受ける。部品の表示は、
//! ウィンドウが session と差分の結果から写す。

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{MainThreadOnly as _, sel};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBezelStyle, NSBox, NSBoxType, NSButton, NSButtonType,
    NSCellImagePosition, NSColor, NSControl, NSControlSize, NSControlStateValueOff,
    NSControlStateValueOn, NSFont, NSImage, NSLineBreakMode, NSPopUpButton, NSProgressIndicator,
    NSProgressIndicatorStyle, NSSegmentedControl, NSTextField, NSToolbar, NSToolbarDisplayMode,
    NSToolbarItem, NSView, NSWindow,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};
use snipdiff_core::compute::DiffStats;
use snipdiff_core::highlight::Language;
use snipdiff_core::status::DiffStatus;
use snipdiff_core::text::Eol;
use snipdiff_core::unicode::Crowded;
use snipdiff_core::view::{Layout, Side};

use crate::colors;
use crate::ffi;
use crate::ffi::toolbar::ToolbarDelegate;
use crate::window::PanelLayout;

pub(crate) const INPUT_BAR_HEIGHT: f64 = 28.0;
pub(crate) const STATUS_BAR_HEIGHT: f64 = 24.0;
/// 差分パネルのヘッダーの高さ。最小化しても、このヘッダーは残す（復元のボタンを押せるように）。
pub(crate) const DIFF_HEADER_HEIGHT: f64 = INPUT_BAR_HEIGHT;
/// バーの端と部品の間。
const PADDING: f64 = 8.0;
/// 部品どうしの間。
const GAP: f64 = 6.0;
/// アイコンだけのボタンの大きさ。
const ICON_BUTTON: NSSize = NSSize::new(24.0, 22.0);

/// 表示 > 言語 のメニューとステータスバーに並べる言語。`None` は Plain Text（既定）で、その後に
/// `Language::ALL` の順で並べる（現行の言語の一覧と同じ順）。タグはこの添字。
pub(crate) const LANGUAGES: [Option<Language>; Language::ALL.len() + 1] = {
    let mut languages = [None; Language::ALL.len() + 1];
    let mut index = 0;
    while index < Language::ALL.len() {
        languages[index + 1] = Some(Language::ALL[index]);
        index += 1;
    }
    languages
};
/// 入力ペインの上のバーと、編集メニューの Before / After の項目のタグの並び。
pub(crate) const SIDES: [Side; 2] = [Side::Original, Side::Modified];
/// 改行コードのポップアップの項目の並び。タグはこの添字。
pub(crate) const EOLS: [Eol; 2] = [Eol::Lf, Eol::Crlf];
/// 改行コードのポップアップのツールチップの説明（設計書 6 章で決めた文言）。
pub(crate) const EOL_HELP: &str = "貼り付けのときに改行を LF にそろえ、コピーのときにこの改行コードにします。\
     貼り付けボタンと『貼り付けて置換』は、貼った文章の改行コードにこの設定を合わせます。\
     ⌘V は設定を変えません。Unified のコピーは After の設定に従います";
/// テーマのポップアップの項目の並び。タグはこの添字。
pub(crate) const THEMES: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

/// アプリの外観。設定ファイル（段階 3）までは保存せず、起動のたびにシステムに戻る。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::System => "システム",
            Self::Light => "ライト",
            Self::Dark => "ダーク",
        }
    }

    /// ダークにするか。`None` はシステムの設定に従う。
    pub(crate) const fn dark(self) -> Option<bool> {
        match self {
            Self::System => None,
            Self::Light => Some(false),
            Self::Dark => Some(true),
        }
    }
}

/// 並び `items` の中の `value` のタグ（添字）。
pub(crate) fn tag_of<T: PartialEq>(items: &[T], value: &T) -> isize {
    (0..)
        .zip(items)
        .find_map(|(tag, item)| (item == value).then_some(tag))
        .unwrap_or(-1)
}

/// タグ（添字）の項目。範囲の外なら `None`。
pub(crate) fn item_at<T: Copy>(items: &[T], tag: isize) -> Option<T> {
    usize::try_from(tag)
        .ok()
        .and_then(|slot| items.get(slot))
        .copied()
}

const fn side_title(side: Side) -> &'static str {
    match side {
        Side::Original => "Before",
        Side::Modified => "After",
    }
}

const fn eol_title(eol: Eol) -> &'static str {
    match eol {
        Eol::Lf => "LF",
        Eol::Crlf => "CRLF",
    }
}

/// 入力ペインの上の細いバー: 見出し・改行コード・貼り付け（全文を置換）・クリア（片側）。
#[derive(Debug)]
pub(crate) struct InputBar {
    pub(crate) view: Retained<NSView>,
    eol: Retained<NSPopUpButton>,
    #[cfg_attr(
        not(feature = "e2e-driver"),
        expect(dead_code, reason = "e2e の台本でだけ押す")
    )]
    clear: Retained<NSButton>,
    #[cfg_attr(
        not(feature = "e2e-driver"),
        expect(dead_code, reason = "e2e の台本でだけ送り先を確かめる")
    )]
    paste: Retained<NSButton>,
    /// 不可視・紛らわしい文字が多すぎて枠を省いたときの知らせ（Monaco の帯に当たる）。普段は隠す。
    crowded: Retained<NSTextField>,
}

impl InputBar {
    pub(crate) fn new(mtm: MainThreadMarker, side: Side) -> Self {
        let view = bar_view(mtm, INPUT_BAR_HEIGHT);
        let width = view.frame().size.width;
        let tag = tag_of(&SIDES, &side);
        let title = side_title(side);

        let heading = label(mtm, title);
        heading.setFont(Some(&NSFont::boldSystemFontOfSize(
            NSFont::smallSystemFontSize(),
        )));
        let heading_end = place_at(&view, &heading, PADDING);
        view.addSubview(&heading);

        let clear = icon_button(
            mtm,
            "trash",
            &format!("{title} をクリア"),
            sel!(clearInput:),
            tag,
        );
        let paste = icon_button(
            mtm,
            "doc.on.clipboard",
            &format!("{title} をクリップボードの文字列で置き換え"),
            sel!(pasteReplaceSide:),
            tag,
        );
        let eol = popup(mtm, EOLS.map(eol_title), sel!(selectEol:), tag);
        // 改行を LF で持ち、コピーで変える仕組みは利用者に見えないので、ツールチップで説明する（設計書 6 章）。
        eol.setToolTip(Some(&NSString::from_str(&format!(
            "{title} の改行コード。{EOL_HELP}"
        ))));
        let mut right = width - PADDING;
        let controls: [&NSControl; 3] = [&clear, &paste, &eol];
        for control in controls {
            right = place_right(&view, control, right) - GAP;
        }
        // 見出しと右の部品の間を埋め、バーが狭ければ末尾を省く（全文はツールチップで読める）。
        let crowded = label(mtm, "");
        crowded.setTextColor(Some(&NSColor::systemOrangeColor()));
        crowded.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        let left = heading_end + GAP + GAP;
        crowded.sizeToFit();
        let height = crowded.frame().size.height;
        crowded.setFrame(NSRect::new(
            NSPoint::new(left, centered_y(&view, height)),
            NSSize::new((right - left).max(0.0), height),
        ));
        crowded.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        crowded.setHidden(true);
        view.addSubview(&crowded);
        Self {
            view,
            eol,
            clear,
            paste,
            crowded,
        }
    }

    pub(crate) fn show_eol(&self, eol: Eol) {
        self.eol.selectItemWithTag(tag_of(&EOLS, &eol));
    }

    /// 枠を省いたことを知らせる。`None` なら隠す。
    pub(crate) fn show_crowded(&self, crowded: Option<Crowded>) {
        let Some(crowded) = crowded else {
            self.crowded.setHidden(true);
            return;
        };
        let message = NSString::from_str(crowded.message());
        self.crowded.setStringValue(&message);
        self.crowded.setToolTip(Some(&message));
        self.crowded.setHidden(false);
    }

    /// 枠を省いた知らせの文言（隠しているなら `None`）。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn crowded_text(&self) -> Option<String> {
        (!self.crowded.isHidden()).then(|| self.crowded.stringValue().to_string())
    }
}

/// 幅が狭いために Unified で出しているときの説明（ステータスバーと、表示の形の切り替えのツールチップ）。
pub(crate) const NARROW_TEXT: &str = "幅が狭いため Unified で表示中";
/// Compact の文字の強調を上限で粗く塗ったときの、ステータスバーのツールチップ（計画書の段階 2 の文言）。
pub(crate) const COMPACT_SIMPLIFIED_TOOLTIP: &str =
    "大きな入力のため、一部の文字の強調を簡略にしています";

/// 表示の形の切り替えの項目の並び（表示メニューの Unified / Side by Side と同じ順）。
pub(crate) const LAYOUTS: [Layout; 2] = [Layout::Unified, Layout::SideBySide];

/// 差分パネルの上のヘッダー: 見出し（左）、表示の形の切り替え・最小化・最大化（右）。
#[derive(Debug)]
pub(crate) struct DiffHeader {
    pub(crate) view: Retained<NSView>,
    layout: Retained<NSSegmentedControl>,
    compact: Retained<NSButton>,
    minimize: Retained<NSButton>,
    maximize: Retained<NSButton>,
}

impl DiffHeader {
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        let view = bar_view(mtm, DIFF_HEADER_HEIGHT);
        let width = view.frame().size.width;

        let heading = label(mtm, "差分表示");
        heading.setFont(Some(&NSFont::boldSystemFontOfSize(
            NSFont::smallSystemFontSize(),
        )));
        place_left(&view, &heading, PADDING);

        let layout = ffi::controls::segmented(
            mtm,
            &["Unified", "Side by Side"],
            sel!(selectLayoutSegment:),
        );
        layout.setControlSize(NSControlSize::Small);
        layout.setFont(Some(&NSFont::systemFontOfSize(
            NSFont::smallSystemFontSize(),
        )));
        for (segment, tooltip) in (0..).zip(["Unified (⌘1)", "Side by Side (⌘2)"]) {
            layout.setToolTip_forSegment(Some(&NSString::from_str(tooltip)), segment);
        }
        layout.sizeToFit();

        // 現行と同じく、表示の形の切り替えの右に置く。
        let compact = NSButton::initWithFrame(NSButton::alloc(mtm), NSRect::ZERO);
        compact.setButtonType(NSButtonType::Switch);
        compact.setTitle(&NSString::from_str("Compact"));
        compact.setControlSize(NSControlSize::Small);
        compact.setFont(Some(&NSFont::systemFontOfSize(
            NSFont::smallSystemFontSize(),
        )));
        compact.setToolTip(Some(&NSString::from_str("Compact Mode (⌘3)")));
        ffi::controls::send_to_responder_chain(&compact, sel!(toggleCompact:));
        compact.sizeToFit();

        let minimize = icon_button(mtm, "chevron.down", "", sel!(toggleDiffMinimized:), 0);
        let maximize = icon_button(
            mtm,
            "arrow.up.left.and.arrow.down.right",
            "",
            sel!(toggleDiffMaximized:),
            0,
        );
        let mut right = width - PADDING;
        let controls: [&NSControl; 4] = [&maximize, &minimize, &compact, &layout];
        for control in controls {
            right = place_right(&view, control, right) - GAP;
        }
        let header = Self {
            view,
            layout,
            compact,
            minimize,
            maximize,
        };
        header.show_layout(Layout::SideBySide, false);
        header.show_panel(PanelLayout::Split);
        header
    }

    /// 実際の表示の形を選んだ状態にする。`narrow` は、幅が狭いために Unified で出しているか。
    pub(crate) fn show_layout(&self, layout: Layout, narrow: bool) {
        self.layout.setSelectedSegment(tag_of(&LAYOUTS, &layout));
        self.layout
            .setToolTip(narrow.then(|| NSString::from_str(NARROW_TEXT)).as_deref());
    }

    /// Compact のチェックボックスを、今の設定に合わせる。
    pub(crate) fn show_compact(&self, on: bool) {
        self.compact.setState(if on {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
    }

    /// 最小化と最大化のボタンの絵と説明を、今の畳み方に合わせる。
    pub(crate) fn show_panel(&self, panel: PanelLayout) {
        let (minimize, minimize_tip) = if panel == PanelLayout::DiffMinimized {
            ("chevron.up", "パネルを復元")
        } else {
            ("chevron.down", "パネルを最小化")
        };
        let (maximize, maximize_tip) = if panel == PanelLayout::DiffMaximized {
            ("arrow.down.right.and.arrow.up.left", "元のサイズに戻す")
        } else {
            ("arrow.up.left.and.arrow.down.right", "差分を最大化")
        };
        for (button, name, tip) in [
            (&self.minimize, minimize, minimize_tip),
            (&self.maximize, maximize, maximize_tip),
        ] {
            button.setImage(symbol(name, tip).as_deref());
            button.setToolTip(Some(&NSString::from_str(tip)));
        }
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn layout_control(&self) -> &NSSegmentedControl {
        &self.layout
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn panel_buttons(&self) -> [&NSButton; 2] {
        [&self.minimize, &self.maximize]
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn compact_checkbox(&self) -> &NSButton {
        &self.compact
    }
}

/// 差分パネルの下のステータスバー: 統計と状態（左）、言語（右）。
#[derive(Debug)]
pub(crate) struct StatusBar {
    pub(crate) view: Retained<NSView>,
    added: Retained<NSTextField>,
    removed: Retained<NSTextField>,
    hunks: Retained<NSTextField>,
    spinner: Retained<NSProgressIndicator>,
    /// インジケータを回しているか（回していないときは描かれないが、場所は詰める）。
    spinning: Cell<bool>,
    /// 出している統計と状態。同じなら書き直さない（状態は打つたびに確かめるので、AppKit を呼ぶのを省く）。
    shown_stats: Cell<Option<DiffStats>>,
    shown_status: Cell<DiffStatus>,
    status: Retained<NSTextField>,
    language: Retained<NSPopUpButton>,
}

impl StatusBar {
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        let view = bar_view(mtm, STATUS_BAR_HEIGHT);
        let size = view.frame().size;

        // 上の差分パネルとの区切り線。
        let separator = NSBox::initWithFrame(
            NSBox::alloc(mtm),
            NSRect::new(
                NSPoint::new(0.0, size.height - 1.0),
                NSSize::new(size.width, 1.0),
            ),
        );
        separator.setBoxType(NSBoxType::Separator);
        separator.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
        );
        view.addSubview(&separator);

        // 数字の幅をそろえ、打つたびに統計の位置が揺れないようにする。
        let digits = NSFont::monospacedDigitSystemFontOfSize_weight(
            NSFont::smallSystemFontSize(),
            ffi::controls::font_weight_regular(),
        );
        let stat = |color: &NSColor| {
            let field = label(mtm, "");
            field.setFont(Some(&digits));
            field.setTextColor(Some(color));
            field.setHidden(true);
            view.addSubview(&field);
            field
        };
        let added = stat(&colors::stat_added());
        let removed = stat(&colors::stat_removed());
        let hunks = stat(&NSColor::secondaryLabelColor());

        let spinner = NSProgressIndicator::initWithFrame(
            NSProgressIndicator::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(12.0, 12.0)),
        );
        spinner.setStyle(NSProgressIndicatorStyle::Spinning);
        spinner.setControlSize(NSControlSize::Small);
        spinner.setDisplayedWhenStopped(false);
        view.addSubview(&spinner);

        let status = label(mtm, "");
        status.setTextColor(Some(&NSColor::secondaryLabelColor()));
        status.setHidden(true);
        view.addSubview(&status);

        let language = popup(
            mtm,
            LANGUAGES.map(|language| language.map_or("Plain Text", Language::display_name)),
            sel!(selectLanguage:),
            0,
        );
        language.setToolTip(Some(&NSString::from_str("言語")));
        place_right(&view, &language, size.width - PADDING);

        let bar = Self {
            view,
            added,
            removed,
            hunks,
            spinner,
            spinning: Cell::new(false),
            shown_stats: Cell::new(None),
            shown_status: Cell::new(DiffStatus::UpToDate),
            status,
            language,
        };
        bar.arrange();
        bar
    }

    /// 差分の統計を出す。`None`（まだ差分がない）なら隠す。
    pub(crate) fn show_stats(&self, stats: Option<DiffStats>) {
        if self.shown_stats.replace(stats) == stats {
            return;
        }
        let fields = [&self.added, &self.removed, &self.hunks];
        match stats {
            Some(DiffStats {
                added,
                removed,
                hunks,
            }) => {
                let texts = [
                    format!("+{added}"),
                    format!("-{removed}"),
                    format!("{hunks} hunks"),
                ];
                for (field, text) in fields.into_iter().zip(texts) {
                    field.setStringValue(&NSString::from_str(&text));
                    field.setHidden(false);
                }
            }
            None => {
                for field in fields {
                    field.setHidden(true);
                }
            }
        }
        self.arrange();
    }

    pub(crate) fn show_status(&self, status: DiffStatus) {
        if self.shown_status.replace(status) == status {
            return;
        }
        let (text, tooltip) = match status {
            DiffStatus::Composing => (Some("変換中…"), None),
            DiffStatus::Updating => (Some("差分を更新中…"), None),
            DiffStatus::Simplified => (
                Some("簡易表示"),
                Some("大きな入力のため、変更範囲をまとめて表示しています"),
            ),
            DiffStatus::CompactSimplified => (Some("簡易表示"), Some(COMPACT_SIMPLIFIED_TOOLTIP)),
            DiffStatus::Narrow => (
                Some(NARROW_TEXT),
                Some("ウィンドウを広げると Side by Side に戻ります"),
            ),
            DiffStatus::UpToDate => (None, None),
        };
        self.status
            .setStringValue(&NSString::from_str(text.unwrap_or_default()));
        self.status.setHidden(text.is_none());
        self.status
            .setToolTip(tooltip.map(NSString::from_str).as_deref());
        let spinning = status == DiffStatus::Updating;
        if self.spinning.replace(spinning) != spinning {
            ffi::controls::set_spinning(&self.spinner, spinning);
        }
        self.arrange();
    }

    pub(crate) fn show_language(&self, language: Option<Language>) {
        self.language
            .selectItemWithTag(tag_of(&LANGUAGES, &language));
    }

    /// 左の部品を、見えているものだけ詰めて並べる（文字の幅が変わるたびに呼ぶ）。
    fn arrange(&self) {
        let mut left = PADDING;
        for field in [&self.added, &self.removed, &self.hunks] {
            if !field.isHidden() {
                left = place_at(&self.view, field, left) + GAP;
            }
        }
        if !self.status.isHidden() {
            left += GAP;
            if self.spinning.get() {
                left = center_at(&self.view, &self.spinner, left) + GAP / 2.0;
            }
            place_at(&self.view, &self.status, left);
        }
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn texts(&self) -> StatusTexts {
        let visible =
            |field: &NSTextField| (!field.isHidden()).then(|| field.stringValue().to_string());
        StatusTexts {
            stats: [&self.added, &self.removed, &self.hunks].map(|field| visible(field)),
            status: visible(&self.status),
            status_tooltip: self.status.toolTip().map(|tip| tip.to_string()),
            language: self
                .language
                .titleOfSelectedItem()
                .map(|title| title.to_string()),
        }
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn language_popup(&self) -> &NSPopUpButton {
        &self.language
    }
}

/// e2e の台本が確かめる、ステータスバーの見えている文字。
#[cfg(feature = "e2e-driver")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StatusTexts {
    pub(crate) stats: [Option<String>; 3],
    pub(crate) status: Option<String>,
    /// 状態の表示のツールチップ。
    pub(crate) status_tooltip: Option<String>,
    /// 言語のポップアップで選んでいる項目の名前。
    pub(crate) language: Option<String>,
}

#[cfg(feature = "e2e-driver")]
impl InputBar {
    pub(crate) fn eol_popup(&self) -> &NSPopUpButton {
        &self.eol
    }

    pub(crate) fn paste_button(&self) -> &NSButton {
        &self.paste
    }

    pub(crate) fn clear_button(&self) -> &NSButton {
        &self.clear
    }
}

/// ウィンドウのツールバー: テーマ・空白無視・折り返し・入替・クリア。
#[derive(Debug)]
pub(crate) struct Toolbar {
    object: Retained<NSToolbar>,
    /// `NSToolbar` のデリゲートは弱参照なので、ウィンドウと一緒に持ち続ける。
    _delegate: Retained<ToolbarDelegate>,
    theme: Retained<NSPopUpButton>,
    ignore_whitespace: ToggleButton,
    word_wrap: ToggleButton,
}

/// ツールバーのトグルの SF Symbol。オンの間は塗りつぶしの版にする（設計書 9 章）。塗りつぶしの版がある
/// 記号から選ぶ（空白の `space` と改行の `arrow.turn.down.left` にはない）。どちらも macOS 11 からある。
#[derive(Clone, Copy, Debug)]
struct ToggleSymbol {
    off: &'static str,
    on: &'static str,
    /// アクセシビリティの名前。
    description: &'static str,
}

const IGNORE_WHITESPACE_SYMBOL: ToggleSymbol = ToggleSymbol {
    off: "arrow.left.and.right.square",
    on: "arrow.left.and.right.square.fill",
    description: "空白の違いを無視",
};

// SF Symbols に折り返しの記号はないので、行の終わりで折り返す矢印を使う。
const WORD_WRAP_SYMBOL: ToggleSymbol = ToggleSymbol {
    off: "arrow.uturn.down.circle",
    on: "arrow.uturn.down.circle.fill",
    description: "折り返し",
};

/// オンとオフで画像を替えるトグル。オンの間は押した状態でも示す。
#[derive(Debug)]
struct ToggleButton {
    button: Retained<NSButton>,
    off: Option<Retained<NSImage>>,
    on: Option<Retained<NSImage>>,
}

impl ToggleButton {
    fn new(mtm: MainThreadMarker, symbols: ToggleSymbol, tooltip: &str, action: Sel) -> Self {
        let button = NSButton::initWithFrame(
            NSButton::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(32.0, 24.0)),
        );
        button.setButtonType(NSButtonType::PushOnPushOff);
        button.setBezelStyle(NSBezelStyle::Toolbar);
        button.setImagePosition(NSCellImagePosition::ImageOnly);
        button.setToolTip(Some(&NSString::from_str(tooltip)));
        ffi::controls::send_to_responder_chain(&button, action);
        let toggle = Self {
            button,
            off: symbol(symbols.off, symbols.description),
            on: symbol(symbols.on, symbols.description),
        };
        toggle.show(false);
        toggle
    }

    fn show(&self, on: bool) {
        let (state, image) = if on {
            (NSControlStateValueOn, &self.on)
        } else {
            (NSControlStateValueOff, &self.off)
        };
        self.button.setState(state);
        self.button.setImage(image.as_deref());
    }

    /// 今の画像がオンの（塗りつぶしの）画像か（計測の台本用）。
    #[cfg(feature = "e2e-driver")]
    fn shows_filled(&self) -> bool {
        let shown = self.button.image();
        shown.is_some()
            && shown.as_deref().map(std::ptr::from_ref)
                == self.on.as_deref().map(std::ptr::from_ref)
    }
}

impl Toolbar {
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        let theme = popup(mtm, THEMES.map(Theme::title), sel!(selectTheme:), 0);
        theme.setToolTip(Some(&NSString::from_str("テーマ")));
        let theme_item = toolbar_item(mtm, "theme", "テーマ");
        theme_item.setView(Some(&theme));

        let ignore_whitespace = ToggleButton::new(
            mtm,
            IGNORE_WHITESPACE_SYMBOL,
            "行頭と行末の空白の違いを無視",
            sel!(toggleIgnoreWhitespace:),
        );
        let ignore_item = toolbar_item(mtm, "ignoreWhitespace", "空白無視");
        ignore_item.setView(Some(&ignore_whitespace.button));

        let word_wrap = ToggleButton::new(
            mtm,
            WORD_WRAP_SYMBOL,
            "入力の長い行を折り返す",
            sel!(toggleWordWrap:),
        );
        let wrap_item = toolbar_item(mtm, "wordWrap", "折り返し");
        wrap_item.setView(Some(&word_wrap.button));

        let swap_item = toolbar_item(mtm, "swap", "入れ替え");
        swap_item.setImage(symbol("arrow.left.arrow.right", "左右を入れ替え").as_deref());
        swap_item.setToolTip(Some(&NSString::from_str("左右を入れ替え（⇧⌘K）")));
        swap_item.setBordered(true);
        ffi::controls::send_item_to_responder_chain(&swap_item, sel!(swapInputs:));

        let clear_item = toolbar_item(mtm, "clear", "クリア");
        clear_item.setImage(symbol("trash", "クリア").as_deref());
        clear_item.setToolTip(Some(&NSString::from_str("両側をクリア（⌘K）")));
        clear_item.setBordered(true);
        ffi::controls::send_item_to_responder_chain(&clear_item, sel!(clearInputs:));

        let delegate = ToolbarDelegate::new(
            mtm,
            vec![theme_item, ignore_item, wrap_item, swap_item, clear_item],
        );
        let toolbar = NSToolbar::initWithIdentifier(
            NSToolbar::alloc(mtm),
            &NSString::from_str("SnipDiffToolbar"),
        );
        toolbar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        toolbar.setAllowsUserCustomization(false);
        toolbar.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*delegate)));
        Self {
            object: toolbar,
            _delegate: delegate,
            theme,
            ignore_whitespace,
            word_wrap,
        }
    }

    /// テーマのポップアップに、`tag`（`THEMES` の添字）の項目を選んだ状態で出す。
    pub(crate) fn show_theme(&self, tag: isize) {
        self.theme.selectItemWithTag(tag);
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn theme_popup(&self) -> &NSPopUpButton {
        &self.theme
    }

    /// ウィンドウに付ける。ウィンドウの中身の大きさはツールバーを除いた分になる。
    pub(crate) fn attach_to(&self, window: &NSWindow) {
        window.setToolbar(Some(&self.object));
    }

    pub(crate) fn show_ignore_whitespace(&self, on: bool) {
        self.ignore_whitespace.show(on);
    }

    pub(crate) fn show_word_wrap(&self, on: bool) {
        self.word_wrap.show(on);
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn ignore_whitespace_button(&self) -> &NSButton {
        &self.ignore_whitespace.button
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn word_wrap_button(&self) -> &NSButton {
        &self.word_wrap.button
    }

    /// 空白無視と折り返しのボタンが、塗りつぶしの画像を出しているか。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn toggles_filled(&self) -> [bool; 2] {
        [&self.ignore_whitespace, &self.word_wrap].map(ToggleButton::shows_filled)
    }
}

/// 横に伸びるバーの土台。幅は仮の値で、ウィンドウに置いたときに自動で伸び縮みする。
fn bar_view(mtm: MainThreadMarker, height: f64) -> Retained<NSView> {
    let view = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::ZERO, NSSize::new(600.0, height)),
    );
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    view
}

fn label(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    field
}

fn symbol(name: &str, description: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(description)),
    );
    if image.is_none() {
        crate::diag::log!("SF Symbol が見つからない: {name}");
    }
    image
}

/// アイコンだけのボタン。説明はアクセシビリティの名前とツールチップに使う。
fn icon_button(
    mtm: MainThreadMarker,
    name: &str,
    description: &str,
    action: Sel,
    tag: isize,
) -> Retained<NSButton> {
    let button = NSButton::initWithFrame(
        NSButton::alloc(mtm),
        NSRect::new(NSPoint::ZERO, ICON_BUTTON),
    );
    button.setImage(symbol(name, description).as_deref());
    button.setImagePosition(NSCellImagePosition::ImageOnly);
    button.setBordered(false);
    button.setToolTip(Some(&NSString::from_str(description)));
    button.setTag(tag);
    ffi::controls::send_to_responder_chain(&button, action);
    button
}

/// 選ぶと `action` を送るポップアップ。項目のタグは `titles` の添字、ポップアップ自身のタグは `tag`。
fn popup<const N: usize>(
    mtm: MainThreadMarker,
    titles: [&str; N],
    action: Sel,
    tag: isize,
) -> Retained<NSPopUpButton> {
    let popup =
        NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    popup.setControlSize(NSControlSize::Small);
    popup.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    for (item_tag, title) in (0..).zip(titles) {
        popup.addItemWithTitle(&NSString::from_str(title));
        if let Some(item) = popup.lastItem() {
            item.setTag(item_tag);
        }
    }
    popup.setTag(tag);
    popup.sizeToFit();
    ffi::controls::send_to_responder_chain(&popup, action);
    popup
}

fn toolbar_item(mtm: MainThreadMarker, identifier: &str, title: &str) -> Retained<NSToolbarItem> {
    let item = NSToolbarItem::initWithItemIdentifier(
        NSToolbarItem::alloc(mtm),
        &NSString::from_str(identifier),
    );
    let title = NSString::from_str(title);
    item.setLabel(&title);
    item.setPaletteLabel(&title);
    item
}

/// 縦の中央に置く y。
fn centered_y(bar: &NSView, height: f64) -> f64 {
    ((bar.frame().size.height - height) / 2.0).round()
}

/// 左端を `x` にして置き、右端を返す。左に固定し、バーの幅が変わっても動かない。
fn place_at(bar: &NSView, control: &NSControl, x: f64) -> f64 {
    control.sizeToFit();
    let size = control.frame().size;
    control.setFrameOrigin(NSPoint::new(x, centered_y(bar, size.height)));
    control.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMaxXMargin);
    x + size.width
}

fn place_left(bar: &NSView, control: &NSControl, x: f64) {
    place_at(bar, control, x);
    bar.addSubview(control);
}

/// 右端を `right` にして置き、左端を返す。右に固定し、バーの幅が変わると一緒に動く。
fn place_right(bar: &NSView, control: &NSControl, right: f64) -> f64 {
    let size = control.frame().size;
    let x = right - size.width;
    control.setFrameOrigin(NSPoint::new(x, centered_y(bar, size.height)));
    control.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
    bar.addSubview(control);
    x
}

/// インジケータを左端 `x` に置き、右端を返す。
fn center_at(bar: &NSView, view: &NSView, x: f64) -> f64 {
    let size = view.frame().size;
    view.setFrameOrigin(NSPoint::new(x, centered_y(bar, size.height)));
    x + size.width
}
