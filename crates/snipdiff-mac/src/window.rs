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
use objc2::{AnyThread as _, DefinedClass as _, MainThreadOnly as _, Message as _};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBorderType, NSEvent, NSLayoutManager, NSPasteboard, NSScrollView,
    NSSplitView, NSSplitViewDividerStyle, NSTextContainer, NSTextInputClient as _, NSTextStorage,
    NSTextView, NSView, NSWindow,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRange, NSRect, NSSize, NSString};
use snipdiff_core::compute::{ComputedDiff, DiffResult, StageTimings, ViewSpec, reproject};
use snipdiff_core::diff::{CompactRanges, DiffOptions, LinesDiff};
use snipdiff_core::edit::IndentOptions;
use snipdiff_core::engine::{Delivery, Engine, Generation};
use snipdiff_core::highlight::{
    EditWindow, HighlightRequest, HighlightResult, Language, PaneStyles, ProjectedSources,
};
use snipdiff_core::session::{
    Command, Defaults, Effect, FONT_SIZE_MAX, FONT_SIZE_MIN, Options, Session, ViewMode,
};
use snipdiff_core::status::{DiffStatus, UPDATING_AFTER};
use snipdiff_core::text::{self, Eol};
use snipdiff_core::unicode::{PaneMarks, UnicodeScan};
use snipdiff_core::view::{
    Anchor, Direction, FoldState, Hunk, Layout, LineMap, OverviewSpan, PaneModel, Projection,
    REVEAL_LINES, RenderWhitespace, Side, SideText, UnchangedRegion, announcement, diff_pane,
    gutter_redraw, map_range, map_row, overview_spans, project, step,
};

use crate::chrome::{
    DIFF_HEADER_HEIGHT, DiffHeader, InputBar, SIDES, STATUS_BAR_HEIGHT, StatusBar, Toolbar,
};
use crate::colors::Palette;
use crate::compute::{self, DiffInput};
use crate::diff_view::{Geometry, PaneRender};
use crate::ffi;
use crate::ffi::diff_layout::{DiffLayoutIvars, DiffLayoutManager};
use crate::ffi::input_delegate::{InputDelegate, InputIvars};
use crate::ffi::line_layout::InputLayoutDelegate;
use crate::ffi::notify::BoundsObserver;
use crate::ffi::overview::OverviewView;
use crate::ffi::ruler::GutterRuler;
use crate::ffi::split_delegate::{SplitDelegate, SplitRole};
use crate::ffi::text_view::{EdgeGaps, SnipTextView};
use crate::gutter::{self, Gutter};
use crate::highlight::{HighlightWorker, Painter, StyleColors};
use crate::input;
use crate::overview::{self, OVERVIEW_WIDTH, RowScale};
use crate::text_style::TextStyle;
use crate::unicode::{UnicodeRequest, UnicodeWorker};

/// 差分パネルの初期の高さ（現行の `usePanelResize` と同じ）。
pub(crate) const DIFF_PANEL_HEIGHT: f64 = 350.0;
/// 利用者が区切りをドラッグしたときの差分パネルの高さの下限と、上限の決め方（現行の `usePanelResize` の
/// minHeight・windowHeightOffset・maxHeightRatio）。上限は（ウィンドウの中身の高さ − OFFSET）× RATIO。
const DIFF_PANEL_MIN_HEIGHT: f64 = 200.0;
const DIFF_PANEL_MAX_OFFSET: f64 = 100.0;
const DIFF_PANEL_MAX_RATIO: f64 = 0.8;
/// 差分パネルの幅がこれ以下なら、Side by Side を選んでいても Unified で出す（Monaco の
/// renderSideBySideInlineBreakpoint の既定値）。
const NARROW_WIDTH: f64 = 900.0;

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

/// 差分ペインの `view` が押された。帯の上なら開いて真を返す（`SnipTextView` の mouseDown: から）。
pub(crate) fn fold_band_clicked(view: &NSTextView, point: NSPoint) -> bool {
    let mut handled = false;
    with_current(|controller| handled = controller.fold_band_clicked(view, point));
    handled
}

/// 分割ビューの大きさが変わった（`SplitDelegate` の splitViewDidResizeSubviews: から）。
pub(crate) fn panels_resized() {
    with_current(WindowController::panels_resized);
}

/// 上下の分割の区切りを利用者が置ける位置の範囲（上からの座標の最小と最大）。差分パネルの高さを、下限と
/// 上限の間に収める。ウィンドウが低くて上限が下限を下回るときは、下限を優先する（現行の
/// `Math.max(min, Math.min(max, height))` と同じ）。
pub(crate) fn divider_range(split_height: f64, thickness: f64, content_height: f64) -> (f64, f64) {
    let available = split_height - thickness;
    let max_height = ((content_height - DIFF_PANEL_MAX_OFFSET) * DIFF_PANEL_MAX_RATIO)
        .max(DIFF_PANEL_MIN_HEIGHT);
    (
        (available - max_height).max(0.0),
        (available - DIFF_PANEL_MIN_HEIGHT).max(0.0),
    )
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

    /// 行番号のガターを、スクロールビューの縦のルーラーとして付ける。
    fn attach_gutter(&self, mtm: MainThreadMarker, gutter: Gutter) -> Retained<GutterRuler> {
        let ruler = GutterRuler::new(mtm, &self.scroll, gutter);
        ruler.set_initial_thickness();
        self.scroll.setVerticalRulerView(Some(&ruler));
        self.scroll.setHasVerticalRuler(true);
        self.scroll.setRulersVisible(true);
        ruler
    }

    /// 文字の範囲を描く矩形（ビューの座標）。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn char_rect(&self, chars: Range<usize>) -> NSRect {
        let glyphs = ffi::diff_layout::glyph_range_for_chars(
            &self.layout,
            NSRange::new(chars.start, chars.len()),
        );
        let rect = self
            .layout
            .boundingRectForGlyphRange_inTextContainer(glyphs, &self.container);
        let origin = self.view.textContainerOrigin();
        NSRect::new(
            NSPoint::new(rect.origin.x + origin.x, rect.origin.y + origin.y),
            rect.size,
        )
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

    /// 全文の書式と、これから入れる文字の書式を `style` にする。属性だけの編集なので、入力の変更の
    /// 通知（文字の編集だけを見る）も取り消しの登録も起きない。
    fn restyle(&self, style: &TextStyle) {
        // 書式を付け直すとグリフを作り直すので、その前に記号の描き方を写す（レイアウトのデリゲートは
        // 呼び出し側が先に差し替える）。
        self.view.set_control_style(style.controls);
        let storage = &self.storage;
        storage.beginEditing();
        ffi::appkit::set_attributes(
            storage,
            &style.attributes,
            NSRange::new(0, storage.length()),
        );
        storage.endEditing();
        self.view.setDefaultParagraphStyle(Some(&style.paragraph));
        ffi::appkit::set_typing_attributes(&self.view, &style.attributes);
    }

    /// 文字 `index` を含む行の上端が表示の上端に来るように、縦にスクロールする（横の位置は保つ）。
    fn scroll_char_to_top(&self, index: usize) {
        let used = if index < self.storage.length() {
            let glyph = self.layout.glyphIndexForCharacterAtIndex(index);
            ffi::diff_layout::line_used_rect(&self.layout, glyph)
        } else {
            self.layout.extraLineFragmentUsedRect()
        };
        let clip = self.scroll.contentView();
        self.view.scrollPoint(NSPoint::new(
            gutter::text_left(&self.scroll) - clip.contentInsets().left,
            used.origin.y + self.view.textContainerOrigin().y,
        ));
    }

    /// 表示の上端の行（小数）と、本文の左端の位置。書式を変えた後に同じ所を見せるために読む。
    fn viewpoint(&self, style: &TextStyle) -> (f64, f64) {
        let top = self.scroll.contentView().bounds().origin.y - self.view.textContainerOrigin().y;
        (top / style.metrics.height, gutter::text_left(&self.scroll))
    }
}

fn configure_text_view(view: &SnipTextView, style: &TextStyle, editable: bool) {
    view.set_control_style(style.controls);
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
    /// 上の細いバー（見出し・改行コード・貼り付け・クリア）。
    pub(crate) bar: InputBar,
    /// 行番号のガター。
    pub(crate) gutter: Retained<GutterRuler>,
    /// AppKit のデリゲートは弱参照なので、ここで持つ（テキストとレイアウトのデリゲート）。
    delegate: Retained<InputDelegate>,
    layout_delegate: Retained<InputLayoutDelegate>,
    /// スクロールの通知の受け取り（表示範囲が変わったらハイライトを送り直す）。
    _scroll_observer: BoundsObserver,
}

impl InputPane {
    fn new(
        mtm: MainThreadMarker,
        style: &TextStyle,
        side: Side,
        controller: Weak<WindowController>,
        palette: &Rc<Palette>,
        colors: &Rc<StyleColors>,
    ) -> Self {
        let painter = Rc::new(Painter::new(Rc::clone(colors)));
        let layout = NSLayoutManager::new();
        let layout_delegate = InputLayoutDelegate::new(mtm, style, Rc::clone(&painter));
        layout.setDelegate(Some(ProtocolObject::from_ref(&*layout_delegate)));
        let pane = TextPane::new(mtm, style, true, &layout, painter);
        let gutter = pane.attach_gutter(
            mtm,
            Gutter::input(
                pane.view.clone(),
                pane.layout.clone(),
                pane.container.clone(),
                pane.storage.clone(),
                style,
                Rc::clone(palette),
            ),
        );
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
            bar: InputBar::new(mtm, side),
            gutter,
            delegate,
            layout_delegate,
            _scroll_observer: scroll_observer,
        }
    }

    /// テキストコンテナの幅がテキストビューに追従しているか（折り返しているか）。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn wraps(&self) -> bool {
        self.pane.container.widthTracksTextView()
    }

    /// 長い行を折り返すかを切り替える（設計書 10 章。入力ペインだけで、折り返した行の字下げはなし）。
    /// 切り替える前に表示の上端にあった文字の行を、切り替えた後も上端に置く。
    fn set_wrap(&self, wrap: bool) {
        let pane = &self.pane;
        if pane.container.widthTracksTextView() == wrap {
            return;
        }
        let first = pane.visible_chars().start;
        if wrap {
            gutter::scroll_text_left_to(&pane.scroll, 0.0);
            pane.scroll.setHasHorizontalScroller(false);
            pane.view.setHorizontallyResizable(false);
            // 幅はクリップビューに合わせる（自動の伸び縮みで、ウィンドウの幅を変えても追従する）。
            // コンテナの幅は、テキストビューの幅から左右の余白を除いた分。
            let width = pane.scroll.contentSize().width;
            let inset = pane.view.textContainerInset().width;
            pane.view
                .setFrameSize(NSSize::new(width, pane.view.frame().size.height));
            pane.container
                .setContainerSize(NSSize::new((width - inset - inset).max(0.0), f64::MAX));
            pane.container.setWidthTracksTextView(true);
        } else {
            pane.container.setWidthTracksTextView(false);
            pane.container
                .setContainerSize(NSSize::new(f64::MAX, f64::MAX));
            pane.view.setHorizontallyResizable(true);
            pane.scroll.setHasHorizontalScroller(true);
            pane.view.sizeToFit();
        }
        pane.scroll_char_to_top(first);
        // 行の位置が変わるので、行番号を描き直す（スクロールしなかったときはルーラーが描き直されない）。
        self.gutter.setNeedsDisplay(true);
    }

    /// 文字の大きさかタブ幅を変えた。行の寸法・書式・行番号を差し替え、見えていた行と本文の左端の桁を
    /// 保つ。変換中の文字は先に確定する（変換中の下線も文字の属性なので、全文の書式を付け直すと消える）。
    fn restyle(&self, old: &TextStyle, new: &TextStyle) {
        let pane = &self.pane;
        input::commit_marked_text(&pane.view);
        let (top, left) = pane.viewpoint(old);
        let left = left * new.digit_width / old.digit_width;
        self.layout_delegate.set_style(new);
        *self.delegate.ivars().typing_attributes.borrow_mut() = new.attributes.clone();
        pane.restyle(new);
        self.gutter.set_style(new);
        let clip = pane.scroll.contentView();
        let y = top * new.metrics.height;
        // 非連続レイアウトでは、まだレイアウトしていない所の文書の高さが推定のままなので、移動先の
        // 1 画面をレイアウトしてから動かす。
        pane.layout.ensureLayoutForBoundingRect_inTextContainer(
            NSRect::new(
                NSPoint::new(0.0, y),
                NSSize::new(1.0, clip.bounds().size.height),
            ),
            &pane.container,
        );
        pane.view.scrollPoint(NSPoint::new(
            left - clip.contentInsets().left,
            y + pane.view.textContainerOrigin().y,
        ));
    }
}

