//! 行番号のガター（設計書 5 章）。ペインの左に行番号を描き、差分ペインでは変更の行に +/- の印を付けて、
//! 本文の行と同じ色で塗る。印は本文のテキストに入れないので、コピー・選択・検索・読み上げに混ざらない。
//!
//! 行番号と印は core（`diff_gutter`）と行の索引から決め、ここでは位置を求めて写すだけにする
//! （設計書 18 章）。行の y は本文と同じく実際の行の矩形から取り、すき間のある差分ペインでも本文とずれない。

use std::cell::{Cell, Ref, RefCell};
use std::ops::Range;
use std::rc::Rc;

use objc2::DefinedClass as _;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSBezierPath, NSLayoutManager, NSScrollView, NSTextContainer, NSTextStorage};
use objc2_foundation::{
    NSAttributedStringKey, NSDictionary, NSIntersectionRect, NSPoint, NSRect, NSSize, NSString,
};
use snipdiff_core::text::LineIndex;
use snipdiff_core::view::{
    ChangeSign, ColorRole, Layout, MIN_GUTTER_DIGITS, Redraw, diff_gutter, gutter_digits,
};

use crate::colors::Palette;
use crate::diff_view::line_top;
use crate::ffi;
use crate::ffi::diff_layout::DiffLayoutManager;
use crate::ffi::ruler::GutterRuler;
use crate::ffi::text_view::SnipTextView;
use crate::text_style::TextStyle;

/// 行番号の左の余白（桁）。
const LEFT_PAD_DIGITS: f64 = 1.0;
/// 行番号と +/- の印の間（桁）。
const SIGN_GAP_DIGITS: f64 = 0.5;
/// Unified の 2 列の行番号の間（桁）。
const COLUMN_GAP_DIGITS: f64 = 1.0;
/// ガターの右の余白（桁）。本文の側にも行の余白（lineFragmentPadding）がある。
const RIGHT_PAD_DIGITS: f64 = 1.0;

/// ルーラーが持つもの。
#[derive(Debug)]
pub(crate) struct Gutter {
    view: Retained<SnipTextView>,
    layout: Retained<NSLayoutManager>,
    container: Retained<NSTextContainer>,
    source: Source,
    palette: Rc<Palette>,
    style: RefCell<GutterStyle>,
    /// 幅を決めた行数と行番号の列の数（`None` はまだ決めていない）。行番号の位置は行の高さが固定なので、
    /// 行数・列の数・スクロールの位置だけで決まる。どちらも同じ編集では描き直さない。
    shape: Cell<Option<Shape>>,
}

/// ガターの幅を決めるもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    line_count: u32,
    /// 行番号の列の数（Unified の差分ペインは 2）。
    columns: u32,
}

#[derive(Debug)]
enum Source {
    /// 入力ペイン。行番号は行の索引から出す。`None` は編集で古くなった印で、次に読むときに作り直す
    /// （設計書 2.1 節。変換中の文字も行数に入れる）。
    Input {
        storage: Retained<NSTextStorage>,
        index: RefCell<Option<LineIndex>>,
    },
    /// 差分ペイン。行番号と印は表示モデルから出す。
    Diff(Retained<DiffLayoutManager>),
}

#[derive(Debug)]
struct GutterStyle {
    /// 本文と同じフォント・段落スタイル・ベースラインで、色を行番号の色にした属性。
    attributes: Retained<NSDictionary<NSAttributedStringKey, AnyObject>>,
    digit_width: f64,
    line_height: f64,
}

impl GutterStyle {
    fn new(style: &TextStyle, palette: &Palette) -> Self {
        Self {
            attributes: style.attributes_with_color(palette.color(ColorRole::LineNumber)),
            digit_width: style.digit_width,
            line_height: style.metrics.height,
        }
    }
}

/// ガターの 1 行（描く直前の形）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GutterRow {
    pub(crate) number: u32,
    /// Unified の 2 列に出す行番号（元の側, 変更後の側）。1 列のガターは `None`。
    pub(crate) columns: Option<(Option<u32>, Option<u32>)>,
    pub(crate) sign: Option<ChangeSign>,
    /// 行の上端の y（ルーラーの座標）。
    pub(crate) top: f64,
}

impl Gutter {
    /// 入力ペインのガター。
    pub(crate) fn input(
        view: Retained<SnipTextView>,
        layout: Retained<NSLayoutManager>,
        container: Retained<NSTextContainer>,
        storage: Retained<NSTextStorage>,
        style: &TextStyle,
        palette: Rc<Palette>,
    ) -> Self {
        Self::new(
            view,
            layout,
            container,
            Source::Input {
                storage,
                index: RefCell::new(None),
            },
            style,
            palette,
        )
    }

