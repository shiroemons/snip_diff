//! メインウィンドウ（入力 2 枚と差分ビュー）の組み立てと、各部の持ち主（設計書 4・6・9 章）。

use std::cell::{Cell, RefCell};
use std::io;
use std::mem::DropGuard;
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread as _, MainThreadOnly as _, Message as _};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBorderType, NSLayoutManager, NSPasteboard, NSScrollView,
    NSSplitView, NSSplitViewDividerStyle, NSTextContainer, NSTextStorage, NSView, NSWindow,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRange, NSRect, NSSize, NSString};
use snipdiff_core::compute::{SideBySideDiff, StageTimings};
use snipdiff_core::engine::{Delivery, Engine, Generation};
use snipdiff_core::highlight::{
    EditWindow, HighlightRequest, HighlightResult, Language, PaneStyles,
};
use snipdiff_core::session::{Command, Defaults, Effect, Session};
use snipdiff_core::text::{self, Eol};
use snipdiff_core::view::{Side, diff_pane};

use crate::colors::Palette;
use crate::compute::{self, DiffInput};
use crate::diff_view::{self, Geometry, PaneRender};
use crate::ffi;
use crate::ffi::diff_layout::{DiffLayoutIvars, DiffLayoutManager};
use crate::ffi::input_delegate::{InputDelegate, InputIvars};
use crate::ffi::line_layout::InputLayoutDelegate;
use crate::ffi::notify::BoundsObserver;
use crate::ffi::text_view::{EdgeGaps, SnipTextView};
use crate::highlight::{HighlightWorker, Painter, StyleColors};
use crate::input;
use crate::text_style::{self, TextStyle};

/// 差分パネルの初期の高さ（現行の `usePanelResize` と同じ）。
const DIFF_PANEL_HEIGHT: f64 = 350.0;

thread_local! {
    /// メインスレッドのウィンドウ。ワーカーの結果（メインキューで届く）とスクロールの通知（ブロック）は、
    /// Send でない `WindowController` を持てないので、ここから引く。
    static CURRENT: RefCell<Weak<WindowController>> = const { RefCell::new(Weak::new()) };
}

/// メインスレッドのウィンドウがあれば `action` を呼ぶ。
pub(crate) fn with_current(action: impl FnOnce(&WindowController)) {
    // 借用はここで手放してから呼ぶ（呼んだ先で AppKit が再入しても、借用が残らないように）。
    if let Some(controller) = CURRENT.with_borrow(Weak::upgrade) {
        action(&controller);
    }
}

/// テキストビュー 1 枚と、それを支える TextKit 1 の部品。
///
/// `initWithFrame:textContainer:` で作ったテキストビューは `NSTextStorage` を持たないので、
/// ここで持ち続ける（レイアウトマネージャーとコンテナは storage の側が持つ）。
#[derive(Debug)]
pub(crate) struct TextPane {
    pub(crate) scroll: Retained<NSScrollView>,
    pub(crate) view: Retained<SnipTextView>,
    pub(crate) storage: Retained<NSTextStorage>,
    layout: Retained<NSLayoutManager>,
    container: Retained<NSTextContainer>,
    /// ハイライトの色。レイアウトマネージャーのデリゲートが描く直前に引く。
    painter: Rc<Painter>,
}

impl TextPane {
    fn new(
        mtm: MainThreadMarker,
        style: &TextStyle,
        editable: bool,
        layout: &NSLayoutManager,
        painter: Rc<Painter>,
    ) -> Self {
        let storage = NSTextStorage::new();
        // 入力ペインは表示範囲だけをレイアウトする（非連続レイアウト）。2 万行で全文の
        // レイアウトを待たないため。
        // 差分ペインは先頭から順にレイアウトする。非連続レイアウトでは、まだレイアウトして
        // いない行の位置と文書の高さが推定値になり、すき間の多い差分では推定が数千 pt
        // ずれて、スクロール同期で左右の行がそろわない。連続レイアウトにしても、2 万行の
        // 末尾を表示したまま先頭近くを打鍵したときの遅れは変わらなかった。
        layout.setAllowsNonContiguousLayout(editable);
        storage.addLayoutManager(layout);
        let container = NSTextContainer::initWithSize(
            NSTextContainer::alloc(),
            NSSize::new(f64::MAX, f64::MAX),
        );
        // 折り返さない（現行の wordWrap の既定は off）。
        container.setWidthTracksTextView(false);
        layout.addTextContainer(&container);

        let view = SnipTextView::new(mtm, NSRect::ZERO, &container);
        configure_text_view(&view, style, editable);

        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::ZERO);
        scroll.setHasVerticalScroller(true);
        scroll.setHasHorizontalScroller(true);
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setDocumentView(Some(&view));
        Self {
            scroll,
            view,
            storage,
            layout: layout.retain(),
            container,
            painter,
        }
    }

    /// 表示範囲に掛かる文字の範囲。まだレイアウトしていない所は、レイアウトせずに除く。
    fn visible_chars(&self) -> Range<usize> {
        let origin = self.view.textContainerOrigin();
        let visible = self.view.visibleRect();
        let rect = NSRect::new(
            NSPoint::new(visible.origin.x - origin.x, visible.origin.y - origin.y),
            visible.size,
        );
        let glyphs = self
            .layout
            .glyphRangeForBoundingRectWithoutAdditionalLayout_inTextContainer(
                rect,
                &self.container,
            );
        let chars = ffi::diff_layout::char_range_for_glyphs(&self.layout, glyphs);
        chars.location..chars.end()
    }

    /// ハイライトの色を差し替える。表示範囲の色が変わったときだけ描き直す。
    fn repaint(&self, styles: Option<PaneStyles>) {
        let same = match (self.painter.styles(), &styles) {
            (None, None) => true,
            (Some(old), Some(new)) => old.same_in(new, self.visible_chars()),
            _ => false,
        };
        self.painter.replace(styles);
        if !same {
            self.view.setNeedsDisplayInRect(self.view.visibleRect());
        }
    }
}