/// 差分ペイン 1 枚（Side by Side の片側）。
#[derive(Debug)]
struct DiffPane {
    pane: TextPane,
    layout: Retained<DiffLayoutManager>,
    /// 行番号と +/- の印のガター。
    gutter: Retained<GutterRuler>,
    /// スクロールの通知の受け取り。捨てると受け取りをやめるので、ペインと同じだけ持つ。
    _scroll_observer: BoundsObserver,
}

/// 差分ペインに新しい世代を表示した結果。
#[derive(Clone, Copy, Debug)]
struct Shown {
    /// 描き直しを頼んだか。
    redrawn: bool,
    /// テキストが変わったか。
    text_changed: bool,
    /// 表示の上端の段。幾何が読めなければ `None`。
    top: Option<ShownTop>,
}

/// 表示の上端の段（小数）を、新しい世代へ写した値。
#[derive(Clone, Copy, Debug)]
struct ShownTop {
    /// 新しい世代の段。段の中の位置（小数部）は古い世代と同じ。
    row: f64,
    /// 写した段が古い世代の段と違うか（同じならスクロールし直さない）。
    moved: bool,
}

/// 上端の段（小数）を新しい世代へ写す。先頭を表示していたときは、先頭のままにする。写すと、先頭に足した
/// 行やすき間が表示の上に隠れ、足したことに気づけない。
fn map_top(map: &LineMap, old: &PaneModel, new: &PaneModel, top: f64) -> ShownTop {
    if top <= 0.0 {
        return ShownTop {
            row: 0.0,
            moved: false,
        };
    }
    let whole = top.floor();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "正の段の小数部を捨てる。段の数は u32 に収まる"
    )]
    let row = whole as u32;
    let mapped = map_row(map, old, new, row);
    ShownTop {
        row: f64::from(mapped) + (top - whole),
        moved: mapped != row,
    }
}

impl DiffPane {
    fn new(
        mtm: MainThreadMarker,
        style: &TextStyle,
        palette: &Rc<Palette>,
        colors: &Rc<StyleColors>,
        side: Side,
        render_whitespace: RenderWhitespace,
    ) -> Self {
        let painter = Rc::new(Painter::new(Rc::clone(colors)));
        let layout = DiffLayoutManager::new(
            mtm,
            DiffLayoutIvars::new(
                Rc::new(PaneRender::empty(side)),
                Rc::clone(palette),
                style,
                render_whitespace,
                Rc::clone(&painter),
            ),
        );
        let pane = TextPane::new(mtm, style, false, &layout, painter);
        let gutter = pane.attach_gutter(
            mtm,
            Gutter::diff(
                pane.view.clone(),
                layout.clone(),
                pane.container.clone(),
                style,
                Rc::clone(palette),
            ),
        );
        let scroll_observer = BoundsObserver::new(&pane.scroll.contentView(), move || {
            with_current(|controller| {
                controller.sync_scroll(side);
                controller.highlight_scrolled();
                if side == Side::Modified {
                    controller.refresh_overview_scroll();
                }
            });
        });
        Self {
            pane,
            layout,
            gutter,
            _scroll_observer: scroll_observer,
        }
    }