    /// 差分ペインのガター。
    pub(crate) fn diff(
        view: Retained<SnipTextView>,
        layout: Retained<DiffLayoutManager>,
        container: Retained<NSTextContainer>,
        style: &TextStyle,
        palette: Rc<Palette>,
    ) -> Self {
        Self::new(
            view,
            Retained::into_super(layout.clone()),
            container,
            Source::Diff(layout),
            style,
            palette,
        )
    }

    fn new(
        view: Retained<SnipTextView>,
        layout: Retained<NSLayoutManager>,
        container: Retained<NSTextContainer>,
        source: Source,
        style: &TextStyle,
        palette: Rc<Palette>,
    ) -> Self {
        let style = RefCell::new(GutterStyle::new(style, &palette));
        Self {
            view,
            layout,
            container,
            source,
            palette,
            style,
            shape: Cell::new(None),
        }
    }

    const fn has_signs(&self) -> bool {
        matches!(self.source, Source::Diff(_))
    }

    /// 入力ペインの行の索引。古ければ今のテキストから作り直す。
    fn input_index<'a>(
        storage: &NSTextStorage,
        index: &'a RefCell<Option<LineIndex>>,
    ) -> Ref<'a, LineIndex> {
        if index.borrow().is_none() {
            let text = ffi::appkit::copy_utf16(&storage.string());
            *index.borrow_mut() = Some(LineIndex::new(&text));
        }
        Ref::map(index.borrow(), |index| {
            index.as_ref().expect("直前に作った索引がある")
        })
    }

    fn shape_now(&self) -> Shape {
        match &self.source {
            Source::Input { storage, index } => Shape {
                line_count: Self::input_index(storage, index).line_count(),
                columns: 1,
            },
            Source::Diff(layout) => {
                let render = layout.render();
                Shape {
                    line_count: render.index.line_count(),
                    columns: if render.layout == Layout::Unified {
                        2
                    } else {
                        1
                    },
                }
            }
        }
    }

    /// ガターの幅。行数の桁数（`MIN_GUTTER_DIGITS` 以上）と列の数で決める。Unified の 2 列は、どちらの
    /// 列も表示行の数の桁数を取る（片側の行数は表示行の数を超えないので足り、編集で列の幅が動かない）。
    ///
    /// 幅は整数の pt に切り上げる。端数のままだと、本文の左の余白とテキストビューの枠の位置に端数が
    /// 残り、AppKit が本文の幅が変わるたびにクリップビューの原点を 1 画素ずつ右へ寄せ直す。文字の
    /// 大きさを変えた後の差分ペインでは、レイアウトが進んで幅が伸びるたびにこれが重なり、本文が
    /// 右へ流れ続けた（行の先頭がガターの下に隠れる）。
    fn thickness(&self, shape: Shape) -> f64 {
        let style = self.style.borrow();
        let number = f64::from(gutter_digits(shape.line_count));
        let mut digits = number + LEFT_PAD_DIGITS + RIGHT_PAD_DIGITS;
        if shape.columns > 1 {
            digits += COLUMN_GAP_DIGITS + number;
        }
        if self.has_signs() {
            digits += SIGN_GAP_DIGITS + 1.0;
        }
        (digits * style.digit_width).ceil()
    }

    /// `dirty`（ルーラーの座標）に掛かる行。
    pub(crate) fn rows(&self, ruler: &GutterRuler, dirty: NSRect) -> Vec<GutterRow> {
        let origin = self.view.textContainerOrigin();
        let to_ruler = |top: f64| self.to_ruler(ruler, top);
        match &self.source {
            Source::Input { storage, index } => {
                let index = Self::input_index(storage, index);
                self.lines_in(ruler, dirty, &index)
                    .map(|line| GutterRow {
                        number: line,
                        columns: None,
                        sign: None,
                        top: to_ruler(line_top(&self.layout, &index, origin.y, line)),
                    })
                    .collect()
            }
            Source::Diff(layout) => {
                let render = layout.render();
                let unified = render.layout == Layout::Unified;
                diff_gutter(&render.model, self.lines_in(ruler, dirty, &render.index))
                    .into_iter()
                    .map(|line| GutterRow {
                        number: line.number,
                        columns: unified.then_some(line.columns),
                        sign: line.sign,
                        top: to_ruler(line_top(&self.layout, &render.index, origin.y, line.line)),
                    })
                    .collect()
            }
        }
    }

    /// `dirty`（ルーラーの座標）に掛かる行の範囲（1 始まり、`end` は含まない）。
    fn lines_in(&self, ruler: &GutterRuler, dirty: NSRect, index: &LineIndex) -> Range<u32> {
        let view = &self.view;
        let origin = view.textContainerOrigin();
        let dirty = view.convertRect_fromView(dirty, Some(ruler));
        // 行は行の矩形（コンテナの幅いっぱい）で拾うので、横はコンテナの左端から測る。
        let rect = NSRect::new(
            NSPoint::new(0.0, dirty.origin.y - origin.y),
            NSSize::new(view.visibleRect().size.width.max(1.0), dirty.size.height),
        );
        let glyphs = self
            .layout
            .glyphRangeForBoundingRect_inTextContainer(rect, &self.container);
        let chars = ffi::diff_layout::char_range_for_glyphs(&self.layout, glyphs);
        let first = index.line_of_offset(chars.location);
        // 描く矩形の下端に掛かる行と、その次の行（末尾の空の行はグリフがなく拾えない）まで。
        let last = index.line_of_offset(chars.end());
        first..(last + 2).min(index.line_count() + 1)
    }

    /// 本文の y（テキストビューの座標）を、ルーラーの座標に写す。
    fn to_ruler(&self, ruler: &GutterRuler, top: f64) -> f64 {
        ruler
            .convertPoint_fromView(NSPoint::new(0.0, top), Some(&*self.view))
            .y
    }

    /// 差分ペインの表示行 `lines` のうち、見えている行の段だけを描き直させる。見えていない行は、
    /// スクロールして見えたときに新しい世代で描かれる（見えていない行の位置を求めると、その行まで
    /// レイアウトが要る）。
    fn redraw_lines(&self, ruler: &GutterRuler, lines: &[Range<u32>]) {
        let Source::Diff(layout) = &self.source else {
            return;
        };
        if lines.is_empty() {
            return;
        }
        let render = layout.render();
        let visible = self.lines_in(ruler, ruler.visibleRect(), &render.index);
        let origin = self.view.textContainerOrigin();
        let size = NSSize::new(ruler.bounds().size.width, self.style.borrow().line_height);
        let shown = lines
            .iter()
            .flat_map(|range| range.start.max(visible.start)..range.end.min(visible.end));
        for line in shown {
            let top = self.to_ruler(ruler, line_top(&self.layout, &render.index, origin.y, line));
            ruler.setNeedsDisplayInRect(NSRect::new(NSPoint::new(0.0, top), size));
        }
    }
}

