//! 入力ペインの上のバー・差分パネルのヘッダー・ステータスバー・ツールバー（設計書 9 章）。
//!
//! 部品のアクションはターゲットなしで送り、メニューと同じくアプリのデリゲートが受ける。部品の表示は、
//! ウィンドウが session と差分の結果から写す。

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadOnly as _, sel};
use objc2_app_kit::{
    NSAccessibility as _, NSAutoresizingMaskOptions, NSBezelStyle, NSBox, NSBoxType, NSButton,
    NSButtonType, NSCellImagePosition, NSColor, NSControl, NSControlSize, NSControlStateValueOff,
    NSControlStateValueOn, NSFont, NSImage, NSLineBreakMode, NSPopUpButton, NSProgressIndicator,
    NSProgressIndicatorStyle, NSSegmentedControl, NSTextField, NSToolbar, NSToolbarDisplayMode,
    NSToolbarItem, NSView, NSWindow,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};
use snipdiff_core::compute::DiffStats;
use snipdiff_core::highlight::Language;
use snipdiff_core::session::{Command, FONT_SIZE_MAX, FONT_SIZE_MIN, FONT_SIZE_STEP, Options};
use snipdiff_core::settings::{TAB_SIZES, Theme};
use snipdiff_core::status::DiffStatus;
use snipdiff_core::text::Eol;
use snipdiff_core::unicode::Crowded;
use snipdiff_core::view::{Layout, RenderWhitespace, Side};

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
/// 対になる部品（見出しとポップアップ、インデントの方式と幅）の間。
const PAIR_GAP: f64 = GAP / 2.0;
/// ステータスバーの部品のまとまりの間（現行のフッターの区切りの「|」の代わり）。
const GROUP_GAP: f64 = GAP * 2.0;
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
/// テーマのポップアップと、表示 > テーマ と、設定ウィンドウのテーマの項目の並び。タグはこの添字。
pub(crate) const THEMES: [Theme; 3] = [Theme::Auto, Theme::Light, Theme::Dark];

pub(crate) const fn theme_title(theme: Theme) -> &'static str {
    match theme {
        Theme::Auto => "システム",
        Theme::Light => "ライト",
        Theme::Dark => "ダーク",
    }
}

/// ダークにするか。`None` はシステムの設定に従う。
pub(crate) const fn theme_dark(theme: Theme) -> Option<bool> {
    match theme {
        Theme::Auto => None,
        Theme::Light => Some(false),
        Theme::Dark => Some(true),
    }
}

/// ステータスバーの文字の大きさの選択肢（現行のフッターと同じ 10〜36 の 2 刻み）。タグはこの添字。
pub(crate) const FONT_SIZES: [u8; ((FONT_SIZE_MAX - FONT_SIZE_MIN) / FONT_SIZE_STEP + 1) as usize] = {
    let mut sizes = [0; ((FONT_SIZE_MAX - FONT_SIZE_MIN) / FONT_SIZE_STEP + 1) as usize];
    let mut size = FONT_SIZE_MIN;
    let mut index = 0;
    while index < sizes.len() {
        sizes[index] = size;
        size += FONT_SIZE_STEP;
        index += 1;
    }
    sizes
};
/// 空白文字の表示の選択肢（現行の設定画面とフッターの順）。ステータスバーと設定ウィンドウで共通。
/// タグはこの添字。
pub(crate) const RENDER_WHITESPACES: [(RenderWhitespace, &str); 5] = [
    (RenderWhitespace::None, "表示しない"),
    (RenderWhitespace::Boundary, "単語間の 1 個以外"),
    (RenderWhitespace::Selection, "選択範囲だけ"),
    (RenderWhitespace::Trailing, "行末だけ"),
    (RenderWhitespace::All, "すべて"),
];
/// インデントの方式の選択肢（設定の insertSpaces）。タグはこの添字。
pub(crate) const INDENTS: [(bool, &str); 2] = [(true, "スペース"), (false, "タブ")];