    fn with_geometry<R>(&self, compute: impl FnOnce(Geometry<'_>) -> R) -> Option<R> {
        self.layout
            .with_geometry(self.pane.view.textContainerOrigin(), compute)
    }

    /// 新しい世代を表示する。変わった行だけを差し替え、すき間と装飾が変わった行を描き直す
    /// （設計書 4 章の差し替えの取り決め）。`remap` なら、選択を新しい世代の同じ行と列へ写し、上端の段も
    /// 写して返す。表示の形を変えたときはペインのテキストの作りが変わり、行の対応に意味がないので写さない。
    fn show(&self, new: PaneRender, style: &TextStyle, remap: bool) -> Shown {
        let old = self.layout.render();
        // 上端の段は古い世代の幾何で読むので、世代を入れ替える前に読む。
        let old_top = remap.then(|| self.top_row()).flatten();
        let selection = self.pane.view.selectedRange();
        let update = diff_pane(&old.model, old.pane_text(), &new.model, new.pane_text());
        let new = Rc::new(new);
        // 差し替えの途中で AppKit がすき間を問い合わせても新しい世代を読むよう、先に入れ替える。
        self.layout.set_render(Rc::clone(&new));
        // 文書の端のすき間はテキストビューの余白で取る（`PaneRender::edge_rows`）。テキストの差し替えの
        // 後で決め直すビューの高さに入るよう、差し替えより先に変える。
        self.set_edge_gaps(&new, style);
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
            // NSTextView も選択をずらすが、置き換えた範囲に掛かると範囲の端へ寄せるだけなので、
            // 行と列で写し直す（設計書 4 章）。検索の今の一致も選択なので、次を検索は同じ所から続く。
            if remap {
                let range = map_range(
                    &update.line_map,
                    old.pane_text(),
                    new.pane_text(),
                    selection.location..selection.end(),
                );
                self.pane.view.setSelectedRange(NSRange::from(range));
            }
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
        // 行番号と印は、行の位置がずれなければ、変わった行だけを描き直す。打鍵ごとに見えている行の
        // 行番号を全部描き直すと、打鍵の描画が延びる。
        self.gutter
            .render_changed(&gutter_redraw(&old.model, &new.model, &update));
        Shown {
            redrawn: changed,
            text_changed: update.text_edit.is_some(),
            top: old_top.map(|top| map_top(&update.line_map, &old.model, &new.model, top)),
        }
    }

    /// 文書の端のすき間の高さを、表示モデルの段数と行の高さで決める。
    fn set_edge_gaps(&self, render: &PaneRender, style: &TextStyle) {
        let (top, bottom) = render.edge_rows();
        let row = style.metrics.height;
        self.pane.view.set_edge_gaps(EdgeGaps {
            top: f64::from(top) * row,
            bottom: f64::from(bottom) * row,
        });
    }

    /// 文字の大きさかタブ幅を変えた。行の寸法・すき間・書式・行番号を差し替え、見えていた段と本文の
    /// 左端の桁を保つ。
    fn restyle(&self, old: &TextStyle, new: &TextStyle) {
        let top = self.top_row();
        let left = gutter::text_left(&self.pane.scroll) * new.digit_width / old.digit_width;
        self.layout.set_style(new);
        self.set_edge_gaps(&self.layout.render(), new);
        self.pane.restyle(new);
        self.gutter.set_style(new);
        if let Some(top) = top {
            self.scroll_to_row(top, left);
        }
    }

    /// 段 `row` の行が表示の中にあれば縦はそのままにし、なければその段が表示の中央に来るように
    /// スクロールする。横は左端へ戻す（行の先頭に置いたカーソルが見えるように）。
    fn reveal_row(&self, row: u32) {
        let Some(top) = self.top_row() else {
            return;
        };
        let height = self.pane.scroll.contentView().bounds().size.height;
        let Some(rows) = self.with_geometry(|geometry| height / geometry.line_height) else {
            return;
        };
        let row = f64::from(row);
        let visible = row >= top && row + 1.0 <= top + rows;
        let target = if visible {
            top
        } else {
            (row - (rows / 2.0).floor()).max(0.0)
        };
        self.scroll_to_row(target, 0.0);
    }

    /// 表示の上端の段（小数）。
    fn top_row(&self) -> Option<f64> {
        let top = self.pane.scroll.contentView().bounds().origin.y;
        self.with_geometry(|geometry| geometry.row_at_y(top))
    }

    /// 段（小数）が表示の上端に、文書の横の位置 `left`（`gutter::text_left`）が本文の表示領域の左端に来るように
    /// スクロールする。
    fn scroll_to_row(&self, row: f64, left: f64) {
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
        let x = left - self.pane.scroll.contentView().contentInsets().left;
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
    /// 文字の大きさを変えると丸ごと差し替える。AppKit を呼ぶ間は `Rc` の複製を使う。
    style: RefCell<Rc<TextStyle>>,
    /// 上の入力と下の差分パネルを分ける仕切り（上が 0 番、下が 1 番）。
    panels: Retained<NSSplitView>,
    /// 差分パネルを最小化か最大化から戻すときの高さ。
    diff_panel_height: Cell<f64>,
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
    /// 表示 > 文字を標準の大きさに で戻す大きさ（設定の defaultOptions.fontSize）。
    default_font_size: Cell<u8>,
    highlight: Highlighting,
    /// 不可視・紛らわしい文字の検出（設計書 8 章）。
    unicode: UnicodeState,
    status_bar: StatusBar,
    toolbar: Toolbar,
    /// ステータスバーの状態の材料（設計書 6 章の 4）。
    diff_status: DiffStatusInputs,
    /// 表示中の差分。表示の形の切り替えと折りたたみの展開では、これから射影し直す（設計書 4 章）。
    shown: RefCell<Option<ShownDiff>>,
    /// 表示の版（`ViewSpec::version`）。表示の形・折りたたみの有無・展開を変えるたびに増やす。
    view_version: Cell<u64>,
    /// 左右を並べる差分パネル（左が 0 番、右が 1 番）。Unified では左を隠す。
    diff_split: Retained<NSSplitView>,
    /// 分割ビューのデリゲート（上下の分割と、差分パネルの左右）。分割ビューは弱く持つので、ここで生かしておく。
    split_delegates: [Retained<SplitDelegate>; 2],
    /// 差分パネルの右端の、変更の位置を示す帯（Compact では隠す）。
    overview: Retained<OverviewView>,
    /// 差分パネルの上のヘッダー。
    diff_header: DiffHeader,
    /// 差分パネルの幅が狭く、Side by Side を選んでいても Unified で出すか（Monaco の
    /// useInlineViewWhenSpaceIsLimited）。
    narrow: Cell<bool>,
    /// 変更箇所の移動（次の変更 / 前の変更）の状態。
    navigation: RefCell<Navigation>,
}

/// 表示中の差分と、射影に使った折りたたみの範囲。
#[derive(Debug)]
struct ShownDiff {
    original: SideText,
    modified: SideText,
    diff: Arc<LinesDiff>,
    /// 差分を計算した設定。Compact の切り替えで差分を使い回せるかの判定に使う。
    options: DiffOptions,
    /// Compact の文字範囲（Compact でなければ `None`）。射影し直すときも使う。
    compact: Option<Arc<CompactRanges>>,
    /// 折りたたむ範囲（上から順）。折りたたんでいなければ空。
    regions: Arc<[UnchangedRegion]>,
    /// 折りたたんで射影したか。折りたたまずに出していた範囲は、次の世代へ引き継がない
    /// （引き継ぐと、隠していた行がないので全部を開いた範囲になる）。
    folding: bool,
}

impl ShownDiff {
    /// 次の世代に引き継ぐ折りたたみの状態。
    fn fold_state(&self) -> Option<FoldState> {
        self.folding.then(|| FoldState {
            regions: Arc::clone(&self.regions),
            original: self.original.clone(),
            modified: self.modified.clone(),
        })
    }

    /// 使い回す差分（Compact の切り替え）。
    fn computed(&self) -> ComputedDiff {
        ComputedDiff {
            original: self.original.clone(),
            modified: self.modified.clone(),
            diff: Arc::clone(&self.diff),
            options: self.options,
        }
    }
}

/// ステータスバーの差分の状態を決める材料。
#[derive(Debug, Default)]
struct DiffStatusInputs {
    /// 表示中の差分が時間の上限に当たった粗い結果か。
    simplified: Cell<bool>,
    /// 表示中の Compact の範囲に、上限で粗く塗った文字の変更があるか。
    coarse_compact: Cell<bool>,
    /// 表示中の差分が今の入力より古くなった時刻。古くなければ `None`。
    stale_since: Cell<Option<Instant>>,
    /// 「差分を更新中…」を出すかの確かめを予約済みか。
    check_scheduled: Cell<bool>,
}

/// 変更箇所の移動の状態（設計書 13 章）。差分の新しい世代を表示するたびに作り直す。
#[derive(Debug, Default)]
struct Navigation {
    /// 表示中の世代の変更のまとまり。
    hunks: Vec<Hunk>,
    /// 直前に移った先。
    last: Option<NavigationMark>,
}

/// 移動で置いたカーソル。カーソルがそこに残っていれば、次の移動はこのまとまりから数える。
#[derive(Clone, Copy, Debug)]
struct NavigationMark {
    hunk: usize,
    side: Side,
    /// 置いたカーソルの位置（UTF-16）。
    location: usize,
}

/// 不可視・紛らわしい文字の検出の状態（設計書 8 章）。
#[derive(Debug)]
struct UnicodeState {
    worker: UnicodeWorker,
    /// 左右で最後に届いた結果。差分の新しい世代を表示するときに、差分ペインへ当て直す。入力ペインとの
    /// 位置の対応は、ハイライトと同じく `Highlighting::pending` でつなぐ。
    latest: RefCell<[Option<UnicodeScan>; 2]>,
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

impl Highlighting {
    fn new(colors: Rc<StyleColors>) -> Self {
        Self {
            worker: HighlightWorker::new(deliver_highlight),
            latest: RefCell::new([None, None]),
            pending: [
                Cell::new(EditWindow::IDENTITY),
                Cell::new(EditWindow::IDENTITY),
            ],
            colors,
            resubmit_scheduled: Cell::new(false),
        }
    }
}

impl WindowController {
    /// ウィンドウの中身を組み立て、差分のワーカーを起動する。セッションは設定の既定値 `defaults` で始める。
    ///
    /// # Errors
    ///
    /// ワーカーのスレッドを作れなかったときは、そのエラーを返す。
    pub(crate) fn new(
        mtm: MainThreadMarker,
        window: Retained<NSWindow>,
        defaults: &Defaults,
    ) -> io::Result<Rc<Self>> {
        let engine = Engine::spawn("snipdiff-diff", compute::compute, deliver)?;
        let session = Session::new(defaults);
        let style = style_for(session.options());
        let palette = Rc::new(Palette::new());
        let colors = Rc::new(StyleColors::default());
        // 中身はツールバーを除いた大きさで組み立てるので、先に付ける。付けるとタイトルバーがツールバーに
        // まとまって中身が縦に伸びるので、付ける前の大きさに戻す（段階 1 の計測と同じ中身の大きさにする）。
        let content_size = window.contentView().map(|content| content.frame().size);
        let toolbar = Toolbar::new(mtm);
        toolbar.attach_to(&window);
        if let Some(size) = content_size {
            window.setContentSize(size);
        }
        let status_bar = StatusBar::new(mtm);
        let controller = Rc::new_cyclic(|this| {
            let before = InputPane::new(
                mtm,
                &style,
                Side::Original,
                Weak::clone(this),
                &palette,
                &colors,
            );
            let after = InputPane::new(
                mtm,
                &style,
                Side::Modified,
                Weak::clone(this),
                &palette,
                &colors,
            );
            let render_whitespace = session.options().render_whitespace;
            let [original, modified] = SIDES
                .map(|side| DiffPane::new(mtm, &style, &palette, &colors, side, render_whitespace));
            let diff_header = DiffHeader::new(mtm);
            let overview = overview::new_view(mtm, 0.0);
            let (content, panels, diff_split) = layout(
                mtm,
                &window,
                [&before, &after],
                [&original, &modified],
                &diff_header.view,
                &overview,
                &status_bar.view,
            );
            window.setContentView(Some(&content));
            window.makeFirstResponder(Some(&before.pane.view));
            let split_delegates = [
                (&panels, SplitRole::Panels),
                (&diff_split, SplitRole::DiffPanes),
            ]
            .map(|(split, role)| {
                let delegate = SplitDelegate::new(mtm, role);
                split.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                delegate
            });
            Self {
                window,
                style: RefCell::new(Rc::new(style)),
                panels,
                diff_panel_height: Cell::new(DIFF_PANEL_HEIGHT),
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
                session: RefCell::new(session),
                default_font_size: Cell::new(defaults.options.font_size),
                highlight: Highlighting::new(Rc::clone(&colors)),
                unicode: UnicodeState {
                    worker: UnicodeWorker::new(deliver_unicode),
                    latest: RefCell::new([None, None]),
                },
                status_bar,
                toolbar,
                diff_status: DiffStatusInputs::default(),
                shown: RefCell::new(None),
                view_version: Cell::new(0),
                split_delegates,
                diff_header,
                overview,
                narrow: Cell::new(false),
                diff_split,
                navigation: RefCell::default(),
            }
        });
        CURRENT.set(Rc::downgrade(&controller));
        // 組み立ての間の分割ビューの通知は、ウィンドウを引けずに捨てられているので、ここで一度合わせる。
        controller.panels_resized();
        controller.show_settings();
        // 設定の defaultEOL が CRLF なら、セッションは CRLF で始まる。ペインのコピーは LF で作られるので、
        // 最初に一度合わせる（合わせないと、バーは CRLF なのにコピーは LF になる）。
        for side in SIDES {
            controller.show_eol(side);
        }
        controller.refresh_status();
        Ok(controller)
    }

    pub(crate) fn window(&self) -> &NSWindow {
        &self.window
    }

    /// 起動の経路から外した部品（ステータスバーの右の部品）を置く。最初のフレームの後に呼ぶ。
    pub(crate) fn place_deferred_controls(&self, mtm: MainThreadMarker) {
        self.status_bar.place_controls(mtm);
        // キーボードで移る順（nextKeyView の輪）は、AppKit がウィンドウを最初に表示したときに一度だけ
        // 組み立てる。後から置いた部品はその輪に入らず、キーボードだけでは届かないので組み立て直す。
        self.window.recalculateKeyViewLoop();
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
        // 送った時刻はここで取る。この後の行の索引の作り直しと Unicode の送信は、差分の計算と並行して
        // 終わるので、「送るまで」に入れると内訳の和が打鍵の全体を超える。
        cfg_select! {
            feature = "e2e-driver" => { crate::e2e::submitted(self); }
            _ => {}
        }
        // 行番号の索引は、差分の計算を始めた後で作り直す（計算の始まりを遅らせない）。描画の前なので、
        // Enter の直後のフレームから新しい行番号が出る。
        let text = {
            let texts = self.texts.borrow();
            Arc::clone(match side {
                Side::Original => &texts.original,
                Side::Modified => &texts.modified,
            })
        };
        self.input_pane(side).gutter.text_changed(Some(&text));
        // 送った写しは今の入力ペインのテキストと同じなので、写した後の編集を数え直す。
        self.highlight.pending[slot(side)].set(EditWindow::IDENTITY);
        if self.language().is_some() {
            self.submit_highlight();
        }
        self.submit_unicode();
    }

    /// 最後に写した左右の入力と今の設定で、差分をワーカーに送る。
    fn submit_diff(&self) {
        self.submit(None);
    }

    /// Compact を切り替えた。表示中の差分が今の入力と差分の設定のものなら、行の差分は計算し直さず、
    /// Compact の文字範囲と射影だけをワーカーで作り直す（全面置換の差分は計算し直すと 5 秒かかる）。
    /// 計算中の世代があれば表示中の差分は古いので、そのときは計算し直す。
    fn submit_compact(&self) {
        let reuse = {
            let shown = self.shown.borrow();
            let texts = self.texts.borrow();
            let options = self.session.borrow().diff_options();
            shown
                .as_ref()
                .filter(|shown| {
                    Arc::ptr_eq(&shown.original.text, &texts.original)
                        && Arc::ptr_eq(&shown.modified.text, &texts.modified)
                        && shown.options == options
                })
                .map(ShownDiff::computed)
        };
        self.submit(reuse);
    }

    fn submit(&self, reuse: Option<ComputedDiff>) {
        let input = {
            let texts = self.texts.borrow();
            DiffInput {
                original: Arc::clone(&texts.original),
                modified: Arc::clone(&texts.modified),
                options: self.session.borrow().diff_options(),
                view: self.view_spec(),
                reuse,
            }
        };
        self.submitted.set(self.engine.submit(input));
        self.note_staleness();
        // 確定した直後は「変換中…」を消す。
        self.refresh_status();
    }

    /// 今の表示の指定。折りたたむなら、表示中の差分の範囲を次の世代へ引き継ぐ。
    fn view_spec(&self) -> ViewSpec {
        let (layout, folding) = self.view_key();
        let previous = if folding {
            self.shown.borrow().as_ref().and_then(ShownDiff::fold_state)
        } else {
            None
        };
        ViewSpec {
            layout,
            folding,
            compact: self.session.borrow().compact(),
            previous,
            version: self.view_version.get(),
        }
    }

    /// 射影を左右する設定（表示の形と、折りたたむか）。
    fn view_key(&self) -> (Layout, bool) {
        let session = self.session.borrow();
        let layout = if self.narrow.get() {
            Layout::Unified
        } else {
            session.layout()
        };
        (layout, session.folding())
    }

    /// 幅が狭いために、利用者が選んだ Side by Side の代わりに Unified で出しているか。
    fn narrow_shown(&self) -> bool {
        self.narrow.get() && self.session.borrow().layout() == Layout::SideBySide
    }

    /// 実際に出している表示の形（表示メニューの印とヘッダーの選択に使う）。
    pub(crate) fn displayed_view_mode(&self) -> ViewMode {
        match self.view_key().0 {
            Layout::Unified => ViewMode::Unified,
            Layout::SideBySide => ViewMode::SideBySide,
        }
    }

    /// 表示の版を進める。計算中の結果は、届いたときに今の指定で射影し直される。
    fn bump_view_version(&self) {
        self.view_version.set(self.view_version.get() + 1);
    }

    /// 入力ペインの文字が変わった。`NSTextStorage` が編集を処理している途中に呼ばれるので、
    /// AppKit は呼ばず、位置の対応だけを更新し、行番号の索引に古い印を付ける
    /// （`at` から `removed` 文字を `inserted` 文字に置き換えた）。
    pub(crate) fn input_edited(&self, side: Side, at: usize, removed: usize, inserted: usize) {
        let pending = &self.highlight.pending[slot(side)];
        let mut window = pending.get();
        window.record(at, removed, inserted);
        pending.set(window);
        let input = self.input_pane(side);
        input.pane.painter.record_edit(at, removed, inserted);
        input.pane.view.record_unicode_edit(at, removed, inserted);
        input.gutter.mark_stale();
    }

    /// ハイライトの言語を替える。`None` は Plain Text。
    pub(crate) fn set_language(&self, language: Option<Language>) {
        self.run(Command::SetLanguage(language), &[]);
    }

    /// `side` の全文を、ペーストボードの文字列で置き換える（貼り付けて置換。設計書 6 章の 7）。
    /// 改行は LF にし、その側の改行コードを貼った文字列の多い方に合わせる。文字列がなければ何もしない。
    /// 大きな文字列は確かめてから貼る（設計書 6 章の 5）。
    pub(crate) fn paste_replace(&self, side: Side, pasteboard: &NSPasteboard) {
        if !crate::large_paste::confirm(self.window.mtm(), pasteboard) {
            return;
        }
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

    /// キーボードの入力を受けている差分ペイン。
    fn focused_diff(&self) -> Option<Side> {
        let responder = self.window.firstResponder()?;
        let responder: &AnyObject = &responder;
        SIDES.into_iter().find(|&side| {
            let view: &AnyObject = &self.diff_pane(side).pane.view;
            std::ptr::eq(view, responder)
        })
    }

    /// 今の文字の書式。
    fn style(&self) -> Rc<TextStyle> {
        Rc::clone(&self.style.borrow())
    }

    /// 文字の大きさ・タブ幅・折り返しが変わった（設計書 13 章の表示メニュー、9 章のツールバー）。
    /// 書式が変わったときだけ、4 枚のペインと行番号の書式を差し替える（全文の書式を付け直すので、
    /// 折り返しだけの切り替えでは行わない）。折り返しは入力ペインだけに効かせる。
    fn relayout(&self) {
        let options = *self.session.borrow().options();
        let new = Rc::new(style_for(&options));
        if !self.style.borrow().same_as(&new) {
            let old = self.style.replace(Rc::clone(&new));
            for side in SIDES {
                self.input_pane(side).restyle(&old, &new);
            }
            // 差分ペインはそれぞれ見えていた段を保ち、最後に右を左に合わせる。途中で同期が走ると、
            // まだ古い寸法の相手を新しい寸法で動かしてしまうので止めておく。
            let syncing = self.syncing.replace(true);
            for side in SIDES {
                self.diff_pane(side).restyle(&old, &new);
            }
            self.syncing.set(syncing);
            self.sync_scroll(Side::Original);
            self.refresh_overview_scale();
        }
        for side in SIDES {
            self.input_pane(side).set_wrap(options.word_wrap);
        }
    }

    /// 入力ペインの字下げの設定（タブ幅と、字下げに空白を使うか）。
    pub(crate) fn indent_options(&self) -> IndentOptions {
        let session = self.session.borrow();
        let options = session.options();
        IndentOptions {
            tab_size: options.tab_size,
            insert_spaces: options.insert_spaces,
        }
    }

    /// 文字を大きく / 小さくできるか（表示メニューの項目を選べるか）。
    pub(crate) fn can_resize_font(&self, larger: bool) -> bool {
        let size = self.session.borrow().options().font_size;
        if larger {
            size < FONT_SIZE_MAX
        } else {
            size > FONT_SIZE_MIN
        }
    }

    /// 文字の大きさが標準か。
    pub(crate) fn has_default_font_size(&self) -> bool {
        self.session.borrow().options().font_size == self.default_font_size.get()
    }

    /// 表示 > 文字を大きく / 小さく / 標準の大きさ。`None` は標準。
    pub(crate) fn resize_font(&self, larger: Option<bool>) {
        let command = match larger {
            Some(true) => Command::LargerFont,
            Some(false) => Command::SmallerFont,
            None => Command::SetFontSize(self.default_font_size.get()),
        };
        self.run(command, &[]);
    }

    /// ステータスバーで、文字の大きさ・空白文字の表示・インデントを変えた。現行のフッターと同じく、
    /// 今の比較だけを変えて保存しない。
    pub(crate) fn change_option(&self, command: Command) {
        self.run(command, &[]);
    }

    /// 設定ウィンドウで既定値を変えた。`commands` は今のセッションに及ぼす変更（core の
    /// `Settings::change`）。
    pub(crate) fn apply_changed_default(&self, defaults: &Defaults, commands: &[Command]) {
        self.default_font_size.set(defaults.options.font_size);
        for &command in commands {
            self.run(command, &[]);
        }
        // 改行コードの変更は取り消せる（入力ペインの上のバーで選んだときと同じ）。ほかの変更は積まない。
        self.name_undo("改行コードの変更");
    }

    /// 差分パネルの畳み方。仕切りの位置から読むので、利用者が仕切りを動かして畳んだときも合う。
    pub(crate) fn panel_layout(&self) -> PanelLayout {
        let subviews = self.panels.subviews();
        let height = |index| {
            subviews
                .iter()
                .nth(index)
                .map(|view| view.frame().size.height)
        };
        // 最小化しても差分パネルのヘッダーは残すので、ヘッダーの高さまで縮んだら畳んだとみなす。
        if height(1).is_some_and(|height| height < DIFF_HEADER_HEIGHT + 1.0) {
            PanelLayout::DiffMinimized
        } else if height(0).is_some_and(|height| height < 1.0) {
            PanelLayout::DiffMaximized
        } else {
            PanelLayout::Split
        }
    }

    /// 表示 > 差分パネルを最小化（設計書 9 章）。ヘッダーだけを残して畳む（現行と同じく、ヘッダーの
    /// ボタンで戻せる）。最小化しているなら元の高さに戻す。
    pub(crate) fn toggle_diff_minimized(&self) {
        if self.panel_layout() == PanelLayout::DiffMinimized {
            self.restore_panels();
            return;
        }
        self.remember_diff_height();
        let thickness = self.panels.dividerThickness();
        self.place_panels_divider(self.panels.frame().size.height - thickness - DIFF_HEADER_HEIGHT);
        // 畳んだペインにキーボードの入力を残さない。
        if self.focused_diff().is_some() {
            self.window.makeFirstResponder(Some(&self.before.pane.view));
        }
    }

    /// 表示 > 差分を最大化（設計書 9 章）。入力側を畳む。最大化しているなら元の高さに戻す。
    pub(crate) fn toggle_diff_maximized(&self) {
        if self.panel_layout() == PanelLayout::DiffMaximized {
            self.restore_panels();
            return;
        }
        self.remember_diff_height();
        self.place_panels_divider(0.0);
        if self.focused_input().is_some() {
            self.window
                .makeFirstResponder(Some(&self.modified.pane.view));
        }
    }

    /// ツールバーのテーマのポップアップに、`tag`（`chrome::THEMES` の添字）の項目を選んだ状態で出す。
    pub(crate) fn show_theme(&self, tag: isize) {
        self.toolbar.show_theme(tag);
    }

    /// ウィンドウ > Before へ移動 / After へ移動 / 差分へ移動（設計書 9 章）。移る先のペインを畳んで
    /// いれば元の高さに戻してから、キーボードの入力を移す。カーソルの位置は変えない。
    pub(crate) fn focus_pane(&self, target: FocusTarget) {
        let (collapsed, view) = match target {
            FocusTarget::Input(side) => {
                (PanelLayout::DiffMaximized, &self.input_pane(side).pane.view)
            }
            FocusTarget::Diff => (
                PanelLayout::DiffMinimized,
                &self.diff_pane(self.diff_focus_side()).pane.view,
            ),
        };
        if self.panel_layout() == collapsed {
            self.restore_panels();
        }
        self.window.makeFirstResponder(Some(view));
    }

    /// 「差分へ移動」で入力を移す差分ペイン。差分ペインにいればそのまま、左右に並べているなら入力
    /// ペインと同じ側、それ以外は右（変更後。Unified で残る側）。
    fn diff_focus_side(&self) -> Side {
        if let Some(side) = self.focused_diff() {
            return side;
        }
        let side_by_side = !self.original.pane.scroll.isHidden();
        if side_by_side && self.focused_input() == Some(Side::Original) {
            Side::Original
        } else {
            Side::Modified
        }
    }

    /// 畳む前の差分パネルの高さを覚える。どちらかを畳んでいるときは、畳む前の値を残す。
    fn remember_diff_height(&self) {
        if self.panel_layout() != PanelLayout::Split {
            return;
        }
        if let Some(diffs) = self.panels.subviews().lastObject() {
            self.diff_panel_height.set(diffs.frame().size.height);
        }
    }

    /// 差分パネルを、畳む前の高さに戻す。ウィンドウが縮んで入らないときは、入る高さまでにする。
    fn restore_panels(&self) {
        let available = self.panels.frame().size.height - self.panels.dividerThickness();
        let height = self.diff_panel_height.get().min(available);
        self.place_panels_divider(available - height);
    }

    /// 上下の分割の区切りを、上から `position` の位置に置く。最小化・最大化・復元は、利用者のドラッグの
    /// 範囲の外に置くので、デリゲートの制限を外す。
    fn place_panels_divider(&self, position: f64) {
        let [panels, _] = &self.split_delegates;
        panels.place_divider(&self.panels, position);
    }

    /// 表示中の差分に変更があるか（次の変更 / 前の変更を選べるか）。
    pub(crate) fn has_changes(&self) -> bool {
        !self.navigation.borrow().hunks.is_empty()
    }

    /// 次の変更 / 前の変更（設計書 13 章）。差分ペインのカーソルを変更のまとまりの先頭の行へ移して
    /// スクロールし、VoiceOver に「変更 2/5: 削除 2 行、追加 3 行」のように読み上げさせる。
    ///
    /// 動かすのはキーボードの入力を受けている差分ペインで、どちらでもなければ右（変更後）にする。
    /// その側に行のないまとまりでは、すき間の直後の行にカーソルを置く。
    pub(crate) fn go_to_change(&self, direction: Direction) {
        // 最小化した差分パネルでは移った先が見えないので、元の高さに戻す。
        if self.panel_layout() == PanelLayout::DiffMinimized {
            self.restore_panels();
        }
        let side = self.focused_diff().unwrap_or(Side::Modified);
        let pane = self.diff_pane(side);
        let caret = pane.pane.view.selectedRange().location;
        let render = pane.layout.render();
        // AppKit を呼ぶ前に借用を手放す。
        let target = {
            let navigation = self.navigation.borrow();
            let from = match navigation.last {
                Some(mark) if mark.side == side && mark.location == caret => {
                    Anchor::Hunk(mark.hunk)
                }
                _ => Anchor::Row(render.model.row_of_line(render.index.line_of_offset(caret))),
            };
            step(&navigation.hunks, from, direction).and_then(|index| {
                let text = announcement(&navigation.hunks, index)?;
                Some((index, navigation.hunks.get(index)?.clone(), text))
            })
        };
        let Some((index, hunk, text)) = target else {
            return;
        };
        let line = hunk.start(side);
        // 末尾の後ろへの追加では、行のない側のすき間が最後の行の後ろにあるので、末尾に置く。
        let location = if line > render.index.line_count() {
            render.index.text_len()
        } else {
            render.index.line_start(line)
        };
        pane.pane.view.setSelectedRange(NSRange::new(location, 0));
        self.window.makeFirstResponder(Some(&pane.pane.view));
        pane.reveal_row(hunk.top_row);
        self.navigation.borrow_mut().last = Some(NavigationMark {
            hunk: index,
            side,
            location,
        });
        ffi::appkit::announce(&self.window, &text);
        cfg_select! {
            feature = "e2e-driver" => { crate::e2e::announced(&text); }
            _ => {}
        }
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
        let previous_view = self.view_key();
        // 依頼を実行する間は借用を持たない（置き換えの途中で、デリゲートから入力の変更が届く）。
        let effects = self.session.borrow_mut().apply(command);
        // 表示の形か折りたたみの有無が変わったら版を進め、計算中の結果を今の指定で射影させる。
        if self.view_key() != previous_view {
            self.bump_view_version();
        }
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
                Effect::Recompact => {
                    self.submit_compact();
                    cfg_select! {
                        feature = "e2e-driver" => { crate::e2e::submitted(self); }
                        _ => {}
                    }
                }
                Effect::Reproject => self.reproject_shown(),
                Effect::Rehighlight => self.rehighlight(),
                Effect::Relayout => self.relayout(),
                Effect::Redraw => self.redraw_marks(),
            }
        }
        // メニュー以外（取り消し・バー・ツールバー）から変わった設定も、部品の表示に写す。
        self.show_settings();
    }

    /// session の設定を、バー・ステータスバー・ツールバーの部品に写す。
    fn show_settings(&self) {
        let session = self.session.borrow();
        for side in SIDES {
            self.input_pane(side).bar.show_eol(session.eol(side));
        }
        self.status_bar.show_language(session.language());
        self.status_bar.show_options(session.options());
        self.toolbar
            .show_ignore_whitespace(session.options().ignore_whitespace);
        self.toolbar.show_word_wrap(session.options().word_wrap);
        let compact = session.compact();
        self.diff_header.show_compact(compact);
        drop(session);
        // 幅が狭いときに Side by Side を押しても Unified のままなので、選択は実際の表示に戻す。
        self.diff_header
            .show_layout(self.view_key().0, self.narrow_shown());
        self.show_overview_ruler(!compact);
    }

    /// overview ruler を出すか隠す（Monaco は Compact では出さない）。隠したら、差分ペインに全体の幅を渡す。
    fn show_overview_ruler(&self, shown: bool) {
        if self.overview.isHidden() != shown {
            return;
        }
        let body = self.diff_body_width();
        self.overview.setHidden(!shown);
        let mut frame = self.diff_split.frame();
        frame.size.width = body - self.overview_width();
        self.diff_split.setFrame(frame);
        if shown {
            self.refresh_overview_scroll();
        }
    }

    /// overview ruler の幅（隠していれば 0）。
    fn overview_width(&self) -> f64 {
        if self.overview.isHidden() {
            0.0
        } else {
            OVERVIEW_WIDTH
        }
    }

    /// 差分ペインと overview ruler を並べた全体の幅。
    fn diff_body_width(&self) -> f64 {
        self.diff_split.frame().size.width + self.overview_width()
    }

    /// overview ruler の帯を、表示中の射影の変更のまとまりに差し替える。
    fn show_overview(&self, spans: Vec<OverviewSpan>) {
        self.overview.overview().set_spans(&self.overview, spans);
        self.refresh_overview_scale();
    }

    /// overview ruler の寸法を、変更後の側の差分ペインに合わせる。
    ///
    /// 文書の高さは段の数から求める。連続レイアウトではビューの高さがレイアウトした所までしかないため。
    /// 段の高さはすき間の段も含めてそろっている（左右の段をそろえる取り決め）。上下の余白は
    /// テキストコンテナの余白で、端のすき間は段に入っている。
    fn refresh_overview_scale(&self) {
        let pane = &self.modified;
        let row_height = self.style().metrics.height;
        let inset = pane.pane.view.textContainerInset().height;
        let rows = pane.layout.render().model.total_rows();
        self.overview.overview().set_scale(
            &self.overview,
            RowScale {
                row_height,
                top_inset: inset,
                content_height: f64::from(rows).mul_add(row_height, 2.0 * inset),
            },
        );
        self.refresh_overview_scroll();
    }

    /// overview ruler のつまみを、変更後の側の差分ペインの表示に合わせる。
    fn refresh_overview_scroll(&self) {
        let clip = self.modified.pane.scroll.contentView().bounds();
        self.overview
            .overview()
            .set_scroll(clip.size.height, clip.origin.y);
    }

    /// overview ruler の上で押した・ドラッグした。変更後の側の差分ペインの上端の y を `scroll_top` にする。
    /// 左右の同期はスクロールの通知で走る。
    pub(crate) fn overview_scroll_to(&self, scroll_top: f64) {
        let scale = self.overview.overview().scale();
        if scale.row_height <= 0.0 {
            return;
        }
        let pane = &self.modified;
        // 上の余白の中では段が負になる。段と y の変換は 0 段目の行から線形に延ばすので、そのまま渡せる。
        let row = (scroll_top - scale.top_inset) / scale.row_height;
        let left = gutter::text_left(&pane.pane.scroll);
        pane.scroll_to_row(row, left);
    }

    /// overview ruler の上のホイールは、変更後の側の差分ペインに渡す（Monaco と同じ）。
    pub(crate) fn overview_wheel(&self, event: &NSEvent) {
        self.modified.pane.scroll.scrollWheel(event);
    }

    /// 分割ビューの大きさが変わった。畳み方のボタンの絵を合わせ、差分パネルの幅で表示の形を決め直す。
    fn panels_resized(&self) {
        self.diff_header.show_panel(self.panel_layout());
        // Monaco は差分エディタの全体の幅（帯を含む）で決める。
        let width = self.diff_body_width();
        self.refresh_overview_scroll();
        // 画面読み上げの使用中は切り替えない（Monaco と同じ）。読み上げの判定は幅が狭いときだけ問い合わせる。
        let narrow = width <= NARROW_WIDTH && !ffi::controls::voice_over_enabled();
        if self.narrow.replace(narrow) == narrow {
            return;
        }
        // 版はすぐに進め、計算中の結果が古い表示の形で出ないようにする。分割ビューが大きさを変えている
        // 途中なので、左のペインを隠す・出す（分割ビューの配置し直し）のは次の実行ループで行う。
        self.bump_view_version();
        DispatchQueue::main().exec_async(|| {
            ffi::guarded("幅による表示の形の切り替え", || {
                with_current(Self::width_changed);
            });
        });
    }

    /// 幅による表示の形の切り替えを、表示とヘッダーとステータスバーに写す。
    fn width_changed(&self) {
        self.reproject_shown();
        self.show_settings();
        self.refresh_status();
    }

    /// 入力ペインの上のバーで、その側の改行コードを選んだ。取り消せる。
    pub(crate) fn select_eol(&self, side: Side, eol: Eol) {
        self.set_eol(side, eol);
        self.name_undo("改行コードの変更");
    }

    /// ツールバーの空白無視を切り替える（行頭と行末の空白の違いを無視して計算し直す）。
    pub(crate) fn toggle_ignore_whitespace(&self) {
        let on = self.session.borrow().options().ignore_whitespace;
        self.run(Command::SetIgnoreWhitespace(!on), &[]);
    }

    /// ツールバーの折り返しを切り替える（入力ペインの長い行を折り返す）。
    pub(crate) fn toggle_word_wrap(&self) {
        let on = self.session.borrow().options().word_wrap;
        self.run(Command::SetWordWrap(!on), &[]);
    }

    /// Compact を切り替える（表示 > Compact と、差分パネルのヘッダーのチェックボックス）。
    pub(crate) fn toggle_compact(&self) {
        let on = self.session.borrow().compact();
        self.run(Command::SetCompact(!on), &[]);
    }

    /// Compact で表示しているか（表示メニューの印）。
    pub(crate) fn compact(&self) -> bool {
        self.session.borrow().compact()
    }

    /// 表示の形（Unified / Side by Side）を変える。差分は計算し直さずに射影し直す。
    pub(crate) fn set_view_mode(&self, mode: ViewMode) {
        self.run(Command::SetViewMode(mode), &[]);
    }

    /// 入力の変換の状態が変わったかもしれない（変換中は差分に送らない）。
    pub(crate) fn composition_changed(&self) {
        self.refresh_status();
        // 変換中の文字も行数に入れる。編集のなかった側は索引が新しいままなので、作り直さない。
        for side in SIDES {
            self.input_pane(side).gutter.text_changed(None);
        }
    }

    /// ステータスバーに、差分の統計と状態を写す。
    fn refresh_status(&self) {
        let composing = SIDES
            .into_iter()
            .any(|side| self.input_pane(side).pane.view.hasMarkedText());
        let stale_for = self
            .diff_status
            .stale_since
            .get()
            .map(|since| since.elapsed());
        let narrow = self.narrow_shown();
        self.status_bar.show_status(
            DiffStatus::new(composing, stale_for, self.diff_status.simplified.get())
                .or_compact_simplified(self.diff_status.coarse_compact.get())
                .or_narrow(narrow),
        );
    }

    /// 表示中の差分が今の入力より古くなったかを記録する。古くなったら、`UPDATING_AFTER` の後に
    /// 「差分を更新中…」を出すかを確かめる。
    fn note_staleness(&self) {
        let stale = self.displayed.get() < self.submitted.get();
        let since = &self.diff_status.stale_since;
        match (stale, since.get()) {
            (false, _) => since.set(None),
            (true, None) => {
                since.set(Some(Instant::now()));
                self.schedule_status_check(UPDATING_AFTER);
            }
            (true, Some(_)) => {}
        }
    }

    fn schedule_status_check(&self, delay: Duration) {
        if self.diff_status.check_scheduled.replace(true) {
            return;
        }
        let Ok(when) = dispatch2::DispatchTime::try_from(delay) else {
            return;
        };
        let scheduled = DispatchQueue::main().after(when, || {
            ffi::guarded("差分の状態の確かめ", || {
                with_current(Self::status_check_due);
            });
        });
        if let Err(error) = scheduled {
            self.diff_status.check_scheduled.set(false);
            crate::diag::log!("差分の状態の確かめを予約できなかった: {error:?}");
        }
    }

    fn status_check_due(&self) {
        self.diff_status.check_scheduled.set(false);
        self.refresh_status();
        // 確かめを予約した後に古くなり直したなら、その時刻から数え直す。
        if let Some(since) = self.diff_status.stale_since.get()
            && let Some(remaining) = UPDATING_AFTER.checked_sub(since.elapsed())
            && !remaining.is_zero()
        {
            self.schedule_status_check(remaining);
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
        let replacement = ffi::appkit::attributed_string(units, &self.style().attributes);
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
        cfg_select! {
            feature = "e2e-driver" => { crate::e2e::highlight_submitted(); }
            _ => {}
        }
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
        self.repaint_diff_for(side);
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

    /// 差分ペインに最新の結果を当てる。差分ペインのテキストは、表示中の差分の世代の入力か、
    /// それを射影したもの（Unified と折りたたみ）。射影したペインは、表示行から元の行へ引き直す。
    fn paint_diff(&self, pane_side: Side) {
        let pane = self.diff_pane(pane_side);
        let render = pane.layout.render();
        let styles = match &render.sources {
            None => self.latest_highlight(pane_side).map(|result| {
                let window = EditWindow::between(&result.text, &render.text);
                PaneStyles::new(result, window)
            }),
            Some(lines) => {
                let shown = self.shown.borrow();
                let Some(shown) = shown.as_ref() else {
                    return;
                };
                let texts = [&shown.original, &shown.modified];
                let sides = SIDES.map(|side| {
                    self.latest_highlight(side).map(|result| {
                        let window = EditWindow::between(&result.text, &texts[slot(side)].text);
                        (result, window)
                    })
                });
                sides.iter().any(Option::is_some).then(|| {
                    let map = ProjectedSources {
                        lines: Arc::clone(lines),
                        pane: Arc::clone(&render.index),
                        sides: texts.map(|text| Arc::clone(&text.index)),
                    };
                    PaneStyles::projected(map, sides)
                })
            }
        };
        if let Some(styles) = styles {
            pane.pane.repaint(Some(styles));
        }
    }

    /// `side` のハイライトが届いた。その側の行を出している差分ペインに当て直す（Unified では
    /// 右のペインが両側の行を出す）。
    fn repaint_diff_for(&self, side: Side) {
        if self.unified_shown() {
            self.paint_diff(Side::Modified);
        } else {
            self.paint_diff(side);
        }
    }

    fn latest_highlight(&self, side: Side) -> Option<HighlightResult> {
        self.highlight.latest.borrow()[slot(side)].clone()
    }

    /// 空白・制御文字・Unicode の印の設定が変わった。検出の設定が変わったなら前の結果の枠を消して
    /// 調べ直し、どの場合も 4 枚のペインを描き直す。
    fn redraw_marks(&self) {
        let (options, render_whitespace) = {
            let session = self.session.borrow();
            let options = session.options();
            (options.unicode_highlight, options.render_whitespace)
        };
        for side in SIDES {
            self.diff_pane(side)
                .layout
                .set_render_whitespace(render_whitespace);
        }
        let stale = self
            .unicode
            .latest
            .borrow()
            .iter()
            .flatten()
            .any(|scan| scan.options != options);
        if stale {
            *self.unicode.latest.borrow_mut() = [None, None];
            for side in SIDES {
                self.input_pane(side).pane.view.set_unicode_marks(None);
                self.diff_pane(side).pane.view.set_unicode_marks(None);
                self.input_pane(side).bar.show_crowded(None);
            }
            self.submit_unicode();
        }
        for side in SIDES {
            for view in [
                &self.input_pane(side).pane.view,
                &self.diff_pane(side).pane.view,
            ] {
                view.setNeedsDisplayInRect(view.visibleRect());
            }
        }
    }

    /// 今の入力を検出のワーカーに送る。変わっていない側は、ワーカーが調べ直さない。
    fn submit_unicode(&self) {
        let options = self.session.borrow().options().unicode_highlight;
        let texts = self.texts.borrow();
        let request = UnicodeRequest {
            texts: [Arc::clone(&texts.original), Arc::clone(&texts.modified)],
            options,
        };
        drop(texts);
        self.unicode.worker.submit(request);
    }

    /// ワーカーの検出の結果をメインスレッドで受け取る。
    fn unicode_received(&self, scan: UnicodeScan) {
        // 設定を変えた後に届いた、前の設定の結果は使わない。
        if scan.options != self.session.borrow().options().unicode_highlight {
            return;
        }
        let side = scan.side;
        self.unicode.latest.borrow_mut()[slot(side)] = Some(scan);
        self.mark_input(side);
        if self.unified_shown() {
            self.mark_diff(Side::Modified);
        } else {
            self.mark_diff(side);
        }
        self.input_pane(side)
            .bar
            .show_crowded(self.latest_unicode(side).and_then(|scan| scan.crowded));
    }

    fn latest_unicode(&self, side: Side) -> Option<UnicodeScan> {
        self.unicode.latest.borrow()[slot(side)].clone()
    }

    /// 入力ペインに最新の検出の結果を当てる。位置の対応はハイライトの色と同じく作る（`paint_input`）。
    fn mark_input(&self, side: Side) {
        let Some(scan) = self.latest_unicode(side) else {
            return;
        };
        let submitted = {
            let texts = self.texts.borrow();
            Arc::clone(match side {
                Side::Original => &texts.original,
                Side::Modified => &texts.modified,
            })
        };
        let window = EditWindow::between(&scan.text, &submitted)
            .then(self.highlight.pending[slot(side)].get());
        self.input_pane(side)
            .pane
            .view
            .set_unicode_marks(Some(PaneMarks::direct(scan, window)));
    }

    /// 差分ペインに最新の検出の結果を当てる。射影したペインは、表示行から元の行へ引き直す
    /// （`paint_diff` と同じ）。
    fn mark_diff(&self, pane_side: Side) {
        let pane = self.diff_pane(pane_side);
        let render = pane.layout.render();
        let marks = match &render.sources {
            None => self.latest_unicode(pane_side).map(|scan| {
                let window = EditWindow::between(&scan.text, &render.text);
                PaneMarks::direct(scan, window)
            }),
            Some(lines) => {
                let shown = self.shown.borrow();
                let Some(shown) = shown.as_ref() else {
                    return;
                };
                let texts = [&shown.original, &shown.modified];
                let sides = SIDES.map(|side| {
                    self.latest_unicode(side).map(|scan| {
                        let window = EditWindow::between(&scan.text, &texts[slot(side)].text);
                        (scan, window)
                    })
                });
                sides.iter().any(Option::is_some).then(|| {
                    let map = ProjectedSources {
                        lines: Arc::clone(lines),
                        pane: Arc::clone(&render.index),
                        sides: texts.map(|text| Arc::clone(&text.index)),
                    };
                    PaneMarks::projected(map, sides)
                })
            }
        };
        if marks.is_some() {
            pane.pane.view.set_unicode_marks(marks);
        }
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
    fn receive(&self, delivery: Delivery<DiffResult>) {
        let Delivery { generation, result } = delivery;
        // 結果は世代の順に届くが、表示中より古い結果では差し替えない（設計書 6 章の 3）。
        if generation <= self.displayed.get() {
            return;
        }
        self.displayed.set(generation);
        // 届いた結果がまだ古くても、古さはここから数え直す。結果が届き続けている間は表示が進んで
        // いるので、「差分を更新中…」は出さない。
        self.diff_status.stale_since.set(None);
        self.note_staleness();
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
                self.refresh_status();
            }
        }
    }

    fn apply(&self, generation: Generation, output: DiffResult) -> ApplyReport {
        let started = Instant::now();
        let DiffResult {
            original,
            modified,
            diff,
            options,
            compact,
            regions,
            projection,
            spec_version,
            stats,
            hit_timeout,
            timings,
        } = output;
        // 計算の間に表示の形や折りたたみを変えていたら、届いた差分から今の指定で射影し直す
        // （そのまま出すと、利用者の操作が元に戻って見える）。
        let (regions, projection) = if spec_version == self.view_version.get() {
            (regions, projection)
        } else {
            reproject(
                &diff,
                &original,
                &modified,
                &self.view_spec(),
                compact.as_deref(),
            )
        };
        let coarse_compact = compact
            .as_deref()
            .is_some_and(|ranges| ranges.coarse_char_changes > 0);
        *self.shown.borrow_mut() = Some(ShownDiff {
            original,
            modified,
            diff,
            options,
            compact,
            regions,
            folding: self.view_key().1,
        });
        let redrawn = self.show_projection(projection);
        self.diff_status.simplified.set(hit_timeout);
        self.diff_status.coarse_compact.set(coarse_compact);
        self.status_bar.show_stats(Some(stats));
        self.refresh_status();
        ApplyReport {
            generation,
            core: timings,
            replace: started.elapsed(),
            redrawn,
            hit_timeout,
        }
    }

    /// 射影した結果を差分ペインに出す。描き直しを頼んだペインを返す（左, 右）。
    fn show_projection(&self, projection: Projection) -> [bool; 2] {
        let spans = overview_spans(&projection);
        let Projection {
            layout,
            original,
            modified,
            hunks,
        } = projection;
        // 表示の形を変えたときは、ペインのテキストの作りが変わるので、行の対応で選択と上端を写さない。
        let same_layout = self.unified_shown() == (layout == Layout::Unified);
        self.set_diff_layout(layout);
        let style = self.style();
        let left = original.map(|pane| {
            self.original
                .show(PaneRender::projected(pane, layout), &style, same_layout)
        });
        let right =
            self.modified
                .show(PaneRender::projected(modified, layout), &style, same_layout);
        // ハイライトの結果は入力の版で持つので、新しい表示との位置の対応を作り直す。
        if layout == Layout::SideBySide {
            self.paint_diff(Side::Original);
            self.mark_diff(Side::Original);
        }
        self.paint_diff(Side::Modified);
        self.mark_diff(Side::Modified);
        // 表示していた行が上に足した行やすき間で押し下がらないよう、上端を写した段へスクロールする
        // （設計書 4 章）。片側だけテキストが変わったときは、変わらなかった側で写す（その側の行が動かない）。
        let (side, top) = match left {
            Some(left) if !left.text_changed || right.text_changed => (Side::Original, left.top),
            _ => (Side::Modified, right.top),
        };
        if let Some(top) = top.filter(|top| top.moved) {
            let pane = self.diff_pane(side);
            pane.scroll_to_row(top.row, gutter::text_left(&pane.pane.scroll));
        }
        // 行数やすき間が変わると、同じ y に来る段が左右でずれるので、写した側に合わせ直す。
        self.sync_scroll(side);
        // 前の世代で置いたカーソルの位置は、新しいまとまりの並びとは対応しない。
        *self.navigation.borrow_mut() = Navigation { hunks, last: None };
        self.show_overview(spans);
        [left.is_some_and(|left| left.redrawn), right.redrawn]
    }

    /// 差分パネルを、左右に並べるか（Side by Side）、右の 1 枚にするか（Unified）。
    fn set_diff_layout(&self, layout: Layout) {
        let unified = layout == Layout::Unified;
        let left = &self.original.pane.scroll;
        if left.isHidden() == unified {
            return;
        }
        // 隠すペインにキーボードの入力があれば、残る右へ移す。
        if unified && self.focused_diff() == Some(Side::Original) {
            self.window
                .makeFirstResponder(Some(&self.modified.pane.view));
        }
        // NSSplitView は隠したペインを畳んだものとして並べ、残りに幅を渡す。
        left.setHidden(unified);
        self.diff_split.adjustSubviews();
        if !unified {
            let width = self.diff_split.bounds().size.width;
            self.diff_split.setPosition_ofDividerAtIndex(width / 2.0, 0);
        }
    }

    /// Unified を出しているか。
    fn unified_shown(&self) -> bool {
        self.original.pane.scroll.isHidden()
    }

    /// 表示の形か折りたたみの有無を変えた。差分は計算し直さず、表示中の差分から射影し直す。
    fn reproject_shown(&self) {
        let projection = {
            let mut shown = self.shown.borrow_mut();
            let Some(shown) = shown.as_mut() else {
                return;
            };
            let (layout, folding) = self.view_key();
            // 折りたたみを続けるなら、開いた範囲はそのまま使う。
            if folding == shown.folding {
                project(
                    &shown.diff,
                    &shown.original,
                    &shown.modified,
                    layout,
                    &shown.regions,
                    shown.compact.as_deref(),
                )
            } else {
                let spec = ViewSpec {
                    layout,
                    folding,
                    compact: shown.compact.is_some(),
                    previous: None,
                    version: self.view_version.get(),
                };
                let (regions, projection) = reproject(
                    &shown.diff,
                    &shown.original,
                    &shown.modified,
                    &spec,
                    shown.compact.as_deref(),
                );
                shown.regions = regions;
                shown.folding = folding;
                projection
            }
        };
        self.show_projection(projection);
    }

    /// 折りたたみの範囲を変えて、射影し直す。`change` は範囲の並びを書き換え、変えたら真を返す。
    fn change_folds(&self, change: impl FnOnce(&mut [UnchangedRegion]) -> bool) {
        let projection = {
            let mut shown = self.shown.borrow_mut();
            let Some(shown) = shown.as_mut() else {
                return;
            };
            let mut regions = shown.regions.to_vec();
            if !change(&mut regions) {
                return;
            }
            shown.regions = regions.into();
            project(
                &shown.diff,
                &shown.original,
                &shown.modified,
                self.view_key().0,
                &shown.regions,
                shown.compact.as_deref(),
            )
        };
        // 計算中の結果は、届いたときに今の範囲から射影し直させる。
        self.bump_view_version();
        self.show_projection(projection);
    }

    /// 帯（`region` 番目の範囲）を押した。上下から 3 行ずつ開く（設計書 4 章）。
    fn reveal_fold(&self, region: u32) {
        self.change_folds(|regions| {
            let Some(region) = usize::try_from(region)
                .ok()
                .and_then(|index| regions.get_mut(index))
            else {
                return false;
            };
            region.show_more_above(REVEAL_LINES);
            region.show_more_below(REVEAL_LINES);
            true
        });
    }

    /// 表示 > すべて展開。
    pub(crate) fn expand_all_folds(&self) {
        self.change_folds(|regions| {
            let folded = regions.iter().any(|region| region.hidden_count() > 0);
            regions.iter_mut().for_each(UnchangedRegion::show_all);
            folded
        });
    }

    /// 表示 > 折りたたみを展開。キーボードの入力を受けている差分ペインのカーソルに最も近い帯の
    /// 範囲を、すべて開く（キーボードで何度も押さずに済むように）。
    pub(crate) fn expand_fold_at_caret(&self) {
        let side = self.focused_diff().unwrap_or(Side::Modified);
        let pane = self.diff_pane(side);
        let caret = pane.pane.view.selectedRange().location;
        let render = pane.layout.render();
        let row = render.model.row_of_line(render.index.line_of_offset(caret));
        let nearest = render
            .model
            .folds()
            .min_by_key(|&(before, _)| row.abs_diff(render.model.row_of_line(before) - 1))
            .map(|(_, fold)| fold.region);
        let Some(region) = nearest else {
            return;
        };
        self.change_folds(|regions| {
            let Some(region) = usize::try_from(region)
                .ok()
                .and_then(|index| regions.get_mut(index))
            else {
                return false;
            };
            region.show_all();
            true
        });
    }

    /// 折りたたんだ帯があるか（メニューの項目を選べるか）。
    pub(crate) fn has_folds(&self) -> bool {
        self.shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| shown.regions.iter().any(|region| region.hidden_count() > 0))
    }

    /// 差分ペインのテキストビュー `view` の `point`（ウィンドウの座標）が帯の上なら、その帯を開いて
    /// 真を返す。
    pub(crate) fn fold_band_clicked(&self, view: &NSTextView, point: NSPoint) -> bool {
        let Some(pane) = SIDES
            .into_iter()
            .map(|side| self.diff_pane(side))
            .find(|pane| {
                let pane_view: &NSTextView = &pane.pane.view;
                std::ptr::eq(pane_view, view)
            })
        else {
            return false;
        };
        let point = view.convertPoint_fromView(point, None);
        let Some(Some((_, fold))) = pane.with_geometry(|geometry| {
            let row = geometry.row_at_y(point.y).floor();
            // 段は 0 以上の整数に丸めてから引く（帯の段は整数）。
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "0 以上に丸めた段の小数部を捨てる。段の数は u32 に収まる"
            )]
            let row = row.max(0.0) as u32;
            geometry.render.model.fold_at_row(row)
        }) else {
            return false;
        };
        self.reveal_fold(fold.region);
        true
    }

