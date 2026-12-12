//! 部品の読み上げの名前と、キーボードで移る順を確かめる道具（設定・リセット・案内・status の台本が使う）。
//!
//! 手動確認（VoiceOver・キーボードだけの操作）の前に、機械で見つけられる漏れを見つけるため。VoiceOver が
//! 実際に読むか、Tab で実際に届くかは、システムの設定（キーボードナビゲーション）にも左右されるので、手動
//! 確認は残る（manual-checks.md）。

use objc2::Message as _;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, NSObjectProtocol as _};
use objc2_app_kit::{
    NSAccessibility as _, NSButton, NSControl, NSPopUpButton, NSTextField, NSView, NSWindow,
};

/// 利用者が操作する部品。表示されていて有効な `NSControl` のうち、文字の見出しや説明（編集できない
/// `NSTextField`）とスクロールバーでないもの。スクロールバーはキーボードの移動の先にならず、キーボードでは
/// 中身のビューのキー（矢印や Page Down）でスクロールする。
pub(super) fn controls(root: &NSView) -> Vec<Retained<NSControl>> {
    let mut found = Vec::new();
    collect(root, &mut found);
    found
}

fn collect(view: &NSView, found: &mut Vec<Retained<NSControl>>) {
    if view.isHiddenOrHasHiddenAncestor() {
        return;
    }
    if let Some(control) = view.downcast_ref::<NSControl>()
        && control.isEnabled()
        && !is_static_label(control)
        && !is_scroller(control)
    {
        found.push(control.retain());
    }
    for subview in &view.subviews() {
        collect(&subview, found);
    }
}

fn is_static_label(control: &NSControl) -> bool {
    control
        .downcast_ref::<NSTextField>()
        .is_some_and(|field| !field.isEditable())
}

/// VoiceOver が部品の名前として読む文字。読み上げの名前（accessibilityLabel）がなければ、ボタンの題を読む。
/// ポップアップの題は選んでいる項目なので、名前には数えない。
pub(super) fn spoken_name(control: &NSControl) -> Option<String> {
    let label = control
        .accessibilityLabel()
        .map(|label| label.to_string())
        .filter(|label| !label.is_empty());
    label.or_else(|| {
        let button = control.downcast_ref::<NSButton>()?;
        if button.downcast_ref::<NSPopUpButton>().is_some() {
            return None;
        }
        Some(button.title().to_string()).filter(|title| !title.is_empty())
    })
}

/// 部品を、読み上げの名前か、なければ型の名前で示す（失敗の理由に書く）。
pub(super) fn describe(control: &NSControl) -> String {
    spoken_name(control)
        .unwrap_or_else(|| format!("名前のない {}", control.class().name().to_string_lossy()))
}

/// `start` から `nextKeyView` をたどって一周する間に通ったビュー。`nextKeyView` の輪は、キーボードの
/// 移動（Tab と ⇧Tab）がたどる順で、システムの設定で飛ばす部品も含む。
pub(super) fn key_view_loop(start: &NSView) -> Vec<Retained<NSView>> {
    /// 輪が閉じないまま続いたときに止める数。部品の数より十分大きい。
    const LIMIT: usize = 1_000;
    let mut visited: Vec<Retained<NSView>> = vec![start.retain()];
    let mut current = start.retain();
    while visited.len() < LIMIT {
        let Some(next) = crate::ffi::controls::next_key_view(&current) else {
            break;
        };
        if visited.contains(&next) {
            break;
        }
        visited.push(next.clone());
        current = next;
    }
    visited
}

/// `root` の下の部品が、どれも読み上げの名前を持ち、`start` からの `nextKeyView` の輪に入っているか。
pub(super) fn expect_accessible(root: &NSView, start: &NSView, what: &str) -> Result<(), String> {
    let controls = expect_named(root, what)?;
    let key_loop = key_view_loop(start);
    let unreachable: Vec<String> = controls
        .iter()
        .filter(|control| {
            let view: &NSView = control;
            !key_loop.iter().any(|visited| **visited == *view)
        })
        .map(|control| describe(control))
        .collect();
    if unreachable.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{what}に、キーボードで移る順（nextKeyView）に入っていない部品がある: {unreachable:?}"
        ))
    }
}

/// `root` の下に操作する部品があり、どれも読み上げの名前を持つか。部品を返す。
fn expect_named(root: &NSView, what: &str) -> Result<Vec<Retained<NSControl>>, String> {
    let controls = controls(root);
    if controls.is_empty() {
        return Err(format!("{what}に操作する部品がない"));
    }
    let unnamed: Vec<String> = controls
        .iter()
        .filter(|control| spoken_name(control).is_none())
        .map(|control| describe(control))
        .collect();
    if unnamed.is_empty() {
        Ok(controls)
    } else {
        Err(format!(
            "{what}に読み上げの名前のない部品がある: {unnamed:?}"
        ))
    }
}

/// スクロールバーか。`NSScroller` は objc2-app-kit の機能として有効にしていないので、クラスを名前で引く。
fn is_scroller(control: &NSControl) -> bool {
    AnyClass::get(c"NSScroller").is_some_and(|class| control.isKindOfClass(class))
}

/// `window` の部品が、どれも読み上げの名前を持ち、キーボードで移る順に入っているか。順は、ウィンドウが
/// 最初にキー入力を渡す部品（なければ最初の部品）から一周してたどる。
///
/// 順を自動で組み立てるウィンドウ（`autorecalculatesKeyViewLoop`。`NSAlert` のシートなど）は、Tab を押す
/// たびに AppKit が画面上の位置の順で組み立て、`nextKeyView` をつながないので、名前だけを見る。表示されて
/// いて有効な部品は、その順に入る。
pub(super) fn expect_window_accessible(window: &NSWindow, what: &str) -> Result<(), String> {
    let content = window
        .contentView()
        .ok_or_else(|| format!("{what}に中身がない"))?;
    if window.autorecalculatesKeyViewLoop() {
        return expect_named(&content, what).map(drop);
    }
    let start = window
        .initialFirstResponder()
        .or_else(|| {
            controls(&content)
                .first()
                .map(|control| Retained::into_super(control.clone()))
        })
        .ok_or_else(|| format!("{what}に操作する部品がない"))?;
    expect_accessible(&content, &start, what)
}