fn configure_text_view(view: &SnipTextView, style: &TextStyle, editable: bool) {
    // 書式なしにする。ほかのアプリから書式付きの文字列を貼ると、固定した行の高さと
    // 外観に追従する色が壊れるため（設計書 6 章の 1）。
    view.setRichText(false);
    view.setImportsGraphics(false);
    view.setEditable(editable);
    view.setSelectable(true);
    view.setAllowsUndo(editable);
    view.setUsesFindBar(true);
    view.setIncrementalSearchingEnabled(true);
    // 差分を取る文字列を書き換えないよう、入力の自動修正をすべて止める。
    view.setAutomaticQuoteSubstitutionEnabled(false);
    view.setAutomaticDashSubstitutionEnabled(false);
    view.setAutomaticTextReplacementEnabled(false);
    view.setAutomaticSpellingCorrectionEnabled(false);
    view.setContinuousSpellCheckingEnabled(false);
    view.setGrammarCheckingEnabled(false);
    view.setAutomaticLinkDetectionEnabled(false);
    view.setAutomaticDataDetectionEnabled(false);
    // 残る文章チェック（書かれた言語の判定）も止める。使い道がないのに編集のたびに裏で文字を調べ、
    // 結果の印（NSOrthography・NSTextChecked）を一時属性として付ける。
    view.setEnabledTextCheckingTypes(0);
    view.setSmartInsertDeleteEnabled(false);
    // 横にスクロールさせる（Apple の Text System の「横にスクロールするテキストビュー」の設定）。
    view.setHorizontallyResizable(true);
    view.setVerticallyResizable(true);
    view.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
    view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    view.setFont(Some(&style.font));
    view.setDefaultParagraphStyle(Some(&style.paragraph));
    ffi::appkit::set_typing_attributes(view, &style.attributes);
}

/// 入力ペイン 1 枚。
#[derive(Debug)]
pub(crate) struct InputPane {
    pub(crate) pane: TextPane,
    /// AppKit のデリゲートは弱参照なので、ここで持つ（テキストとレイアウトのデリゲート）。
    _delegate: Retained<InputDelegate>,
    _layout_delegate: Retained<InputLayoutDelegate>,
    /// スクロールの通知の受け取り（表示範囲が変わったらハイライトを送り直す）。
    _scroll_observer: BoundsObserver,
}

impl InputPane {
    fn new(
        mtm: MainThreadMarker,
        style: &TextStyle,
        side: Side,
        controller: Weak<WindowController>,
        colors: &Rc<StyleColors>,
    ) -> Self {
        let painter = Rc::new(Painter::new(Rc::clone(colors)));
        let layout = NSLayoutManager::new();
        let layout_delegate = InputLayoutDelegate::new(mtm, style.metrics, Rc::clone(&painter));
        layout.setDelegate(Some(ProtocolObject::from_ref(&*layout_delegate)));
        let pane = TextPane::new(mtm, style, true, &layout, painter);
        let scroll_observer = BoundsObserver::new(&pane.scroll.contentView(), || {
            with_current(WindowController::highlight_scrolled);
        });
        let ivars = InputIvars::new(
            side,
            pane.view.clone(),
            pane.storage.clone(),
            style.attributes.clone(),
            controller,
        );
        let delegate = InputDelegate::new(mtm, ivars);
        pane.view
            .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        pane.storage
            .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        Self {
            pane,
            _delegate: delegate,
            _layout_delegate: layout_delegate,
            _scroll_observer: scroll_observer,
        }
    }
}

/// 差分ペイン 1 枚（Side by Side の片側）。
#[derive(Debug)]
struct DiffPane {
    pane: TextPane,
    layout: Retained<DiffLayoutManager>,
    /// スクロールの通知の受け取り。捨てると受け取りをやめるので、ペインと同じだけ持つ。
    _scroll_observer: BoundsObserver,
}

impl DiffPane {
    fn new(
        mtm: MainThreadMarker,
        style: &TextStyle,
        palette: &Rc<Palette>,
        colors: &Rc<StyleColors>,
        side: Side,
    ) -> Self {
        let painter = Rc::new(Painter::new(Rc::clone(colors)));
        let layout = DiffLayoutManager::new(
            mtm,
            DiffLayoutIvars::new(
                Rc::new(PaneRender::empty(side)),
                Rc::clone(palette),
                style.metrics,
                diff_view::DEFAULT_DRAW_OPTIONS,
                Rc::clone(&painter),
            ),
        );
        let pane = TextPane::new(mtm, style, false, &layout, painter);
        let scroll_observer = BoundsObserver::new(&pane.scroll.contentView(), move || {
            with_current(|controller| {
                controller.sync_scroll(side);
                controller.highlight_scrolled();
            });
        });
        Self {
            pane,
            layout,
            _scroll_observer: scroll_observer,
        }
    }

