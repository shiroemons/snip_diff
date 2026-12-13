//! 設定ウィンドウ（設計書 9 章・11 章）。タブは一般・デフォルト・開発者向け（開発ビルドだけ）。
//!
//! 変更はすぐに反映して保存し、キャンセルはない。部品のアクション（`changePreference:`）はターゲットなしで
//! 送り、メニューと同じくアプリのデリゲートが受ける。部品のタグが項目（[`ITEMS`] の添字）で、値は
//! ポップアップで選んだ項目のタグかチェックボックスの状態。部品の表示は、アプリが設定から写す。
//!
//! 各タブの下の「デフォルトに戻す…」は `resetPreferences:` を送り（タグは [`RESET_SCOPES`] の添字）、
//! アプリが確認のシートを出してから、そのタブの項目だけを既定値に戻す。

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadOnly as _, Message as _, sel};
use objc2_app_kit::{
    NSAccessibility as _, NSBezelStyle, NSButton, NSButtonType, NSColor, NSControl,
    NSControlStateValueOff, NSControlStateValueOn, NSFont, NSGridCell, NSGridCellPlacement,
    NSGridRowAlignment, NSGridView, NSImage, NSPopUpButton, NSTabViewController,
    NSTabViewControllerTabStyle, NSTabViewItem, NSTextField, NSView, NSViewController, NSWindow,
    NSWindowToolbarStyle,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSPoint, NSRect, NSSize, NSString};
use snipdiff_core::highlight::Language;
use snipdiff_core::session::{DefaultEol, FONT_SIZE_MAX, FONT_SIZE_MIN, FONT_SIZE_STEP, ViewMode};
use snipdiff_core::settings::{Change, ResetScope, Settings, TAB_SIZES};

use crate::chrome::{self, INDENTS, LANGUAGES, RENDER_WHITESPACES, THEMES, tag_of_value};
use crate::ffi;

/// 開発者向けタブを出すか。現行と同じく開発中のビルドだけに出す。台本のビルドにも出し、タブの切り替えを
/// 確かめられるようにする。
const SHOWS_DEVELOPER_TAB: bool = cfg!(any(debug_assertions, feature = "e2e-driver"));

/// ウィンドウの端と中身の間。
const MARGIN: f64 = 20.0;
/// 説明の文の折り返しの幅。
const NOTE_WIDTH: f64 = 300.0;
/// 項目のまとまりの間に足す余白。
const GROUP_GAP: f64 = 12.0;

/// 設定ウィンドウの項目。部品のタグはこの並びの添字。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Theme,
    AutoUpdate,
    FontSize,
    RenderWhitespace,
    Indent,
    TabSize,
    Eol,
    Language,
    ViewMode,
    Compact,
    DevMode,
}

pub(crate) const ITEMS: [Item; 11] = [
    Item::Theme,
    Item::AutoUpdate,
    Item::FontSize,
    Item::RenderWhitespace,
    Item::Indent,
    Item::TabSize,
    Item::Eol,
    Item::Language,
    Item::ViewMode,
    Item::Compact,
    Item::DevMode,
];

/// 改行コードの選択肢（設定の defaultEOL）。タグはこの添字。
const EOLS: [(DefaultEol, &str); 3] = [
    (DefaultEol::Auto, "Auto"),
    (DefaultEol::Lf, "LF"),
    (DefaultEol::Crlf, "CRLF"),
];
/// 比較の方式の選択肢（現行の設定画面の順）。タグはこの添字。
const VIEW_MODES: [(ViewMode, &str); 2] = [
    (ViewMode::SideBySide, "Side by Side"),
    (ViewMode::Unified, "Unified"),
];

/// 「デフォルトに戻す…」で戻す範囲と、そのタブの名前。ボタンのタグはこの並びの添字。
pub(crate) const RESET_SCOPES: [(ResetScope, &str); 3] = [
    (ResetScope::General, "一般"),
    (ResetScope::Defaults, "デフォルト"),
    (ResetScope::Developer, "開発者向け"),
];