/// 選択肢の並び `choices` の中で、値が `value` の項目のタグ（添字）。
pub(crate) fn tag_of_value<T: PartialEq + Copy>(choices: &[(T, &str)], value: T) -> isize {
    (0..)
        .zip(choices)
        .find_map(|(tag, (choice, _))| (*choice == value).then_some(tag))
        .unwrap_or(-1)
}

/// 空白文字の表示のポップアップ（項目は `RENDER_WHITESPACES` の順）の、名前だけでは伝わりにくい
/// 「単語間の 1 個以外」（Monaco の boundary）に、項目のツールチップで説明を付ける。
pub(crate) fn explain_render_whitespace(popup: &NSPopUpButton) {
    let boundary = tag_of_value(&RENDER_WHITESPACES, RenderWhitespace::Boundary);
    if let Some(item) = popup.itemAtIndex(boundary) {
        item.setToolTip(Some(&NSString::from_str(
            "単語の間の 1 個だけのスペースを除き、連続する空白・タブ・行頭と行末の空白を表示します",
        )));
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
        // ポップアップは選んだ項目（LF など）を読むだけなので、何の設定かを名前で示す。
        eol.setAccessibilityLabel(Some(&NSString::from_str(&format!("{title} の改行コード"))));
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
        // 読み上げは項目の名前（Unified など）だけでは何を選ぶ部品か分からないので、まとまりの名前を付ける。
        layout.setAccessibilityLabel(Some(&NSString::from_str("差分の表示の形式")));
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

/// ステータスバーで変える表示の設定。ポップアップのタグはこの添字で、アクションは
/// `changeSessionOption:`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusOption {
    FontSize,
    RenderWhitespace,
    Indent,
    TabSize,
}

pub(crate) const STATUS_OPTIONS: [StatusOption; 4] = [
    StatusOption::FontSize,
    StatusOption::RenderWhitespace,
    StatusOption::Indent,
    StatusOption::TabSize,
];

/// 送り主のステータスバーのポップアップから、今の比較に通すコマンドを読む。
pub(crate) fn status_command(sender: &AnyObject) -> Option<Command> {
    let popup = sender.downcast_ref::<NSPopUpButton>()?;
    let chosen = usize::try_from(popup.selectedTag()).ok()?;
    let command = match item_at(&STATUS_OPTIONS, popup.tag())? {
        StatusOption::FontSize => Command::SetFontSize(*FONT_SIZES.get(chosen)?),
        StatusOption::RenderWhitespace => {
            Command::SetRenderWhitespace(RENDER_WHITESPACES.get(chosen)?.0)
        }
        StatusOption::Indent => Command::SetInsertSpaces(INDENTS.get(chosen)?.0),
        StatusOption::TabSize => Command::SetTabSize(*TAB_SIZES.get(chosen)?),
    };
    Some(command)
}

/// 差分パネルの下のステータスバー: 統計と状態（左）、表示の設定・言語・設定ボタン（右。現行のフッターと
/// 同じ並び）。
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
    /// `STATUS_OPTIONS` の順のポップアップ。先頭（文字の大きさ）が右の部品の左端。
    options: [Retained<NSPopUpButton>; 4],
    language: Retained<NSPopUpButton>,
    settings: Retained<NSButton>,
    /// 右の部品を置いたか（[`StatusBar::place_controls`]）。
    controls_placed: Cell<bool>,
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
        status.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        status.setHidden(true);
        view.addSubview(&status);

        // 右の部品は作って状態を合わせられるようにしておき、置くのは最初のフレームの後
        // （`place_controls`）。ポップアップの幅の計算は項目ごとに文字を測るので、ここで置くと起動が
        // 約 15ms 遅れる（設計書 12 章）。
        let options = STATUS_OPTIONS.map(|option| status_option_popup(mtm, option));
        let language = unsized_popup(
            mtm,
            LANGUAGES.map(|language| language.map_or("Plain Text", Language::display_name)),
            sel!(selectLanguage:),
            0,
        );
        name_control(&language, "言語");
        let settings = icon_button(mtm, "gearshape", "設定（⌘,）", sel!(showPreferences:), 0);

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
            options,
            language,
            settings,
            controls_placed: Cell::new(false),
        };
        bar.arrange();
        bar
    }

    /// 右の部品を置く。最初のフレームの後に 1 回だけ呼ぶ（2 回目からは何もしない）。
    pub(crate) fn place_controls(&self, mtm: MainThreadMarker) {
        if self.controls_placed.replace(true) {
            return;
        }
        place_status_controls(
            mtm,
            &self.view,
            &self.options,
            &self.language,
            &self.settings,
        );
        self.arrange();
    }

    /// session の表示の設定を、ステータスバーのポップアップに写す。
    pub(crate) fn show_options(&self, options: &Options) {
        let [font_size, render_whitespace, indent, tab_size] = &self.options;
        font_size.selectItemWithTag(tag_of(&FONT_SIZES, &options.font_size));
        render_whitespace
            .selectItemWithTag(tag_of_value(&RENDER_WHITESPACES, options.render_whitespace));
        indent.selectItemWithTag(tag_of_value(&INDENTS, options.insert_spaces));
        tab_size.selectItemWithTag(tag_of(&TAB_SIZES, &options.tab_size));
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
            // 右の部品の手前までの幅にし、入りきらなければ末尾を省く。幅はバーと一緒に伸び縮みさせる
            // （右の部品はバーの右端に付いて動くので、間はいつも同じになる）。
            let right = self.right_controls_left() - GROUP_GAP;
            let mut frame = self.status.frame();
            frame.size.width = (right - left).max(0.0);
            self.status.setFrame(frame);
            self.status
                .setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        }
    }

    /// 右の部品（文字の大きさのポップアップから設定ボタンまで）の左端。置く前はバーの右端の余白の手前。
    fn right_controls_left(&self) -> f64 {
        if self.controls_placed.get() {
            self.options[0].frame().origin.x
        } else {
            self.view.frame().size.width - PADDING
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

    #[cfg(feature = "e2e-driver")]
    /// `STATUS_OPTIONS` の順のポップアップ。
    pub(crate) fn option_popups(&self) -> [&NSPopUpButton; 4] {
        self.options.each_ref().map(|popup| &**popup)
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn settings_button(&self) -> &NSButton {
        &self.settings
    }

    #[cfg(feature = "e2e-driver")]
    /// 右の部品のうち、バーに置かれていないか、幅を項目に合わせていない（幅が 0）ものの数。
    pub(crate) fn unplaced_controls(&self) -> usize {
        let popups = self.options.iter().chain([&self.language]);
        let controls = popups
            .map(|popup| -> &NSControl { popup })
            .chain([&**self.settings]);
        let subviews = self.view.subviews();
        controls
            .filter(|control| {
                let view: &NSView = control;
                let placed = subviews.iter().any(|subview| {
                    std::ptr::eq(Retained::as_ptr(&subview), std::ptr::from_ref(view))
                });
                !placed || control.frame().size.width <= 0.0
            })
            .count()
    }

    #[cfg(feature = "e2e-driver")]
    /// 見えている部品のうち、横に重なる 2 つの枠。重なりがなければ `None`。
    pub(crate) fn overlapping(&self) -> Option<(NSRect, NSRect)> {
        let mut frames: Vec<NSRect> = self
            .view
            .subviews()
            .iter()
            .filter(|view| {
                let object: &AnyObject = view;
                // 区切り線は全幅で、止まったインジケータは描かれない。
                !view.isHidden()
                    && object.downcast_ref::<NSBox>().is_none()
                    && (self.spinning.get()
                        || object.downcast_ref::<NSProgressIndicator>().is_none())
            })
            .map(|view| view.frame())
            .collect();
        frames.sort_by(|a, b| a.origin.x.total_cmp(&b.origin.x));
        frames
            .windows(2)
            .find(|pair| pair[0].origin.x + pair[0].size.width > pair[1].origin.x + 0.5)
            .map(|pair| (pair[0], pair[1]))
    }

    #[cfg(feature = "e2e-driver")]
    /// バーの左端より左にはみ出した部品があるか。
    pub(crate) fn clipped(&self) -> bool {
        self.view
            .subviews()
            .iter()
            .any(|view| !view.isHidden() && view.frame().origin.x < 0.0)
    }
}

/// ステータスバーの表示の設定のポップアップ（幅は置くときに合わせる）。名前はツールチップと読み上げに
/// 使う。
fn status_option_popup(mtm: MainThreadMarker, option: StatusOption) -> Retained<NSPopUpButton> {
    let tag = tag_of(&STATUS_OPTIONS, &option);
    let action = sel!(changeSessionOption:);
    let (popup, name) = match option {
        StatusOption::FontSize => {
            let titles = FONT_SIZES.map(|size| format!("{size} pt"));
            (
                unsized_popup(mtm, titles.each_ref().map(String::as_str), action, tag),
                "文字の大きさ",
            )
        }
        StatusOption::RenderWhitespace => {
            let popup = unsized_popup(mtm, RENDER_WHITESPACES.map(|(_, title)| title), action, tag);
            explain_render_whitespace(&popup);
            (popup, "空白文字の表示")
        }
        StatusOption::Indent => (
            unsized_popup(mtm, INDENTS.map(|(_, title)| title), action, tag),
            "インデント",
        ),
        StatusOption::TabSize => {
            let titles = TAB_SIZES.map(|size| size.to_string());
            (
                unsized_popup(mtm, titles.each_ref().map(String::as_str), action, tag),
                "インデントの幅",
            )
        }
    };
    name_control(&popup, name);
    popup
}

/// ステータスバーの右の部品を、右から設定ボタン・言語・インデント・空白文字の表示・文字の大きさの順に
/// 置く（現行のフッターと同じ並び）。ポップアップの幅もここで項目に合わせる。
fn place_status_controls(
    mtm: MainThreadMarker,
    bar: &NSView,
    options: &[Retained<NSPopUpButton>; 4],
    language: &NSPopUpButton,
    settings: &NSButton,
) {
    for popup in options.iter().map(|popup| &**popup).chain([language]) {
        popup.sizeToFit();
    }
    // 空白文字の表示だけは、選んだ項目の名前（「すべて」など）では何の設定か分からないので見出しを付ける
    // （現行のフッターの「空白文字:」）。ほかは項目の名前で分かる。
    let whitespace_label = label(mtm, "空白:");
    whitespace_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    whitespace_label.sizeToFit();
    let [font_size, render_whitespace, indent, tab_size] = options;
    let mut right = bar.frame().size.width - PADDING;
    right = place_right(bar, settings, right) - GAP;
    right = place_right(bar, language, right) - GROUP_GAP;
    right = place_right(bar, tab_size, right) - PAIR_GAP;
    right = place_right(bar, indent, right) - GROUP_GAP;
    right = place_right(bar, render_whitespace, right) - PAIR_GAP;
    right = place_right(bar, &whitespace_label, right) - GROUP_GAP;
    place_right(bar, font_size, right);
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
        let theme = popup(mtm, THEMES.map(theme_title), sel!(selectTheme:), 0);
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

/// 部品の名前を、ツールチップと読み上げの名前に付ける。
fn name_control(control: &NSControl, name: &str) {
    let name = NSString::from_str(name);
    control.setToolTip(Some(&name));
    control.setAccessibilityLabel(Some(&name));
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
    let popup = unsized_popup(mtm, titles, action, tag);
    popup.sizeToFit();
    popup
}

/// [`popup`] の、幅を項目に合わせる前のもの。幅の計算は項目ごとに文字を測るので、項目の多いものは
/// 起動の経路の外で `sizeToFit` する。
fn unsized_popup<const N: usize>(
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