    fn with_geometry<R>(&self, compute: impl FnOnce(Geometry<'_>) -> R) -> Option<R> {
        self.layout
            .with_geometry(self.pane.view.textContainerOrigin(), compute)
    }

    /// 新しい世代を表示する。変わった行だけを差し替え、すき間と装飾が変わった行を描き直す
    /// （設計書 4 章の差し替えの取り決め）。描き直しを頼んだら真を返す。
    fn show(&self, new: PaneRender, style: &TextStyle) -> bool {
        let old = self.layout.render();
        let update = diff_pane(&old.model, old.pane_text(), &new.model, new.pane_text());
        let new = Rc::new(new);
        // 差し替えの途中で AppKit がすき間を問い合わせても新しい世代を読むよう、先に入れ替える。
        self.layout.set_render(Rc::clone(&new));
        // 文書の端のすき間はテキストビューの余白で取る（`PaneRender::edge_rows`）。テキストの差し替えの
        // 後で決め直すビューの高さに入るよう、差し替えより先に変える。
        let (top, bottom) = new.edge_rows();
        let row = style.metrics.height;
        self.pane.view.set_edge_gaps(EdgeGaps {
            top: f64::from(top) * row,
            bottom: f64::from(bottom) * row,
        });
        if let Some(edit) = &update.text_edit {
            let replacement = ffi::appkit::attributed_string(
                &new.text[edit.new_range.clone()],
                &style.attributes,
            );
            let storage = &self.pane.storage;
            storage.beginEditing();
            storage.replaceCharactersInRange_withAttributedString(
                NSRange::from(edit.old_range.clone()),
                &replacement,
            );
            storage.endEditing();
        }
        for lines in &update.gap_changed {
            ffi::diff_layout::invalidate_layout(&self.layout, new.chars_of_lines(lines));
        }
        // 装飾は描画のときに表示モデルから読むので、見えている範囲を描き直すだけでよい。
        // 画面外の行の矩形は求めない（その範囲のレイアウトが走るため。設計書 4 章）。
        // テキストだけが変わったときも頼む。編集より下の行がずれ、その装飾も描き直しになるため。
        let changed = update.text_edit.is_some()
            || !update.gap_changed.is_empty()
            || !update.decoration_changed.is_empty();
        if changed {
            let view = &self.pane.view;
            view.setNeedsDisplayInRect(view.visibleRect());
        }
        changed
    }

    /// 表示の上端の段（小数）。
    fn top_row(&self) -> Option<f64> {
        let top = self.pane.scroll.contentView().bounds().origin.y;
        self.with_geometry(|geometry| geometry.row_at_y(top))
    }

    /// 段（小数）が表示の上端に来るようにスクロールする。
    fn scroll_to_row(&self, row: f64, x: f64) {
        let height = self.pane.scroll.contentView().bounds().size.height;
        // 移動先で表示の下端に来る行までレイアウトしてから位置を読む。連続レイアウトでは
        // 文書の高さがレイアウトした所までしかないので、上端の行だけをレイアウトすると、
        // 末尾へ飛んだときに最後の 1 画面分が足りずにスクロールが止まる。
        let Some(chars) = self
            .with_geometry(|geometry| geometry.chars_at_row(row + height / geometry.line_height))
        else {
            return;
        };
        self.layout.ensureLayoutForCharacterRange(chars);
        let Some(y) = self.with_geometry(|geometry| geometry.y_of_row(row)) else {
            return;
        };
        self.pane.view.scrollPoint(NSPoint::new(x, y));
    }
}

/// 差分に渡した左右の入力の写し。変わっていない側は写し直さない。
#[derive(Debug)]
struct InputTexts {
    original: Arc<[u16]>,
    modified: Arc<[u16]>,
}

/// 1 つの世代を差し替えたときの内訳（設計書 6 章の 3）。
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(feature = "e2e-driver"),
    expect(dead_code, reason = "内訳は e2e-driver の計測でだけ読む")
)]
pub(crate) struct ApplyReport {
    pub(crate) generation: Generation,
    pub(crate) core: StageTimings,
    /// 差し替え（テキストの置換・レイアウトと再描画の無効化）にかかった時間。
    pub(crate) replace: Duration,
    /// 描き直しを頼んだ差分ペイン（左・右の順）。
    pub(crate) redrawn: [bool; 2],
    pub(crate) hit_timeout: bool,
}