/// 設定ウィンドウ。最初に開くときに作り、アプリの終了まで持つ。
pub(crate) struct Preferences {
    window: Retained<NSWindow>,
    general: GeneralControls,
    defaults: DefaultControls,
    dev_mode: Option<Retained<NSButton>>,
    /// タブごとの「デフォルトに戻す…」（`RESET_SCOPES` の順。開発者向けタブを出さないビルドは 2 つ）。
    #[cfg_attr(
        not(feature = "e2e-driver"),
        expect(dead_code, reason = "e2e の台本でだけ押す")
    )]
    resets: Vec<Retained<NSButton>>,
}

impl Preferences {
    /// `updater_available` は Sparkle を読み込めたか。読み込めなければ「今すぐ確認」を選べなくし、
    /// 更新機能が使えないことを書く（設計書 12 章）。
    pub(crate) fn new(mtm: MainThreadMarker, updater_available: bool) -> Self {
        let tabs = NSTabViewController::new(mtm);
        tabs.setTabStyle(NSTabViewControllerTabStyle::Toolbar);
        let mut resets = Vec::new();
        let general = GeneralControls::add_tab(mtm, &tabs, updater_available, &mut resets);
        let defaults = DefaultControls::add_tab(mtm, &tabs, &mut resets);
        let dev_mode = SHOWS_DEVELOPER_TAB.then(|| add_developer_tab(mtm, &tabs, &mut resets));
        let window = ffi::preferences_window::new(mtm);
        window.setToolbarStyle(NSWindowToolbarStyle::Preference);
        window.setContentViewController(Some(&tabs));
        window.center();
        Self {
            window,
            general,
            defaults,
            dev_mode,
            resets,
        }
    }

    pub(crate) fn window(&self) -> &NSWindow {
        &self.window
    }

    /// `scope` のタブの項目を既定値に戻すかを、設定ウィンドウのシートで確かめる。戻すを選んだら
    /// `confirmed` を呼ぶ。現行の確認（window.confirm）と同じく、キャンセルでは何も変えない。
    pub(crate) fn confirm_reset(
        &self,
        mtm: MainThreadMarker,
        scope: ResetScope,
        confirmed: impl Fn() + 'static,
    ) {
        let detail = match scope {
            ResetScope::General => "テーマと、新しいバージョンの自動確認を最初の値に戻します。",
            ResetScope::Defaults => {
                "このタブの項目を最初の値に戻し、今の比較にもすぐ反映します。ツールバーの空白無視と折り返しも最初の値に戻ります。"
            }
            ResetScope::Developer => "開発者モードをオフにします。",
        };
        let alert = ffi::appkit::confirmation(
            mtm,
            &format!("「{}」の設定をデフォルトに戻しますか？", tab_title(scope)),
            detail,
            "デフォルトに戻す",
            "キャンセル",
        );
        ffi::appkit::begin_sheet(&alert, &self.window, move |button| {
            if button == 0 {
                confirmed();
            }
        });
    }

    /// 設定の値を部品に写す。
    pub(crate) fn show(&self, settings: &Settings) {
        let general = &self.general;
        general
            .theme
            .selectItemWithTag(chrome::tag_of(&THEMES, &settings.theme));
        set_checked(&general.auto_update, settings.auto_update);
        let options = &settings.options;
        let defaults = &self.defaults;
        defaults
            .font_size
            .selectItemWithTag(isize::from(options.font_size));
        defaults
            .render_whitespace
            .selectItemWithTag(tag_of_value(&RENDER_WHITESPACES, options.render_whitespace));
        defaults
            .indent
            .selectItemWithTag(tag_of_value(&INDENTS, options.insert_spaces));
        defaults
            .tab_size
            .selectItemWithTag(isize::from(options.tab_size));
        defaults
            .eol
            .selectItemWithTag(tag_of_value(&EOLS, settings.default_eol));
        defaults
            .language
            .selectItemWithTag(chrome::tag_of(&LANGUAGES, &settings.default_language));
        defaults
            .view_mode
            .selectItemWithTag(tag_of_value(&VIEW_MODES, options.view_mode));
        set_checked(&defaults.compact, options.compact);
        if let Some(dev_mode) = &self.dev_mode {
            set_checked(dev_mode, settings.dev_mode);
        }
    }
}