    /// 動かした側の表示の上端の段を、相手側の同じ段に合わせる（設計書 4 章）。
    ///
    /// 左右の y の値をそのまま合わせると、非連続レイアウトの推定の高さが左右で違うときにずれる。
    /// 左右の段はそろっているので、段で合わせる。
    fn sync_scroll(&self, from: Side) {
        // Unified では相手（左）を隠している。相手をスクロールすると、相手の通知でここに戻ってくる。
        if self.unified_shown() || self.syncing.replace(true) {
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
        // ガターの幅は左右で違うことがあるので、原点ではなく本文の左端の位置で合わせる。
        let left = gutter::text_left(&source.pane.scroll);
        target.scroll_to_row(row, left);
    }
}

/// 台本が帯を押す位置の、本文の左端からの距離（pt）。帯の文言の上にする。
#[cfg(feature = "e2e-driver")]
const FOLD_BAND_PROBE_X: f64 = 20.0;

/// 計測の台本（`crate::e2e`）だけが使う操作。
#[cfg(feature = "e2e-driver")]
impl WindowController {
    /// 差分ペインの行番号のガター。
    pub(crate) fn diff_gutter(&self, side: Side) -> &GutterRuler {
        &self.diff_pane(side).gutter
    }

    /// 差分ペインのテキストビューと TextKit の部品。
    pub(crate) fn diff_text_pane(&self, side: Side) -> &TextPane {
        &self.diff_pane(side).pane
    }