impl GutterRuler {
    /// 行数か列の数が変わっていれば幅を決め直して描き直す。描画の外（編集の後・差し替えの後）で呼ぶ。
    fn shape_changed(&self, shape: Shape) {
        let gutter = self.ivars();
        if gutter.shape.replace(Some(shape)) == Some(shape) {
            return;
        }
        let scroll = self.scrollView();
        let left = scroll.as_deref().map(text_left);
        self.setRuleThickness(gutter.thickness(shape));
        // 幅を変えると本文の左の余白は変わるが、スクロールの位置は古い余白のまま残る。そのままでは
        // 本文の先頭がガターの下に隠れる（広がったとき）か、余計に空く（狭まったとき）ので、
        // 見えていた本文の位置を保つ。
        if let (Some(scroll), Some(left)) = (scroll, left) {
            scroll.tile();
            scroll_text_left_to(&scroll, left);
        }
        self.setNeedsDisplay(true);
    }

    /// 入力ペインの文字の編集を、`NSTextStorage` が処理している途中に知らせる。AppKit は呼ばず、
    /// 索引に古い印を付けるだけにする。
    pub(crate) fn mark_stale(&self) {
        if let Source::Input { index, .. } = &self.ivars().source {
            index.borrow_mut().take();
        }
    }

    /// 入力ペインの文字が変わった後に呼ぶ。`text` は今の全文（あれば写さずに使う）。
    pub(crate) fn text_changed(&self, text: Option<&[u16]>) {
        let Source::Input { index, .. } = &self.ivars().source else {
            return;
        };
        if let Some(text) = text {
            *index.borrow_mut() = Some(LineIndex::new(text));
        }
        self.shape_changed(self.ivars().shape_now());
    }

    /// 差分ペインの表示モデルを差し替えた後に呼ぶ。`redraw` は行番号か印を描き直す行（core の
    /// `gutter_redraw`）。
    pub(crate) fn render_changed(&self, redraw: &Redraw) {
        self.shape_changed(self.ivars().shape_now());
        match redraw {
            Redraw::All => self.setNeedsDisplay(true),
            Redraw::Lines(lines) => self.ivars().redraw_lines(self, lines),
        }
    }