#[cfg(feature = "e2e-driver")]
impl Preferences {
    /// 項目の部品（台本用）。開発者向けタブを出さないビルドの devMode は `None`。
    pub(crate) fn control(&self, item: Item) -> Option<&NSControl> {
        let (general, defaults) = (&self.general, &self.defaults);
        let control: &NSControl = match item {
            Item::Theme => &general.theme,
            Item::AutoUpdate => &general.auto_update,
            Item::FontSize => &defaults.font_size,
            Item::RenderWhitespace => &defaults.render_whitespace,
            Item::Indent => &defaults.indent,
            Item::TabSize => &defaults.tab_size,
            Item::Eol => &defaults.eol,
            Item::Language => &defaults.language,
            Item::ViewMode => &defaults.view_mode,
            Item::Compact => &defaults.compact,
            Item::DevMode => self.dev_mode.as_deref()?,
        };
        Some(control)
    }

    /// 「今すぐ確認」を選べるか（台本用）。
    pub(crate) fn can_check_now(&self) -> bool {
        self.general.check_now.isEnabled()
    }

    /// `scope` のタブの「デフォルトに戻す…」（台本用）。
    pub(crate) fn reset_button(&self, scope: ResetScope) -> Option<&NSButton> {
        self.resets
            .iter()
            .find(|button| reset_scope_of(button) == Some(scope))
            .map(|button| &**button)
    }
}

/// 一般タブの部品。
struct GeneralControls {
    theme: Retained<NSPopUpButton>,
    auto_update: Retained<NSButton>,
    /// 「今すぐ確認」。Sparkle を読み込めなかった起動では選べない。
    #[cfg_attr(
        not(feature = "e2e-driver"),
        expect(dead_code, reason = "e2e の台本でだけ選べるかを確かめる")
    )]
    check_now: Retained<NSButton>,
}

impl GeneralControls {
    fn add_tab(
        mtm: MainThreadMarker,
        tabs: &NSTabViewController,
        updater_available: bool,
        resets: &mut Vec<Retained<NSButton>>,
    ) -> Self {
        let theme = popup(
            mtm,
            Item::Theme,
            "テーマ",
            (0..).zip(THEMES.map(chrome::theme_title)),
        );
        let auto_update = checkbox(mtm, Item::AutoUpdate, "新しいバージョンを自動で確認");
        let check_now = push_button(mtm, "今すぐ確認", sel!(checkForUpdates:));
        check_now.setEnabled(updater_available);
        let mut rows = vec![
            Row::Control("テーマ", &theme),
            Row::Note("「システム」を選ぶと、macOS の外観の設定に従います。"),
            Row::Gap,
            Row::Control("アップデート", &auto_update),
            Row::Note("新しいバージョンを定期的に確認し、見つかったら知らせます。"),
            Row::Control("", &check_now),
        ];
        if !updater_available {
            rows.push(Row::Note("この起動では更新機能が使えません。"));
        }
        let reset = reset_button(mtm, ResetScope::General);
        rows.extend([Row::Gap, Row::Control("", &reset)]);
        add_tab(
            mtm,
            tabs,
            tab_title(ResetScope::General),
            "gearshape",
            &form(mtm, &rows),
        );
        resets.push(reset);
        Self {
            theme,
            auto_update,
            check_now,
        }
    }
}

/// デフォルトタブの部品（設定の defaultOptions・defaultLanguage・defaultEOL）。
struct DefaultControls {
    font_size: Retained<NSPopUpButton>,
    render_whitespace: Retained<NSPopUpButton>,
    indent: Retained<NSPopUpButton>,
    tab_size: Retained<NSPopUpButton>,
    eol: Retained<NSPopUpButton>,
    language: Retained<NSPopUpButton>,
    view_mode: Retained<NSPopUpButton>,
    compact: Retained<NSButton>,
}