/// メインウィンドウと、その中の部品の持ち主。
#[derive(Debug)]
pub(crate) struct WindowController {
    window: Retained<NSWindow>,
    style: TextStyle,
    // 入力のデリゲートは AppKit からは弱参照なので、ペインごと持ち続ける。
    before: InputPane,
    after: InputPane,
    original: DiffPane,
    modified: DiffPane,
    texts: RefCell<InputTexts>,
    engine: Engine<DiffInput>,
    /// 最後に送った入力の世代。
    submitted: Cell<Generation>,
    /// 表示中の世代。
    displayed: Cell<Generation>,
    /// スクロール同期で相手を動かしている間は真。相手の通知で戻ってきたときに止める。
    syncing: Cell<bool>,
    /// 言語・改行コード・表示の設定の正本（設計書 2.2 節）。AppKit を呼ぶ間は借用を持たない。
    session: RefCell<Session>,
    highlight: Highlighting,
}

/// ハイライトの状態（設計書 7 章）。
#[derive(Debug)]
struct Highlighting {
    worker: HighlightWorker,
    /// 左右で最後に届いた結果。差分の新しい世代を表示するときに、差分ペインへ当て直す。
    latest: RefCell<[Option<HighlightResult>; 2]>,
    /// 最後にワーカーへ送ったテキストからの、入力ペインの編集（左, 右）。
    pending: [Cell<EditWindow>; 2],
    /// 結果の ID ごとの色。4 枚のペインの `Painter` と共有する。
    colors: Rc<StyleColors>,
    /// スクロールで送り直すのを、同じランループの中で 1 回にまとめる印。
    resubmit_scheduled: Cell<bool>,
}

impl WindowController {
    /// ウィンドウの中身を組み立て、差分のワーカーを起動する。
    ///
    /// # Errors
    ///
    /// ワーカーのスレッドを作れなかったときは、そのエラーを返す。
    pub(crate) fn new(mtm: MainThreadMarker, window: Retained<NSWindow>) -> io::Result<Rc<Self>> {
        let engine = Engine::spawn("snipdiff-diff", compute::compute, deliver)?;
        let style = TextStyle::new(
            text_style::DEFAULT_FONT_SIZE,
            diff_view::DEFAULT_DRAW_OPTIONS.tab_size,
        );
        let palette = Rc::new(Palette::new());
        let colors = Rc::new(StyleColors::default());
        let controller = Rc::new_cyclic(|this| {
            let before = InputPane::new(mtm, &style, Side::Original, Weak::clone(this), &colors);
            let after = InputPane::new(mtm, &style, Side::Modified, Weak::clone(this), &colors);
            let original = DiffPane::new(mtm, &style, &palette, &colors, Side::Original);
            let modified = DiffPane::new(mtm, &style, &palette, &colors, Side::Modified);
            let content = layout(
                mtm,
                &window,
                &before.pane,
                &after.pane,
                &original,
                &modified,
            );
            window.setContentView(Some(&content));
            window.makeFirstResponder(Some(&before.pane.view));
            Self {
                window,
                style,
                before,
                after,
                original,
                modified,
                texts: RefCell::new(InputTexts {
                    original: Arc::from([]),
                    modified: Arc::from([]),
                }),
                engine,
                submitted: Cell::new(Generation(0)),
                displayed: Cell::new(Generation(0)),
                syncing: Cell::new(false),
                // 設定ファイルの読み込み（段階 3）までは、現行の初期の既定値で始める。
                session: RefCell::new(Session::new(&Defaults::default())),
                highlight: Highlighting {
                    worker: HighlightWorker::new(deliver_highlight),
                    latest: RefCell::new([None, None]),
                    pending: [
                        Cell::new(EditWindow::IDENTITY),
                        Cell::new(EditWindow::IDENTITY),
                    ],
                    colors: Rc::clone(&colors),
                    resubmit_scheduled: Cell::new(false),
                },
            }
        });
        CURRENT.set(Rc::downgrade(&controller));
        for side in SIDES {
            controller.show_eol(side);
        }
        Ok(controller)
    }

    pub(crate) fn window(&self) -> &NSWindow {
        &self.window
    }

    /// 入力が変わったとき（変換中でないとき）に呼ばれる。左右の写しをワーカーに送る。
    pub(crate) fn input_changed(&self, side: Side, units: Vec<u16>) {
        {
            let mut texts = self.texts.borrow_mut();
            let slot = match side {
                Side::Original => &mut texts.original,
                Side::Modified => &mut texts.modified,
            };
            *slot = Arc::from(units);
        }
        self.submit_diff();
        // 送った写しは今の入力ペインのテキストと同じなので、写した後の編集を数え直す。
        self.highlight.pending[slot(side)].set(EditWindow::IDENTITY);
        if self.language().is_some() {
            self.submit_highlight();
        }
        cfg_select! {
            feature = "e2e-driver" => { crate::e2e::submitted(self); }
            _ => {}
        }
    }

    /// 最後に写した左右の入力と今の設定で、差分をワーカーに送る。
    fn submit_diff(&self) {
        let input = {
            let texts = self.texts.borrow();
            DiffInput {
                original: Arc::clone(&texts.original),
                modified: Arc::clone(&texts.modified),
                options: self.session.borrow().diff_options(),
            }
        };
        self.submitted.set(self.engine.submit(input));
    }

