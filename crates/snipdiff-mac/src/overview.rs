//! overview ruler（差分ビューの右端の、変更の位置を示す細い帯。設計書 4 章）。
//!
//! 帯の段の範囲と縦の位置、つまみの位置と、押す・ドラッグしたときのスクロールの位置は core
//! （`overview_spans`・`overview_zones`・`OverviewScroll`）で決める。ここでは描くことと、操作を変更後の側の
//! 差分ペインのスクロールに渡すことだけをする。帯は描画で塗り、つまみは子のビュー（`NSBox`）にして、
//! スクロールのたびに帯を描き直さないようにする（Monaco も帯は canvas に描き、つまみは要素を動かす）。

use std::cell::RefCell;

use objc2::MainThreadOnly as _;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSBezierPath, NSBox, NSBoxType, NSEvent, NSTitlePosition, NSTrackingAreaOptions,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize};
use snipdiff_core::view::{OverviewScale, OverviewScroll, OverviewSpan, Side, overview_zones};

use crate::colors::OverviewColors;
use crate::ffi::overview::OverviewView;
use crate::window::with_current;

/// 帯の幅。Monaco の `OverviewRulerFeature.ENTIRE_DIFF_OVERVIEW_WIDTH`。
pub(crate) const OVERVIEW_WIDTH: f64 = 30.0;
/// 1 列の幅。左が削除の列、右が追加の列。
const LANE_WIDTH: f64 = OVERVIEW_WIDTH / 2.0;

/// 段を縦の位置に写す寸法のうち、帯の高さ以外（帯の高さは描くときのビューの高さ）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RowScale {
    pub(crate) row_height: f64,
    pub(crate) top_inset: f64,
    pub(crate) content_height: f64,
}

/// ビューが持つもの。
#[derive(Debug)]
pub(crate) struct Overview {
    colors: OverviewColors,
    slider: Retained<NSBox>,
    state: RefCell<State>,
}

#[derive(Debug, Default)]
struct State {
    spans: Vec<OverviewSpan>,
    scale: RowScale,
    scroll: OverviewScroll,
    /// ポインタがつまみの上にあるか。
    hovered: bool,
    drag: Option<Drag>,
}

/// 押してから離すまで。
#[derive(Clone, Copy, Debug)]
struct Drag {
    /// 押した位置の y。
    start_y: f64,
    /// ドラッグを始めたときのつまみの上端。
    slider_top: f64,
    /// つまみの上で押したか（つまみを押している間の色にする）。
    on_slider: bool,
}

impl Overview {
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        let slider = NSBox::initWithFrame(NSBox::alloc(mtm), NSRect::ZERO);
        slider.setBoxType(NSBoxType::Custom);
        slider.setTitlePosition(NSTitlePosition::NoTitle);
        slider.setBorderWidth(0.0);
        slider.setContentViewMargins(NSSize::ZERO);
        let colors = OverviewColors::new();
        slider.setFillColor(&colors.slider);
        Self {
            colors,
            slider,
            state: RefCell::new(State::default()),
        }
    }

    /// 帯の段の範囲を差し替える。`spans` は表示中の射影から作ったもの。
    pub(crate) fn set_spans(&self, view: &OverviewView, spans: Vec<OverviewSpan>) {
        self.state.borrow_mut().spans = spans;
        view.setNeedsDisplay(true);
    }

    /// 段を縦の位置に写す寸法を差し替える。変わらなければ描き直さない（スクロールのたびに呼ぶため）。
    pub(crate) fn set_scale(&self, view: &OverviewView, scale: RowScale) {
        if self.state.borrow().scale == scale {
            return;
        }
        self.state.borrow_mut().scale = scale;
        view.setNeedsDisplay(true);
    }

    /// 今の寸法。
    pub(crate) fn scale(&self) -> RowScale {
        self.state.borrow().scale
    }

    /// 変更後の側の差分ペインの表示の高さと上端の y に、つまみを合わせる。
    pub(crate) fn set_scroll(&self, visible: f64, scroll_top: f64) {
        {
            let mut state = self.state.borrow_mut();
            state.scroll = OverviewScroll {
                visible,
                content: state.scale.content_height,
                scroll_top,
            };
        }
        self.place_slider();
    }

    fn place_slider(&self) {
        let slider = self.state.borrow().scroll.slider();
        self.slider.setFrame(NSRect::new(
            NSPoint::new(0.0, slider.top),
            NSSize::new(OVERVIEW_WIDTH, slider.height),
        ));
    }

    /// つまみの色を、押している・ポインタが上にある・どちらでもない、の順で選ぶ。
    fn color_slider(&self) {
        let state = self.state.borrow();
        let color = if state.drag.is_some_and(|drag| drag.on_slider) {
            &self.colors.slider_active
        } else if state.hovered {
            &self.colors.slider_hover
        } else {
            &self.colors.slider
        };
        self.slider.setFillColor(color);
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn zones(&self, ruler_height: f64) -> Vec<snipdiff_core::view::OverviewZone> {
        let state = self.state.borrow();
        overview_zones(&state.spans, scale(state.scale, ruler_height))
    }

    #[cfg(feature = "e2e-driver")]
    pub(crate) fn slider_frame(&self) -> NSRect {
        self.slider.frame()
    }

    /// つまみの今の塗り（"normal"・"hover"・"active"）。台本が色の切り替えを確かめるのに使う。
    #[cfg(feature = "e2e-driver")]
    pub(crate) fn slider_tone(&self) -> &'static str {
        let fill = self.slider.fillColor();
        [
            (&self.colors.slider, "normal"),
            (&self.colors.slider_hover, "hover"),
            (&self.colors.slider_active, "active"),
        ]
        .into_iter()
        .find_map(|(color, tone)| {
            Retained::as_ptr(color)
                .eq(&Retained::as_ptr(&fill))
                .then_some(tone)
        })
        .unwrap_or("unknown")
    }
}