impl DefaultControls {
    fn add_tab(
        mtm: MainThreadMarker,
        tabs: &NSTabViewController,
        resets: &mut Vec<Retained<NSButton>>,
    ) -> Self {
        let font_size = popup(
            mtm,
            Item::FontSize,
            "文字の大きさ",
            (FONT_SIZE_MIN..=FONT_SIZE_MAX)
                .step_by(usize::from(FONT_SIZE_STEP))
                .map(|size| (isize::from(size), size.to_string())),
        );
        let render_whitespace = popup(
            mtm,
            Item::RenderWhitespace,
            "空白文字の表示",
            (0..).zip(RENDER_WHITESPACES.map(|(_, title)| title)),
        );
        chrome::explain_render_whitespace(&render_whitespace);
        let indent = popup(
            mtm,
            Item::Indent,
            "インデント",
            (0..).zip(INDENTS.map(|(_, title)| title)),
        );
        let tab_size = popup(
            mtm,
            Item::TabSize,
            "インデントの幅",
            TAB_SIZES.map(|size| (isize::from(size), size.to_string())),
        );
        let eol = popup(
            mtm,
            Item::Eol,
            "改行コード",
            (0..).zip(EOLS.map(|(_, title)| title)),
        );
        let language = popup(
            mtm,
            Item::Language,
            "言語",
            (0..).zip(
                LANGUAGES.map(|language| language.map_or("Plain Text", Language::display_name)),
            ),
        );
        let view_mode = popup(
            mtm,
            Item::ViewMode,
            "比較の方式",
            (0..).zip(VIEW_MODES.map(|(_, title)| title)),
        );
        let compact = checkbox(mtm, Item::Compact, "Compact で表示する");
        let reset = reset_button(mtm, ResetScope::Defaults);
        let rows = [
            Row::Note("新しく比較を始めるときの設定です。変えると、今の比較にもすぐ反映します。"),
            Row::Gap,
            Row::Control("文字の大きさ", &font_size),
            Row::Control("空白文字の表示", &render_whitespace),
            Row::Control("インデント", &indent),
            Row::Note("Tab キーで入れる文字です。"),
            Row::Control("インデントの幅", &tab_size),
            Row::Control("改行コード", &eol),
            Row::Note(
                "コピーするときの改行コードです。Auto は、貼り付けた文字列に多い方の改行コードにします。",
            ),
            Row::Control("言語", &language),
            Row::Note("シンタックスハイライトに使う言語です。"),
            Row::Gap,
            Row::Control("比較の方式", &view_mode),
            Row::Control("", &compact),
            Row::Note("行の背景色を消し、変わった文字だけを強調します。"),
            Row::Gap,
            Row::Control("", &reset),
        ];
        add_tab(
            mtm,
            tabs,
            tab_title(ResetScope::Defaults),
            "slider.horizontal.3",
            &form(mtm, &rows),
        );
        resets.push(reset);
        Self {
            font_size,
            render_whitespace,
            indent,
            tab_size,
            eol,
            language,
            view_mode,
            compact,
        }
    }
}

/// 開発者向けタブ（設定の devMode）。
fn add_developer_tab(
    mtm: MainThreadMarker,
    tabs: &NSTabViewController,
    resets: &mut Vec<Retained<NSButton>>,
) -> Retained<NSButton> {
    let dev_mode = checkbox(mtm, Item::DevMode, "開発者モードを有効にする");
    let reset = reset_button(mtm, ResetScope::Developer);
    let rows = [
        Row::Control("開発者モード", &dev_mode),
        Row::Note("設定ファイルの devMode を切り替えます。開発中のビルドだけに出す項目です。"),
        Row::Gap,
        Row::Control("", &reset),
    ];
    add_tab(
        mtm,
        tabs,
        tab_title(ResetScope::Developer),
        "hammer",
        &form(mtm, &rows),
    );
    resets.push(reset);
    dev_mode
}