    /// 入力ペインの文字が変わった。`NSTextStorage` が編集を処理している途中に呼ばれるので、
    /// AppKit は呼ばず、位置の対応だけを更新する（`at` から `removed` 文字を `inserted` 文字に置き換えた）。
    pub(crate) fn input_edited(&self, side: Side, at: usize, removed: usize, inserted: usize) {
        let pending = &self.highlight.pending[slot(side)];
        let mut window = pending.get();
        window.record(at, removed, inserted);
        pending.set(window);
        self.input_pane(side)
            .pane
            .painter
            .record_edit(at, removed, inserted);
    }

    /// ハイライトの言語を替える。`None` は Plain Text。
    pub(crate) fn set_language(&self, language: Option<Language>) {
        self.run(Command::SetLanguage(language), &[]);
    }

    /// `side` の全文を、ペーストボードの文字列で置き換える（貼り付けて置換。設計書 6 章の 7）。
    /// 改行は LF にし、その側の改行コードを貼った文字列の多い方に合わせる。文字列がなければ何もしない。
    pub(crate) fn paste_replace(&self, side: Side, pasteboard: &NSPasteboard) {
        let Some(pasted) = ffi::pasteboard::read_string(pasteboard) else {
            return;
        };
        let eols = text::count_eols(&pasted);
        self.run(
            Command::PasteReplace { side, eols },
            &text::normalize_eol(&pasted),
        );
        self.name_undo("貼り付けて置換");
    }

    /// 片側を空にする。`None` なら両側（メニューのクリア）。改行コードは変えない。
    pub(crate) fn clear(&self, side: Option<Side>) {
        self.run(side.map_or(Command::ClearBoth, Command::Clear), &[]);
        self.name_undo("クリア");
    }

    /// 左右の入力を、改行コードごと入れ替える。
    pub(crate) fn swap(&self) {
        self.run(Command::Swap, &[]);
        self.name_undo("左右の入れ替え");
    }

    /// その側の改行コードを変える。取り消しとやり直しからも呼ぶ。
    fn set_eol(&self, side: Side, eol: Eol) {
        self.run(Command::SetEol(side, eol), &[]);
    }

    /// キーボードの入力を受けている入力ペイン。
    pub(crate) fn focused_input(&self) -> Option<Side> {
        let responder = self.window.firstResponder()?;
        let responder: &AnyObject = &responder;
        SIDES.into_iter().find(|&side| {
            let view: &AnyObject = &self.input_pane(side).pane.view;
            std::ptr::eq(view, responder)
        })
    }

    /// どちらかの入力に文字があるか。
    pub(crate) fn has_input(&self) -> bool {
        SIDES
            .into_iter()
            .any(|side| self.input_pane(side).pane.storage.length() > 0)
    }

    /// コマンドを session に通し、返った依頼を順に実行する。`pasted` は `ReplaceInput` で入れる文字列
    /// （改行は LF にしたもの）。
    fn run(&self, command: Command, pasted: &[u16]) {
        let previous_eols = SIDES.map(|side| self.session.borrow().eol(side));
        // 依頼を実行する間は借用を持たない（置き換えの途中で、デリゲートから入力の変更が届く）。
        let effects = self.session.borrow_mut().apply(command);
        for effect in effects {
            match effect {
                Effect::ReplaceInput(side) => self.replace_input(side, pasted),
                Effect::ClearInput(side) => self.replace_input(side, &[]),
                Effect::SwapInputs => self.swap_inputs(),
                Effect::EolChanged(side) => self.eol_changed(side, previous_eols[slot(side)]),
                Effect::Recompute => {
                    self.submit_diff();
                    cfg_select! {
                        feature = "e2e-driver" => { crate::e2e::submitted(self); }
                        _ => {}
                    }
                }
                Effect::Rehighlight => self.rehighlight(),
                // 文字の大きさ・タブ幅・折り返し・印の描き方を変えるコマンドは、まだ送る所がない。
                Effect::Relayout | Effect::Redraw => {
                    crate::diag::log!("まだ実行できない依頼: {effect:?}");
                }
            }
        }
    }

    /// 入力ペインの全文を `units`（改行は LF）にする。同じ文字列なら何もしない（取り消しに空の操作を
    /// 積まない）。
    fn replace_input(&self, side: Side, units: &[u16]) {
        let pane = &self.input_pane(side).pane;
        let current = pane.storage.string();
        if current.length() == units.len() && ffi::appkit::copy_utf16(&current) == units {
            return;
        }
        let replacement = ffi::appkit::attributed_string(units, &self.style.attributes);
        input::replace_all(&pane.view, &pane.storage, &replacement);
    }

    /// 左右の入力を入れ替える。変換中の文字は先に確定し、確定した文字ごと入れ替える。
    fn swap_inputs(&self) {
        let [original, modified] = SIDES.map(|side| {
            let pane = &self.input_pane(side).pane;
            input::commit_marked_text(&pane.view);
            ffi::appkit::copy_utf16(&pane.storage.string())
        });
        self.replace_input(Side::Original, &modified);
        self.replace_input(Side::Modified, &original);
    }