    /// 文字の大きさを変えたときに、行番号の書式を差し替え、幅を決め直して描き直す。
    pub(crate) fn set_style(&self, style: &TextStyle) {
        let gutter = self.ivars();
        *gutter.style.borrow_mut() = GutterStyle::new(style, &gutter.palette);
        // 行数が同じでも桁の幅が変わるので、幅を決め直させる。
        gutter.shape.set(None);
        self.shape_changed(gutter.shape_now());
    }

    /// 最初の幅。
    pub(crate) fn set_initial_thickness(&self) {
        let shape = Shape {
            line_count: 1,
            columns: 1,
        };
        self.setRuleThickness(self.ivars().thickness(shape));
        self.ivars().shape.set(Some(shape));
    }

    /// 見えている範囲の行（計測とシナリオテスト用）。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn visible_rows(&self) -> Vec<GutterRow> {
        self.ivars().rows(self, self.visibleRect())
    }

    /// 幅を決めた行数（シナリオテスト用）。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn line_count(&self) -> Option<u32> {
        self.ivars().shape.get().map(|shape| shape.line_count)
    }

    /// 行番号の書式の桁の幅と行の高さ（シナリオテスト用）。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn style_metrics(&self) -> (f64, f64) {
        let style = self.ivars().style.borrow();
        (style.digit_width, style.line_height)
    }
}

/// 本文の表示領域の左端に見えている、文書の横の位置（横にスクロールしていなければ 0）。
///
/// ルーラーがあると、クリップビューはルーラーの幅を左の余白にして本文をその右に置くので、境界の原点は
/// 横にスクロールしていなくても余白の分だけ負になる。ガターの幅はペインごとに違うので、左右のペインで
/// 横の位置を合わせるときや幅を変えるときは、原点ではなくこの値で扱う。
pub(crate) fn text_left(scroll: &NSScrollView) -> f64 {
    let clip = scroll.contentView();
    clip.bounds().origin.x + clip.contentInsets().left
}

/// 縦の位置はそのままで、文書の横の位置 `left` が本文の表示領域の左端に来るようにスクロールする。
pub(crate) fn scroll_text_left_to(scroll: &NSScrollView, left: f64) {
    let clip = scroll.contentView();
    let origin = clip.bounds().origin;
    let x = left - clip.contentInsets().left;
    if (origin.x - x).abs() > f64::EPSILON {
        clip.scrollToPoint(NSPoint::new(x, origin.y));
        scroll.reflectScrolledClipView(&clip);
    }
}

/// ルーラーの `drawRect:`。背景を本文と同じ色で塗り、行番号と印を描く。
pub(crate) fn draw(ruler: &GutterRuler, dirty: NSRect) {
    let gutter = ruler.ivars();
    let bounds = ruler.bounds();
    // 渡される矩形は範囲の外へ広がることがある（macOS 14 以降）。範囲の中だけを塗る。
    let dirty = NSIntersectionRect(dirty, bounds);
    gutter.view.backgroundColor().setFill();
    NSBezierPath::fillRect(dirty);
    let rows = gutter.rows(ruler, dirty);
    let style = gutter.style.borrow();
    let width = bounds.size.width;
    let digits = gutter
        .shape
        .get()
        .map_or(MIN_GUTTER_DIGITS, |shape| gutter_digits(shape.line_count));
    let column_width = f64::from(digits) * style.digit_width;
    let first_right = LEFT_PAD_DIGITS.mul_add(style.digit_width, column_width);
    let second_right = COLUMN_GAP_DIGITS.mul_add(style.digit_width, first_right + column_width);
    let draw_number = |number: u32, right: f64, top: f64| {
        let number_digits = number.checked_ilog10().map_or(1, |log| log + 1);
        let x = f64::from(number_digits).mul_add(-style.digit_width, right);
        ffi::appkit::draw_string(
            &NSString::from_str(&number.to_string()),
            NSPoint::new(x, top),
            &style.attributes,
        );
    };
    for row in rows {
        if let Some(sign) = row.sign {
            gutter.palette.color(sign.line_background()).setFill();
            NSBezierPath::fillRect(NSRect::new(
                NSPoint::new(0.0, row.top),
                NSSize::new(width, style.line_height),
            ));
        }
        let numbers_right = if let Some((original, modified)) = row.columns {
            if let Some(number) = original {
                draw_number(number, first_right, row.top);
            }
            if let Some(number) = modified {
                draw_number(number, second_right, row.top);
            }
            second_right
        } else {
            draw_number(row.number, first_right, row.top);
            first_right
        };
        if let Some(sign) = row.sign {
            ffi::appkit::draw_string(
                &NSString::from_str(sign.symbol().encode_utf8(&mut [0; 4])),
                NSPoint::new(
                    SIGN_GAP_DIGITS.mul_add(style.digit_width, numbers_right),
                    row.top,
                ),
                &style.attributes,
            );
        }
    }
}
