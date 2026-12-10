//! ヘルプ > キーボードショートカット一覧（設計書 9 章）。
//!
//! 一覧はメインメニューのキーから組み立てる。キーをメニューと一覧の 2 か所に書くと、片方だけを
//! 直して食い違うため。

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSColor, NSDownArrowFunctionKey, NSEventModifierFlags, NSF1FunctionKey,
    NSF35FunctionKey, NSFont, NSLeftArrowFunctionKey, NSMenu, NSMutableParagraphStyle, NSPanel,
    NSRightArrowFunctionKey, NSTextView, NSUpArrowFunctionKey,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSAttributedString, NSMutableAttributedString, NSSize, NSString,
};

use crate::ffi;

/// AppKit が編集メニューに足す項目のアクション（音声入力を開始・絵文字と記号）。
const SYSTEM_ACTIONS: [&[u8]; 2] = [b"startDictation:", b"orderFrontCharacterPalette:"];

/// 項目の名前の後のタブで止める位置（pt）。いちばん長い名前（「検索 > 選択部分を検索に使用」）より広い。
const KEY_COLUMN: f64 = 260.0;

/// 一覧の 1 行。
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    /// メニューの中の名前。サブメニューの項目は「検索 > 次を検索」。
    title: String,
    /// キー。同じ項目に複数のキーがあれば、メニューの並びの順に並べる。
    keys: Vec<String>,
}

/// メインメニューの 1 つのメニュー（見出し）と、その中のキーのある項目。
#[derive(Debug)]
struct Section {
    title: String,
    entries: Vec<Entry>,
}

/// 一覧のパネル。最初に開いたときに作り、閉じても持ち続ける。
struct ShortcutsPanel {
    panel: Retained<NSPanel>,
    view: Retained<NSTextView>,
}

thread_local! {
    static PANEL: OnceCell<Option<ShortcutsPanel>> = const { OnceCell::new() };
}

/// 一覧のパネルを開く。中身は開くたびにメインメニューから作り直す。
pub(crate) fn show(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let Some(main) = app.mainMenu() else {
        return;
    };
    let services = app.servicesMenu();
    let text = render(&collect(&main, services.as_deref()));
    PANEL.with(|cell| {
        let Some(shortcuts) = cell.get_or_init(|| ShortcutsPanel::new(mtm)).as_ref() else {
            crate::diag::log!("キーボードショートカット一覧のパネルを作れなかった");
            return;
        };
        ffi::appkit::set_attributed_text(&shortcuts.view, &text);
        shortcuts.panel.makeKeyAndOrderFront(None);
    });
}