    /// その側の改行コードをペインに写し、取り消したら `previous` に戻す操作を登録する。
    ///
    /// テキストの置き換えと同じ取り消しのグループに入るので、入替や貼り付けて置換を 1 回取り消すと、
    /// 改行コードも一緒に戻る（テキストだけが戻ると、コピーの改行コードがテキストと食い違う）。
    fn eol_changed(&self, side: Side, previous: Eol) {
        self.show_eol(side);
        let view = &self.input_pane(side).pane.view;
        if let Some(undo) = view.undoManager() {
            ffi::undo::register(&undo, view, move || {
                with_current(|controller| controller.set_eol(side, previous));
            });
        }
    }

    /// session の改行コードを、その側の入力ペインと差分ペインのコピーに写す。
    fn show_eol(&self, side: Side) {
        let eol = self.session.borrow().eol(side);
        self.input_pane(side).pane.view.set_eol(eol);
        self.diff_pane(side).pane.view.set_eol(eol);
    }

    /// この操作で積んだ取り消しに名前を付ける（「取り消す」の項目に出る）。何も積んでいなければ、
    /// 前の操作の名前を変えないよう、何もしない。
    fn name_undo(&self, name: &str) {
        let Some(undo) = self.before.pane.view.undoManager() else {
            return;
        };
        // 取り消しの管理は、操作の中で最初に積んだときにグループを開く（groupsByEvent）。
        if undo.groupingLevel() > 0 {
            undo.setActionName(&NSString::from_str(name));
        }
    }

    /// 前の言語の色は消し、新しい言語の結果が届いたものから塗る。Plain Text でも送り、
    /// ワーカーの解析状態を捨てさせる（メモリを返す）。
    fn rehighlight(&self) {
        *self.highlight.latest.borrow_mut() = [None, None];
        for side in SIDES {
            self.input_pane(side).pane.repaint(None);
            self.diff_pane(side).pane.repaint(None);
        }
        self.submit_highlight();
    }

    /// 選んでいる言語。`None` は Plain Text。
    pub(crate) fn language(&self) -> Option<Language> {
        self.session.borrow().language()
    }

    /// 今の入力と表示範囲をハイライトのワーカーに送る。
    fn submit_highlight(&self) {
        // 表示範囲を求める間に AppKit がレイアウトのデリゲートを呼ぶので、借用より先に求める。
        let visible = SIDES.map(|side| {
            vec![
                self.input_pane(side).pane.visible_chars(),
                self.diff_pane(side).pane.visible_chars(),
            ]
        });
        let texts = self.texts.borrow();
        let request = HighlightRequest {
            language: self.language(),
            original: Arc::clone(&texts.original),
            modified: Arc::clone(&texts.modified),
            visible,
        };
        drop(texts);
        self.highlight.worker.submit(request);
    }

    /// ペインがスクロールした。解析し終えていない側があれば、新しい表示範囲を先に塗るよう送り直す。
    /// 送るとワーカーの解析は行の切れ目で止まるが、解析状態は残るので続きから進む。
    fn highlight_scrolled(&self) {
        let highlight = &self.highlight;
        if self.language().is_none() || self.highlight_complete() {
            return;
        }
        // スクロールの通知はフレームごとに来るので、同じランループの中の分は 1 回にまとめる。
        if highlight.resubmit_scheduled.replace(true) {
            return;
        }
        DispatchQueue::main().exec_async(|| {
            ffi::guarded("ハイライトの送り直し", || {
                with_current(|controller| {
                    controller.highlight.resubmit_scheduled.set(false);
                    controller.submit_highlight();
                });
            });
        });
    }

    /// 左右とも、全行を先頭から解析し終えた結果が届いているか。
    pub(crate) fn highlight_complete(&self) -> bool {
        self.highlight
            .latest
            .borrow()
            .iter()
            .all(|result| result.as_ref().is_some_and(|result| result.complete))
    }

    /// ワーカーのハイライトの結果をメインスレッドで受け取る。
    fn highlight_received(&self, result: HighlightResult) {
        #[cfg(feature = "e2e-driver")]
        let started = Instant::now();
        // 言語を替えた後に届いた、前の言語の結果は使わない。
        if self.language() != Some(result.language) {
            return;
        }
        self.highlight.colors.update(&result.styles);
        let side = result.side;
        self.highlight.latest.borrow_mut()[slot(side)] = Some(result);
        self.paint_input(side);
        self.paint_diff(side);
        cfg_select! {
            feature = "e2e-driver" => { crate::e2e::highlighted(self, side, started.elapsed()); }
            _ => {}
        }
    }

    /// 入力ペインに最新の結果を当てる。結果の元にした版と今のテキストの違いは、最後に送った
    /// テキストとの比較と、送った後の編集でつなぐ。
    fn paint_input(&self, side: Side) {
        let Some(result) = self.latest_highlight(side) else {
            return;
        };
        let submitted = {
            let texts = self.texts.borrow();
            Arc::clone(match side {
                Side::Original => &texts.original,
                Side::Modified => &texts.modified,
            })
        };
        let window = EditWindow::between(&result.text, &submitted)
            .then(self.highlight.pending[slot(side)].get());
        self.input_pane(side)
            .pane
            .repaint(Some(PaneStyles::new(result, window)));
    }