const fn scale(rows: RowScale, ruler_height: f64) -> OverviewScale {
    OverviewScale {
        row_height: rows.row_height,
        top_inset: rows.top_inset,
        content_height: rows.content_height,
        ruler_height,
    }
}

/// つまみをビューに入れ、ポインタがつまみの上に入った・出たを `view` に知らせる追跡領域を付ける。
pub(crate) fn attach(view: &OverviewView) {
    let slider = &view.overview().slider;
    view.addSubview(slider);
    let options = NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveInActiveApp
        | NSTrackingAreaOptions::InVisibleRect;
    slider.addTrackingArea(&view.tracking_area(options));
}

pub(crate) fn draw(view: &OverviewView, _dirty: NSRect) {
    let overview = view.overview();
    let bounds = view.bounds();
    overview.colors.background.setFill();
    NSBezierPath::fillRect(bounds);
    let state = overview.state.borrow();
    for zone in overview_zones(&state.spans, scale(state.scale, bounds.size.height)) {
        let (x, color) = match zone.lane {
            Side::Original => (0.0, &overview.colors.removed),
            Side::Modified => (LANE_WIDTH, &overview.colors.inserted),
        };
        color.setFill();
        NSBezierPath::fillRect(NSRect::new(
            NSPoint::new(x, zone.top),
            NSSize::new(LANE_WIDTH, zone.bottom - zone.top),
        ));
    }
}

pub(crate) fn resized(view: &OverviewView) {
    view.overview().place_slider();
    view.setNeedsDisplay(true);
}

fn event_y(view: &OverviewView, event: &NSEvent) -> f64 {
    view.convertPoint_fromView(event.locationInWindow(), None).y
}

/// つまみの上なら掴む。つまみの外なら、つまみの中心が押した位置に来るようにスクロールしてから掴む
/// （Monaco の `AbstractScrollbar.delegatePointerDown`）。
pub(crate) fn mouse_down(view: &OverviewView, event: &NSEvent) {
    let overview = view.overview();
    let y = event_y(view, event);
    let scroll = overview.state.borrow().scroll;
    let slider = scroll.slider();
    let on_slider = (slider.top..=slider.top + slider.height).contains(&y);
    let slider_top = if on_slider {
        slider.top
    } else {
        scroll_to(scroll.scroll_top_for_click(y));
        // スクロールの通知でつまみが新しい位置に移っている。
        overview.state.borrow().scroll.slider().top
    };
    overview.state.borrow_mut().drag = Some(Drag {
        start_y: y,
        slider_top,
        on_slider,
    });
    overview.color_slider();
}

pub(crate) fn mouse_dragged(view: &OverviewView, event: &NSEvent) {
    let overview = view.overview();
    let (drag, scroll) = {
        let state = overview.state.borrow();
        (state.drag, state.scroll)
    };
    let Some(drag) = drag else {
        return;
    };
    let delta = event_y(view, event) - drag.start_y;
    scroll_to(scroll.scroll_top_for_drag(drag.slider_top, delta));
}

pub(crate) fn mouse_up(view: &OverviewView) {
    let overview = view.overview();
    overview.state.borrow_mut().drag = None;
    overview.color_slider();
}

pub(crate) fn hover(view: &OverviewView, hovered: bool) {
    let overview = view.overview();
    overview.state.borrow_mut().hovered = hovered;
    overview.color_slider();
}

pub(crate) fn scroll_wheel(event: &NSEvent) {
    with_current(|controller| controller.overview_wheel(event));
}

fn scroll_to(scroll_top: f64) {
    with_current(|controller| controller.overview_scroll_to(scroll_top));
}

/// 帯の初めの大きさのビュー。差分パネルの右端に、高さいっぱいに置く。
pub(crate) fn new_view(mtm: MainThreadMarker, height: f64) -> Retained<OverviewView> {
    OverviewView::new(
        mtm,
        NSRect::new(NSPoint::ZERO, NSSize::new(OVERVIEW_WIDTH, height)),
        Overview::new(mtm),
    )
}