    /// 左右とも、今の入力を今の設定で検出した結果が届いているか。
    pub(crate) fn unicode_settled(&self) -> bool {
        let texts = self.texts.borrow();
        let options = self.session.borrow().options().unicode_highlight;
        let latest = self.unicode.latest.borrow();
        [&texts.original, &texts.modified]
            .into_iter()
            .zip(latest.iter())
            .all(|(text, scan)| {
                scan.as_ref()
                    .is_some_and(|scan| Arc::ptr_eq(&scan.text, text) && scan.options == options)
            })
    }

    /// 差分ペインのスクロールビュー。
    pub(crate) fn diff_scroll(&self, side: Side) -> &NSScrollView {
        &self.diff_pane(side).pane.scroll
    }

    /// キーボードの入力を受けている差分ペイン。
    pub(crate) fn focused_diff_pane(&self) -> Option<Side> {
        self.focused_diff()
    }

    /// 差分ペインのカーソルの行（1 始まり）。カーソルが行の先頭になければ `None`。
    pub(crate) fn diff_caret_line(&self, side: Side) -> Option<u32> {
        let pane = self.diff_pane(side);
        let caret = pane.pane.view.selectedRange();
        let render = pane.layout.render();
        let line = render.index.line_of_offset(caret.location);
        (caret.length == 0 && render.index.line_start(line) == caret.location).then_some(line)
    }