    /// 差分ペインに最新の結果を当てる。差分ペインのテキストは、表示中の差分の世代の入力。
    fn paint_diff(&self, side: Side) {
        let Some(result) = self.latest_highlight(side) else {
            return;
        };
        let pane = self.diff_pane(side);
        let text = Arc::clone(&pane.layout.render().text);
        let window = EditWindow::between(&result.text, &text);
        pane.pane.repaint(Some(PaneStyles::new(result, window)));
    }

    fn latest_highlight(&self, side: Side) -> Option<HighlightResult> {
        self.highlight.latest.borrow()[slot(side)].clone()
    }

    pub(crate) const fn input_pane(&self, side: Side) -> &InputPane {
        match side {
            Side::Original => &self.before,
            Side::Modified => &self.after,
        }
    }

    const fn diff_pane(&self, side: Side) -> &DiffPane {
        match side {
            Side::Original => &self.original,
            Side::Modified => &self.modified,
        }
    }

    /// ワーカーの結果をメインスレッドで受け取る。
    fn receive(&self, delivery: Delivery<SideBySideDiff>) {
        let Delivery { generation, result } = delivery;
        // 結果は世代の順に届くが、表示中より古い結果では差し替えない（設計書 6 章の 3）。
        if generation <= self.displayed.get() {
            return;
        }
        self.displayed.set(generation);
        match result {
            Ok(output) => {
                let report = self.apply(generation, output);
                if report.hit_timeout {
                    crate::diag::log!("差分の計算が時間の上限に当たった（世代 {}）", generation.0);
                }
                cfg_select! {
                    feature = "e2e-driver" => { crate::e2e::applied(&report); }
                    _ => {}
                }
            }
            Err(panic) => {
                crate::diag::log!(
                    "差分の計算で panic が起きた（世代 {}）: {panic}",
                    generation.0
                );
            }
        }
    }

    fn apply(&self, generation: Generation, output: SideBySideDiff) -> ApplyReport {
        let started = Instant::now();
        let SideBySideDiff {
            original,
            modified,
            model,
            hit_timeout,
            timings,
        } = output;
        let (original_model, modified_model) = model.into_panes();
        let redrawn = [
            self.original.show(
                PaneRender {
                    model: original_model,
                    text: original.text,
                    index: original.index,
                },
                &self.style,
            ),
            self.modified.show(
                PaneRender {
                    model: modified_model,
                    text: modified.text,
                    index: modified.index,
                },
                &self.style,
            ),
        ];
        // ハイライトの結果は入力の版で持つので、新しい世代のテキストとの位置の対応を作り直す。
        self.paint_diff(Side::Original);
        self.paint_diff(Side::Modified);
        // 行数やすき間が変わると、同じ y に来る段が左右でずれるので、左に合わせ直す。
        self.sync_scroll(Side::Original);
        ApplyReport {
            generation,
            core: timings,
            replace: started.elapsed(),
            redrawn,
            hit_timeout,
        }
    }

    /// 動かした側の表示の上端の段を、相手側の同じ段に合わせる（設計書 4 章）。
    ///
    /// 左右の y の値をそのまま合わせると、非連続レイアウトの推定の高さが左右で違うときにずれる。
    /// 左右の段はそろっているので、段で合わせる。
    fn sync_scroll(&self, from: Side) {
        // 相手をスクロールすると、相手の通知でここに戻ってくる。
        if self.syncing.replace(true) {
            return;
        }
        let _reset = DropGuard::new(&self.syncing, |syncing| syncing.set(false));
        let (source, target) = match from {
            Side::Original => (&self.original, &self.modified),
            Side::Modified => (&self.modified, &self.original),
        };
        let Some(row) = source.top_row() else {
            return;
        };
        let x = source.pane.scroll.contentView().bounds().origin.x;
        target.scroll_to_row(row, x);
    }
}

/// 計測の台本（`crate::e2e`）だけが使う操作。
#[cfg(feature = "e2e-driver")]
impl WindowController {
    /// 入力の文字に付けるフォント。
    pub(crate) fn input_font(&self) -> &objc2_app_kit::NSFont {
        &self.style.font
    }

    /// その側のコピーの改行コード（入力ペイン, 差分ペイン）。
    pub(crate) fn copy_eols(&self, side: Side) -> [Eol; 2] {
        [
            self.input_pane(side).pane.view.eol(),
            self.diff_pane(side).pane.view.eol(),
        ]
    }

    pub(crate) fn submitted(&self) -> Generation {
        self.submitted.get()
    }

    /// 最後にワーカーへ送った入力の長さ（左, 右）。
    pub(crate) fn input_lengths(&self) -> (usize, usize) {
        let texts = self.texts.borrow();
        (texts.original.len(), texts.modified.len())
    }

    /// 左の差分ペインを末尾までスクロールする（右はスクロール同期で付いてくる）。
    pub(crate) fn scroll_diff_to_end(&self) {
        let view = &self.original.pane.view;
        view.scrollRangeToVisible(NSRange::new(self.original.pane.storage.length(), 0));
    }

    /// ワーカーに送った入力のうち、まだ表示していない世代があるか（差分の計算中か）。
    pub(crate) fn diff_in_flight(&self) -> bool {
        self.submitted.get() > self.displayed.get()
    }