/// タブの名前。
fn tab_title(scope: ResetScope) -> &'static str {
    RESET_SCOPES
        .iter()
        .find_map(|&(each, title)| (each == scope).then_some(title))
        .unwrap_or_default()
}

/// 「デフォルトに戻す…」のボタンのタグから、戻す範囲を読む。
pub(crate) fn reset_scope_of(sender: &AnyObject) -> Option<ResetScope> {
    let tag = sender.downcast_ref::<NSControl>()?.tag();
    chrome::item_at(&RESET_SCOPES, tag).map(|(scope, _)| scope)
}

/// 押すと、確かめてから `scope` のタブの項目を既定値に戻すボタン。確認のシートを出すので、名前に
/// 「…」を付ける（macOS の作法）。
fn reset_button(mtm: MainThreadMarker, scope: ResetScope) -> Retained<NSButton> {
    let button = push_button(mtm, "デフォルトに戻す…", sel!(resetPreferences:));
    button.setTag(tag_of_value(&RESET_SCOPES, scope));
    button
}

/// 送り主の部品から、変えた項目と値を読む。設定ウィンドウの部品でなければ `None`。
pub(crate) fn change_of(sender: &AnyObject) -> Option<Change> {
    let control = sender.downcast_ref::<NSControl>()?;
    let item = chrome::item_at(&ITEMS, control.tag())?;
    // NSPopUpButton は NSButton の子クラスなので、項目ごとにどちらとして読むかを決める。
    let chosen = || {
        sender
            .downcast_ref::<NSPopUpButton>()
            .map(NSPopUpButton::selectedTag)
    };
    let checked = || {
        sender
            .downcast_ref::<NSButton>()
            .map(|button| button.state() == NSControlStateValueOn)
    };
    let value_at = |tag: isize| usize::try_from(tag).ok();
    let change = match item {
        Item::Theme => Change::Theme(chrome::item_at(&THEMES, chosen()?)?),
        Item::AutoUpdate => Change::AutoUpdate(checked()?),
        Item::FontSize => Change::FontSize(u8::try_from(chosen()?).ok()?),
        Item::RenderWhitespace => {
            Change::RenderWhitespace(RENDER_WHITESPACES.get(value_at(chosen()?)?)?.0)
        }
        Item::Indent => Change::InsertSpaces(INDENTS.get(value_at(chosen()?)?)?.0),
        Item::TabSize => Change::TabSize(u8::try_from(chosen()?).ok()?),
        Item::Eol => Change::Eol(EOLS.get(value_at(chosen()?)?)?.0),
        Item::Language => Change::Language(chrome::item_at(&LANGUAGES, chosen()?)?),
        Item::ViewMode => Change::ViewMode(VIEW_MODES.get(value_at(chosen()?)?)?.0),
        Item::Compact => Change::Compact(checked()?),
        Item::DevMode => Change::DevMode(checked()?),
    };
    Some(change)
}