    /// 差分ペインのカーソルを先頭に置き、キーボードの入力を受けさせる。
    pub(crate) fn focus_diff(&self, side: Side) {
        let view = &self.diff_pane(side).pane.view;
        view.setSelectedRange(NSRange::new(0, 0));
        self.window.makeFirstResponder(Some(view));
    }

    /// 差分ペインの表示の上端の段（小数）。
    pub(crate) fn diff_top_row(&self, side: Side) -> Option<f64> {
        self.diff_pane(side).top_row()
    }

    /// 差分ペイン `side` の表示の上端を段 `row` にする。横の位置は保つ。もう一方は境界の変化の通知で
    /// 合わせる。
    pub(crate) fn scroll_diff_to_row(&self, side: Side, row: f64) {
        let pane = self.diff_pane(side);
        pane.scroll_to_row(row, gutter::text_left(&pane.pane.scroll));
    }

    /// 差分ペインのテキスト。
    pub(crate) fn diff_storage(&self, side: Side) -> &NSTextStorage {
        &self.diff_pane(side).pane.storage
    }

    /// overview ruler。
    pub(crate) fn overview_view(&self) -> &OverviewView {
        &self.overview
    }

    /// 左右の差分ペインを並べた分割ビューの枠。
    pub(crate) fn diff_split_frame(&self) -> NSRect {
        self.diff_split.frame()
    }