    /// 差分ペインの表示の高さ（段の数）。
    pub(crate) fn diff_visible_rows(&self) -> Option<f64> {
        let height = self.original.pane.scroll.contentView().bounds().size.height;
        self.original
            .with_geometry(|geometry| height / geometry.line_height)
    }

    /// 左の差分ペインの上端を `rows` 段だけ動かす（右はスクロール同期で付いてくる）。上端が動いたら真を返す。
    ///
    /// 利用者のスクロールと同じく、左の境界の変化の通知で右を合わせる。描画はこの後、ランループの
    /// 表示の段階で起きる（レイヤーを持つビューでは `displayIfNeeded` を呼んでもその場では描かれなかった）。
    pub(crate) fn scroll_diff_by_rows(&self, rows: f64) -> bool {
        let pane = &self.original;
        let Some(top) = pane.top_row() else {
            return false;
        };
        let x = pane.pane.scroll.contentView().bounds().origin.x;
        pane.scroll_to_row((top + rows).max(0.0), x);
        pane.top_row()
            .is_some_and(|now| (now - top).abs() > f64::EPSILON)
    }

    /// 左右の入力ペインを末尾までスクロールする。
    pub(crate) fn scroll_inputs_to_end(&self) {
        for side in SIDES {
            let pane = &self.input_pane(side).pane;
            pane.view
                .scrollRangeToVisible(NSRange::new(pane.storage.length(), 0));
        }
    }

    /// 左右の差分ペインで、同じ段が表示の上端から何 pt 下に描かれるかの差の最大。
    /// 見えている最初の段と最後の段で比べる。
    pub(crate) fn alignment_error(&self) -> Option<f64> {
        let first = self.original.top_row()?.ceil();
        let last = f64::from(
            self.original
                .layout
                .render()
                .model
                .total_rows()
                .checked_sub(1)?,
        );
        [first, last].into_iter().try_fold(0.0_f64, |worst, row| {
            let left = self.original.row_offset(row)?;
            let right = self.modified.row_offset(row)?;
            Some(worst.max((left - right).abs()))
        })
    }
}

#[cfg(feature = "e2e-driver")]
impl DiffPane {
    /// 段の上端が、表示の上端から何 pt 下にあるか。
    fn row_offset(&self, row: f64) -> Option<f64> {
        let top = self.pane.scroll.contentView().bounds().origin.y;
        self.with_geometry(|geometry| geometry.y_of_row(row) - top)
    }
}

/// ワーカーのスレッドから呼ばれる。メインキューに回し、メインスレッドで差し替える。
fn deliver(delivery: Delivery<SideBySideDiff>) {
    DispatchQueue::main().exec_async(move || {
        ffi::guarded("差分の結果の差し替え", || {
            with_current(|controller| controller.receive(delivery));
        });
    });
}

/// 上下に入力と差分パネル、それぞれの中は左右に Before と After を並べる。
fn layout(
    mtm: MainThreadMarker,
    window: &NSWindow,
    before: &TextPane,
    after: &TextPane,
    original: &DiffPane,
    modified: &DiffPane,
) -> Retained<NSView> {
    let bounds = window
        .contentView()
        .map_or(NSRect::ZERO, |content| content.bounds());

    let inputs = side_by_side(mtm, bounds, &before.scroll, &after.scroll);
    let diffs = side_by_side(mtm, bounds, &original.pane.scroll, &modified.pane.scroll);

    let root = NSSplitView::initWithFrame(NSSplitView::alloc(mtm), bounds);
    root.setVertical(false);
    root.setDividerStyle(NSSplitViewDividerStyle::Thin);
    root.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    root.addSubview(&inputs);
    root.addSubview(&diffs);
    root.adjustSubviews();
    // NSSplitView は上から測るので、差分パネルが初期の高さになる位置に仕切りを置く。
    let position = bounds.size.height - DIFF_PANEL_HEIGHT - root.dividerThickness();
    root.setPosition_ofDividerAtIndex(position, 0);
    Retained::into_super(root)
}

/// 2 つのビューを左右に半分ずつ並べる。
fn side_by_side(
    mtm: MainThreadMarker,
    bounds: NSRect,
    left: &NSView,
    right: &NSView,
) -> Retained<NSSplitView> {
    let split = NSSplitView::initWithFrame(NSSplitView::alloc(mtm), bounds);
    split.setVertical(true);
    split.setDividerStyle(NSSplitViewDividerStyle::Thin);
    split.addSubview(left);
    split.addSubview(right);
    split.adjustSubviews();
    split.setPosition_ofDividerAtIndex(bounds.size.width / 2.0, 0);
    split
}

/// ハイライトのキューのスレッドと、左右を並行して解析する GCD の作業スレッドから呼ばれる。メインキューに
/// 回し、メインスレッドで色を当てる。
fn deliver_highlight(result: HighlightResult) {
    DispatchQueue::main().exec_async(move || {
        ffi::guarded("ハイライトの結果の反映", || {
            with_current(|controller| controller.highlight_received(result));
        });
    });
}

/// 左右の配列の添字。
/// 左・右の順の両側。`slot` の添字と同じ並び。
const SIDES: [Side; 2] = [Side::Original, Side::Modified];

const fn slot(side: Side) -> usize {
    match side {
        Side::Original => 0,
        Side::Modified => 1,
    }
}