fn set_checked(button: &NSButton, on: bool) {
    button.setState(if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

/// フォームの行。
enum Row<'a> {
    /// 見出しと部品。見出しが空なら、見出しの欄を空けて部品だけを置く。
    Control(&'a str, &'a NSView),
    /// 直前の部品の説明（小さい灰色の文字）。
    Note(&'a str),
    /// 次の行の上に余白を足し、項目のまとまりを分ける。
    Gap,
}

/// 見出しを右に寄せた 2 列のフォーム（macOS の設定ウィンドウの形）を、余白を付けたビューに入れる。
fn form(mtm: MainThreadMarker, rows: &[Row<'_>]) -> Retained<NSView> {
    let grid = NSGridView::new(mtm);
    grid.setRowSpacing(8.0);
    grid.setColumnSpacing(8.0);
    let mut gap = false;
    for row in rows {
        let (title, view): (Retained<NSView>, Retained<NSView>) = match *row {
            Row::Control(title, control) => {
                let title = if title.is_empty() {
                    NSGridCell::emptyContentView(mtm)
                } else {
                    Retained::into_super(Retained::into_super(label(mtm, &format!("{title}:"))))
                };
                (title, control.retain())
            }
            Row::Note(text) => (
                NSGridCell::emptyContentView(mtm),
                Retained::into_super(Retained::into_super(note(mtm, text))),
            ),
            Row::Gap => {
                gap = true;
                continue;
            }
        };
        let grid_row = grid.addRowWithViews(&NSArray::from_slice(&[&*title, &*view]));
        grid_row.setRowAlignment(NSGridRowAlignment::FirstBaseline);
        if std::mem::take(&mut gap) {
            grid_row.setTopPadding(GROUP_GAP);
        }
    }
    grid.columnAtIndex(0)
        .setXPlacement(NSGridCellPlacement::Trailing);
    let size = grid.fittingSize();
    grid.setFrame(NSRect::new(NSPoint::new(MARGIN, MARGIN), size));
    let view = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(
            NSPoint::ZERO,
            NSSize::new(
                MARGIN.mul_add(2.0, size.width),
                MARGIN.mul_add(2.0, size.height),
            ),
        ),
    );
    view.addSubview(&grid);
    view
}

/// タブを足す。ウィンドウのタイトルは、選んだタブの名前になる（子のタイトルを親に伝える既定の動き）。
fn add_tab(
    mtm: MainThreadMarker,
    tabs: &NSTabViewController,
    title: &str,
    symbol: &str,
    view: &NSView,
) {
    let title = NSString::from_str(title);
    let controller = NSViewController::new(mtm);
    controller.setView(view);
    controller.setTitle(Some(&title));
    // タブを切り替えたときに、ウィンドウをこの大きさに合わせる。
    controller.setPreferredContentSize(view.frame().size);
    let item = NSTabViewItem::tabViewItemWithViewController(&controller);
    item.setLabel(&title);
    item.setImage(
        NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(symbol),
            Some(&title),
        )
        .as_deref(),
    );
    tabs.addTabViewItem(&item);
}

fn label(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    NSTextField::labelWithString(&NSString::from_str(text), mtm)
}

fn note(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let field = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    field.setTextColor(Some(&NSColor::secondaryLabelColor()));
    field.setPreferredMaxLayoutWidth(NOTE_WIDTH);
    field
}

/// 選ぶと `changePreference:` を送るポップアップ。`choices` は（項目のタグ, 名前）。
fn popup(
    mtm: MainThreadMarker,
    item: Item,
    title: &str,
    choices: impl IntoIterator<Item = (isize, impl AsRef<str>)>,
) -> Retained<NSPopUpButton> {
    let popup =
        NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
    for (tag, name) in choices {
        popup.addItemWithTitle(&NSString::from_str(name.as_ref()));
        if let Some(menu_item) = popup.lastItem() {
            menu_item.setTag(tag);
        }
    }
    configure(&popup, item, title);
    popup
}

/// 切り替えると `changePreference:` を送るチェックボックス。
fn checkbox(mtm: MainThreadMarker, item: Item, title: &str) -> Retained<NSButton> {
    let button = NSButton::initWithFrame(NSButton::alloc(mtm), NSRect::ZERO);
    button.setButtonType(NSButtonType::Switch);
    button.setTitle(&NSString::from_str(title));
    configure(&button, item, title);
    button
}

/// 押すと `action` を送るボタン。
fn push_button(mtm: MainThreadMarker, title: &str, action: Sel) -> Retained<NSButton> {
    let button = NSButton::initWithFrame(NSButton::alloc(mtm), NSRect::ZERO);
    button.setBezelStyle(NSBezelStyle::Push);
    button.setTitle(&NSString::from_str(title));
    ffi::controls::send_to_responder_chain(&button, action);
    button.sizeToFit();
    button
}

/// 部品のタグとアクションと、画面読み上げの名前（見出しと同じ）を付ける。
fn configure(control: &NSControl, item: Item, title: &str) {
    control.setTag(chrome::tag_of(&ITEMS, &item));
    control.setAccessibilityLabel(Some(&NSString::from_str(title)));
    ffi::controls::send_to_responder_chain(control, sel!(changePreference:));
    control.sizeToFit();
}