impl ShortcutsPanel {
    fn new(mtm: MainThreadMarker) -> Option<Self> {
        let panel = ffi::appkit::new_titled_panel(mtm, NSSize::new(460.0, 560.0));
        panel.setTitle(&NSString::from_str("キーボードショートカット"));
        panel.setContentMinSize(NSSize::new(320.0, 240.0));
        let scroll = NSTextView::scrollableTextView(mtm);
        let view = scroll.documentView()?.downcast::<NSTextView>().ok()?;
        // 読むだけの一覧。選んでコピーはできる。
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
}

/// メインメニューの各メニューの、キーのある項目。サービスのメニューは、ほかのアプリが足す項目なので除く。
fn collect(main: &NSMenu, services: Option<&NSMenu>) -> Vec<Section> {
    main.itemArray()
        .iter()
        .filter_map(|top| {
            let menu = top.submenu()?;
            let mut entries = Vec::new();
            collect_items(&menu, "", services, &mut entries);
            (!entries.is_empty()).then(|| Section {
                title: menu.title().to_string(),
                entries,
            })
        })
        .collect()
}

fn collect_items(menu: &NSMenu, prefix: &str, services: Option<&NSMenu>, entries: &mut Vec<Entry>) {
    for item in menu.itemArray() {
        let title = format!("{prefix}{}", item.title());
        if let Some(submenu) = item.submenu() {
            if !services.is_some_and(|services| std::ptr::eq(services, &raw const *submenu)) {
                collect_items(&submenu, &format!("{title} > "), services, entries);
            }
            continue;
        }
        // AppKit が編集メニューに足す音声入力と絵文字の項目は載せない。キーの表示を、利用者の
        // キーボードの設定（地球儀キーの割り当て・音声入力のキー）に合わせて AppKit が決めるため。
        if item
            .action()
            .is_some_and(|action| SYSTEM_ACTIONS.contains(&action.name().to_bytes()))
        {
            continue;
        }
        let key = item.keyEquivalent().to_string();
        // メニューに出さない項目は、ファンクションキーと矢印キーだけを載せる。これらは F7 のように
        // fn が要るキーの代わり（⌥⌘↓）で、利用者に知らせたい。⇧ なしの ⌘= のような同じキーの受け口は、
        // キーボードの配列によって AppKit が別のキーに置き換えるので載せない。
        if item.isHidden() && !key.chars().next().is_some_and(is_function_key) {
            continue;
        }
        let Some(label) = key_label(&key, item.keyEquivalentModifierMask()) else {
            continue;
        };
        match entries.last_mut() {
            Some(last) if last.title == title => last.keys.push(label),
            _ => entries.push(Entry {
                title,
                keys: vec![label],
            }),
        }
    }
}

/// AppKit の私用領域の文字（ファンクションキーと矢印キー）か。
fn is_function_key(character: char) -> bool {
    (0xF700..=0xF8FF).contains(&u32::from(character))
}

/// メニューのキー（`keyEquivalent` と修飾キー）を、メニューの表示と同じ記号の並びにする。キーのない
/// 項目は `None`。修飾キーは macOS の表示と同じ 🌐⌃⌥⇧⌘ の順にする。
///
/// 🌐 は fn（地球儀）キー。AppKit はフルスクリーンや絵文字の項目のキーを、OS の版によって 🌐F・🌐E に
/// 置き換える。ファンクションキーと矢印キーの項目の Function の印は、キーの名前に含まれるので出さない。
pub(crate) fn key_label(key: &str, modifiers: NSEventModifierFlags) -> Option<String> {
    let character = key.chars().next()?;
    // 大文字の英字は Shift 付きのキーとして扱われる（AppKit の約束）。
    let shift = modifiers.contains(NSEventModifierFlags::Shift) || character.is_ascii_uppercase();
    let globe = modifiers.contains(NSEventModifierFlags::Function) && !is_function_key(character);
    let mut label = String::new();
    for (on, symbol) in [
        (globe, '🌐'),
        (modifiers.contains(NSEventModifierFlags::Control), '⌃'),
        (modifiers.contains(NSEventModifierFlags::Option), '⌥'),
        (shift, '⇧'),
        (modifiers.contains(NSEventModifierFlags::Command), '⌘'),
    ] {
        if on {
            label.push(symbol);
        }
    }
    label.push_str(&key_name(character));
    Some(label)
}

/// キーの文字の表示。ファンクションキーと矢印キーは名前と矢印に、スペースは名前に、英字は大文字にする。
fn key_name(character: char) -> String {
    const ARROWS: [(u32, &str); 4] = [
        (NSUpArrowFunctionKey, "↑"),
        (NSDownArrowFunctionKey, "↓"),
        (NSLeftArrowFunctionKey, "←"),
        (NSRightArrowFunctionKey, "→"),
    ];
    let code = u32::from(character);
    if character == ' ' {
        "Space".to_owned()
    } else if let Some((_, arrow)) = ARROWS.iter().find(|(key, _)| *key == code) {
        (*arrow).to_owned()
    } else if (NSF1FunctionKey..=NSF35FunctionKey).contains(&code) {
        format!("F{}", code - NSF1FunctionKey + 1)
    } else {
        character.to_uppercase().collect()
    }
}

/// 一覧の文字列。メニューごとに太字の見出しを置き、項目の名前とキーをタブで区切る。
fn render(sections: &[Section]) -> Retained<NSAttributedString> {
    let size = NSFont::systemFontSize();
    let color = NSColor::labelColor();
    let heading = ffi::appkit::font_attributes(&NSFont::boldSystemFontOfSize(size), &color);
    let paragraph = NSMutableParagraphStyle::new();
    // キーの列を、項目の名前の長さによらず同じ位置にそろえる。
    paragraph.setTabStops(Some(&NSArray::new()));
    paragraph.setDefaultTabInterval(KEY_COLUMN);
    let row = ffi::appkit::text_attributes(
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
    for (index, section) in sections.iter().enumerate() {
        let gap = if index == 0 { "" } else { "\n" };
        push(&format!("{gap}{}\n", section.title), &heading);
        for entry in &section.entries {
            push(
                &format!("{}\t{}\n", entry.title, entry.keys.join(" / ")),
                &row,
            );
        }
    }
    text.into_super()
}

/// 開いている一覧の文字列。開いていなければ `None`。
#[cfg(feature = "e2e-driver")]
pub(crate) fn shown_text() -> Option<String> {
    PANEL.with(|cell| {
        cell.get()
            .and_then(Option::as_ref)
            .filter(|shortcuts| shortcuts.panel.isVisible())
            .map(|shortcuts| shortcuts.view.string().to_string())
    })
}

/// 開いている一覧を閉じる。
#[cfg(feature = "e2e-driver")]
pub(crate) fn close() {
    PANEL.with(|cell| {
        if let Some(shortcuts) = cell.get().and_then(Option::as_ref) {
            shortcuts.panel.close();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(key: &str, modifiers: NSEventModifierFlags) -> Option<String> {
        key_label(key, modifiers)
    }

    fn private(code: u32) -> String {
        char::from_u32(code).map_or_else(String::new, String::from)
    }

    #[test]
    fn modifiers_are_shown_in_the_macos_order() {
        let command = NSEventModifierFlags::Command;
        let option = NSEventModifierFlags::Option;
        let control = NSEventModifierFlags::Control;
        assert_eq!(label("v", control | command).as_deref(), Some("⌃⌘V"));
        assert_eq!(label("1", option | command).as_deref(), Some("⌥⌘1"));
        assert_eq!(label("h", option | command).as_deref(), Some("⌥⌘H"));
        assert_eq!(label("+", command).as_deref(), Some("⌘+"));
    }

    #[test]
    fn an_uppercase_letter_means_shift() {
        let command = NSEventModifierFlags::Command;
        assert_eq!(label("Z", command).as_deref(), Some("⇧⌘Z"));
        assert_eq!(label("K", command).as_deref(), Some("⇧⌘K"));
        assert_eq!(label("z", command).as_deref(), Some("⌘Z"));
    }

    #[test]
    fn function_and_arrow_keys_get_their_names() {
        let none = NSEventModifierFlags::empty();
        let shift = NSEventModifierFlags::Shift;
        let option_command = NSEventModifierFlags::Option | NSEventModifierFlags::Command;
        let f7 = private(NSF1FunctionKey + 6);
        assert_eq!(label(&f7, none).as_deref(), Some("F7"));
        assert_eq!(label(&f7, shift).as_deref(), Some("⇧F7"));
        assert_eq!(
            label(&private(NSDownArrowFunctionKey), option_command).as_deref(),
            Some("⌥⌘↓")
        );
        assert_eq!(
            label(&private(NSUpArrowFunctionKey), option_command).as_deref(),
            Some("⌥⌘↑")
        );
        assert!(is_function_key('\u{F726}'));
        assert!(!is_function_key('='));
    }

    #[test]
    fn the_globe_key_and_space_are_named() {
        let function = NSEventModifierFlags::Function;
        let control_command = NSEventModifierFlags::Control | NSEventModifierFlags::Command;
        assert_eq!(label("f", function).as_deref(), Some("🌐F"));
        assert_eq!(label(" ", control_command).as_deref(), Some("⌃⌘Space"));
        // ファンクションキーの項目に Function の印があっても、🌐 は付けない。
        let f7 = private(NSF1FunctionKey + 6);
        assert_eq!(label(&f7, function).as_deref(), Some("F7"));
    }

    #[test]
    fn an_item_without_a_key_has_no_label() {
        assert_eq!(label("", NSEventModifierFlags::Command), None);
    }
}