    /// 差分ペインの文書の全体をレイアウトしたときの高さ（テキストビューの高さ）。
    pub(crate) fn diff_document_height(&self, side: Side) -> f64 {
        let pane = self.diff_pane(side);
        pane.layout
            .ensureLayoutForCharacterRange(NSRange::new(0, pane.pane.storage.length()));
        pane.pane.view.frame().size.height
    }

    /// 差分ペインの表示行 `line` の上端の y（文書の座標）。その行までレイアウトしてから読む。
    pub(crate) fn diff_line_y(&self, side: Side, line: u32) -> Option<f64> {
        let pane = self.diff_pane(side);
        let chars = pane.layout.render().chars_of_lines(&(line..line + 1));
        pane.layout.ensureLayoutForCharacterRange(chars);
        pane.with_geometry(|geometry| geometry.line_top(line))
    }

    /// 差分ペインの表示の上端の y と高さ。
    pub(crate) fn diff_clip(&self, side: Side) -> NSRect {
        self.diff_pane(side).pane.scroll.contentView().bounds()
    }

    /// 差分パネルの今の高さ。
    pub(crate) fn diff_panel_frame_height(&self) -> f64 {
        self.panels
            .subviews()
            .lastObject()
            .map_or(0.0, |diffs| diffs.frame().size.height)
    }

    /// 全ペインで共通の行の高さ。
    pub(crate) fn line_height(&self) -> f64 {
        self.style().metrics.height
    }

    /// 入力の文字に付けるフォント。
    pub(crate) fn input_font(&self) -> Retained<objc2_app_kit::NSFont> {
        self.style().font.clone()
    }

    /// 入力ペインの文字に付ける属性（フォント・色・段落の書式）。
    pub(crate) fn input_attributes(
        &self,
    ) -> Retained<objc2_foundation::NSDictionary<objc2_foundation::NSAttributedStringKey, AnyObject>>
    {
        self.style().attributes.clone()
    }

    /// その側のコピーの改行コード（入力ペイン, 差分ペイン）。
    pub(crate) fn copy_eols(&self, side: Side) -> [Eol; 2] {
        [
            self.input_pane(side).pane.view.eol(),
            self.diff_pane(side).pane.view.eol(),
        ]
    }

    pub(crate) const fn status_bar(&self) -> &StatusBar {
        &self.status_bar
    }

    pub(crate) const fn toolbar(&self) -> &Toolbar {
        &self.toolbar
    }

    pub(crate) const fn diff_header(&self) -> &DiffHeader {
        &self.diff_header
    }

    /// 上の入力と下の差分パネルの分割ビュー。
    pub(crate) fn panels_split(&self) -> &NSSplitView {
        &self.panels
    }

    /// 利用者が選んだ表示の形（幅が狭くて Unified で出している間も、選んだものを返す）。
    pub(crate) fn view_mode(&self) -> ViewMode {
        self.session.borrow().options().view_mode
    }

    /// 今の設定での差分の計算の設定（統計を core で数え直して比べるため）。
    pub(crate) fn diff_options(&self) -> DiffOptions {
        self.session.borrow().diff_options()
    }

    pub(crate) fn ignore_whitespace(&self) -> bool {
        self.session.borrow().options().ignore_whitespace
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

    /// 差分ペインの表示中のデータ。
    pub(crate) fn diff_render(&self, side: Side) -> Rc<PaneRender> {
        self.diff_pane(side).layout.render()
    }

    /// 差分ペインを隠しているか（Unified の左）。
    pub(crate) fn diff_hidden(&self, side: Side) -> bool {
        self.diff_pane(side).pane.scroll.isHidden()
    }

    /// 差分ペインのテキストビュー。
    pub(crate) fn diff_view(&self, side: Side) -> &NSTextView {
        &self.diff_pane(side).pane.view
    }

    /// 今の表示の設定。
    pub(crate) fn session_options(&self) -> Options {
        *self.session.borrow().options()
    }

    /// `side` の差分ペインのテキストビュー。
    pub(crate) fn diff_text_view(&self, side: Side) -> &NSTextView {
        &self.diff_pane(side).pane.view
    }

    /// `side` の差分ペインが描くときに使う設定。
    pub(crate) fn diff_draw_options(&self, side: Side) -> snipdiff_core::view::DrawOptions {
        self.diff_pane(side).layout.draw_options()
    }

    /// session にコマンドを通す（メニューやボタンのない設定を変えるため）。
    pub(crate) fn run_command(&self, command: Command) {
        self.run(command, &[]);
    }

    /// 差分ペインの `index` 番目の折りたたみの帯の、行の先頭寄りの位置（ウィンドウの座標）。
    pub(crate) fn fold_band_point(&self, side: Side, index: usize) -> Option<NSPoint> {
        let pane = self.diff_pane(side);
        let render = pane.layout.render();
        let (before, _) = render.model.folds().nth(index)?;
        let row = f64::from(render.model.row_of_line(before).checked_sub(1)?) + 0.5;
        // その段までレイアウトしてから位置を読む（レイアウトの前の段の位置は推定になる）。
        let chars = pane.with_geometry(|geometry| geometry.chars_at_row(row))?;
        pane.layout.ensureLayoutForCharacterRange(chars);
        let y = pane.with_geometry(|geometry| geometry.y_of_row(row))?;
        let x = pane.pane.view.textContainerOrigin().x + FOLD_BAND_PROBE_X;
        Some(pane.pane.view.convertPoint_toView(NSPoint::new(x, y), None))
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
        let left = gutter::text_left(&pane.pane.scroll);
        pane.scroll_to_row((top + rows).max(0.0), left);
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
fn deliver(delivery: Delivery<DiffResult>) {
    DispatchQueue::main().exec_async(move || {
        ffi::guarded("差分の結果の差し替え", || {
            with_current(|controller| controller.receive(delivery));
        });
    });
}

/// 上下に入力と差分パネル、それぞれの中は左右に Before と After を並べる。入力ペインの上には細いバー、
/// いちばん下にはステータスバーを置く。差分パネルの右端には変更の位置を示す帯を置く。入力と差分パネルを
/// 分ける仕切りと、差分パネルの左右の仕切りも返す。
fn layout(
    mtm: MainThreadMarker,
    window: &NSWindow,
    inputs: [&InputPane; 2],
    diffs: [&DiffPane; 2],
    diff_header: &NSView,
    overview: &NSView,
    status_bar: &NSView,
) -> (
    Retained<NSView>,
    Retained<NSSplitView>,
    Retained<NSSplitView>,
) {
    let bounds = window
        .contentView()
        .map_or(NSRect::ZERO, |content| content.bounds());
    let panels = NSRect::new(
        NSPoint::new(0.0, STATUS_BAR_HEIGHT),
        NSSize::new(bounds.size.width, bounds.size.height - STATUS_BAR_HEIGHT),
    );

    let [before, after] =
        inputs.map(|input| with_bar(mtm, panels, &input.bar.view, &input.pane.scroll));
    let inputs = side_by_side(mtm, panels, &before, &after);
    let [original, modified] = diffs.map(|diff| &diff.pane.scroll);
    let diffs = side_by_side(mtm, panels, original, modified);
    let body = with_overview(mtm, panels, &diffs, overview);
    let diff_panel = with_bar(mtm, panels, diff_header, &body);

    let split = NSSplitView::initWithFrame(NSSplitView::alloc(mtm), panels);
    split.setVertical(false);
    split.setDividerStyle(NSSplitViewDividerStyle::Thin);
    split.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    split.addSubview(&inputs);
    split.addSubview(&diff_panel);
    split.adjustSubviews();
    // NSSplitView は上から測るので、差分パネルが初期の高さになる位置に仕切りを置く。
    let position = panels.size.height - DIFF_PANEL_HEIGHT - split.dividerThickness();
    split.setPosition_ofDividerAtIndex(position, 0);

    status_bar.setFrame(NSRect::new(
        NSPoint::ZERO,
        NSSize::new(bounds.size.width, STATUS_BAR_HEIGHT),
    ));
    status_bar.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMaxYMargin,
    );

    let root = NSView::initWithFrame(NSView::alloc(mtm), bounds);
    root.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    root.addSubview(&split);
    root.addSubview(status_bar);
    (root, split, diffs)
}

/// `bar` を上に、`content` をその下に重ねた 1 枚のビュー。大きさが変わっても、バーの高さ（作ったときの
/// 高さ）は変えない。
fn with_bar(
    mtm: MainThreadMarker,
    bounds: NSRect,
    bar: &NSView,
    content: &NSView,
) -> Retained<NSView> {
    let size = bounds.size;
    let container = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, size));
    let height = bar.frame().size.height;
    // NSView は下から測るので、上に置くバーは下の余白を伸び縮みさせる。
    bar.setFrame(NSRect::new(
        NSPoint::new(0.0, size.height - height),
        NSSize::new(size.width, height),
    ));
    bar.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewMinYMargin,
    );
    content.setFrame(NSRect::new(
        NSPoint::ZERO,
        NSSize::new(size.width, size.height - height),
    ));
    content.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    container.addSubview(bar);
    container.addSubview(content);
    container
}

/// `content` を左に、帯 `overview` を右端に高さいっぱいに並べた 1 枚のビュー。帯の幅は変えない。
fn with_overview(
    mtm: MainThreadMarker,
    bounds: NSRect,
    content: &NSView,
    overview: &NSView,
) -> Retained<NSView> {
    let size = bounds.size;
    let container = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, size));
    content.setFrame(NSRect::new(
        NSPoint::ZERO,
        NSSize::new(size.width - OVERVIEW_WIDTH, size.height),
    ));
    content.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    overview.setFrame(NSRect::new(
        NSPoint::new(size.width - OVERVIEW_WIDTH, 0.0),
        NSSize::new(OVERVIEW_WIDTH, size.height),
    ));
    overview.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    container.addSubview(content);
    container.addSubview(overview);
    container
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
fn deliver_unicode(scan: UnicodeScan) {
    DispatchQueue::main().exec_async(move || {
        ffi::guarded("Unicode の検出の結果の反映", || {
            with_current(|controller| controller.unicode_received(scan));
        });
    });
}

fn deliver_highlight(result: HighlightResult) {
    DispatchQueue::main().exec_async(move || {
        ffi::guarded("ハイライトの結果の反映", || {
            with_current(|controller| controller.highlight_received(result));
        });
    });
}

/// ウィンドウメニューでキーボードの入力を移す先。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusTarget {
    /// 入力ペイン（Before / After）。
    Input(Side),
    /// 差分ペイン（どちらの側かは、今の入力の場所と表示の形で決める）。
    Diff,
}

/// 上の入力と下の差分パネルの畳み方（表示メニューの最小化と最大化）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelLayout {
    /// 両方を出している。
    Split,
    /// 差分パネルを畳んでいる。
    DiffMinimized,
    /// 入力側を畳み、差分パネルだけを出している。
    DiffMaximized,
}

/// 設定の文字の大きさとタブ幅の書式。
fn style_for(options: &Options) -> TextStyle {
    TextStyle::new(
        f64::from(options.font_size),
        u32::from(options.tab_size),
        options.render_control_characters,
    )
}

/// 左右の配列の添字（`SIDES` の並びと同じ）。
const fn slot(side: Side) -> usize {
    match side {
        Side::Original => 0,
        Side::Modified => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 区切りの位置から差分パネルの高さを求める（上下の分割の高さ 876、区切り 1）。
    fn heights(content_height: f64) -> (f64, f64) {
        let available = 875.0;
        let (min, max) = divider_range(876.0, 1.0, content_height);
        (available - max, available - min)
    }

    #[test]
    fn the_diff_panel_stays_between_200_and_eighty_percent_of_the_rest() {
        // 中身の高さ 900 なら、上限は (900 − 100) × 0.8 = 640。
        assert_eq!(heights(900.0), (200.0, 640.0));
    }

    #[test]
    fn a_short_window_keeps_the_minimum_height() {
        // 上限が下限を下回るときは、下限を優先する。
        assert_eq!(heights(300.0), (200.0, 200.0));
    }

    #[test]
    fn the_divider_never_goes_above_the_top() {
        let (min, max) = divider_range(150.0, 1.0, 300.0);
        assert_eq!((min, max), (0.0, 0.0));
    }
}
