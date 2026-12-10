//! overview ruler（差分ビューの右端の、変更の位置を示す細い帯）の帯とつまみの位置（設計書 4 章）。
//!
//! 計算は Monaco 0.54 の差分エディタと同じにする。帯の範囲は `OverviewRulerFeature`、帯の縦の位置は
//! `OverviewZoneManager.resolveColorZones`、つまみ（表示している範囲）は `ScrollbarState`、帯の重なりの
//! まとめ方は `OverviewRuler._renderOneLane`。縦の長さの単位は pt で、帯の上端を 0 とする。

use super::model::Side;
use super::projection::{Layout, Projection};

/// 帯の最小の高さ（pt）。Monaco の `OverviewZoneManager` の `MINIMUM_HEIGHT`。
pub const MIN_ZONE_HEIGHT: f64 = 4.0;
/// つまみの最小の高さ（pt）。Monaco の `ScrollbarState` の `MINIMUM_SLIDER_SIZE`。
pub const MIN_SLIDER_HEIGHT: f64 = 20.0;

/// 帯 1 本の段の範囲。`lane` は列（`Original` が削除の列、`Modified` が追加の列）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverviewSpan {
    pub lane: Side,
    /// 先頭の段（0 始まり）。
    pub first_row: u32,
    /// 段の数（変更の行数）。
    pub rows: u32,
}

/// 帯 1 本の縦の範囲（pt）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverviewZone {
    pub lane: Side,
    pub top: f64,
    pub bottom: f64,
}

impl OverviewZone {
    /// 下端が `y` に届くか（`y` から始まる帯と重なるか接するか）。
    fn reaches(&self, y: f64) -> bool {
        self.bottom >= y
    }
}

/// 段を帯の縦の位置に写すための寸法（pt）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverviewScale {
    /// 1 段の高さ。
    pub row_height: f64,
    /// 文書の上端から 0 段目の上端まで。
    pub top_inset: f64,
    /// 文書の全体の高さ（全段と上下の余白）。Monaco の scrollHeight（scrollBeyondLastLine は現行と同じく
    /// 切っているので、末尾の後ろの余白は入らない）。
    pub content_height: f64,
    /// 帯の高さ。
    pub ruler_height: f64,
}

/// 差分ペインに写した結果から、変更ごとの帯の段の範囲を作る。並びは変更の順。
///
/// Monaco は削除の列に元の側のエディタの、追加の列に変更後の側のエディタの行の位置を使い、高さには
/// 変更の行数を使う（すき間の段は入れない）。Side by Side では左右のペインの段がそろっているので、
/// それぞれのペインの段を使う。Unified は 1 枚のペインに変更ごとに削除・追加の順で並ぶので、両方の列を
/// そのペインの段で決める（Monaco の Unified は隠した元の側のエディタの位置を使い、つまみと位置が
/// 合わないので、合う方にそろえた）。
#[must_use]
pub fn overview_spans(projection: &Projection) -> Vec<OverviewSpan> {
    let modified = &projection.modified.model;
    let original = match (projection.layout, &projection.original) {
        (Layout::SideBySide, Some(pane)) => &pane.model,
        _ => modified,
    };
    let unified = projection.layout == Layout::Unified;
    let mut spans = Vec::new();
    for hunk in &projection.hunks {
        let (removed, added) = (hunk.removed(), hunk.added());
        if removed > 0 {
            spans.push(OverviewSpan {
                lane: Side::Original,
                first_row: original.row_of_line(hunk.starts[0]),
                rows: removed,
            });
        }
        if added > 0 {
            let start = if unified {
                hunk.starts[0] + removed
            } else {
                hunk.starts[1]
            };
            spans.push(OverviewSpan {
                lane: Side::Modified,
                first_row: modified.row_of_line(start),
                rows: added,
            });
        }
    }
    spans
}

/// 帯の段の範囲を縦の位置に写す。低い帯は中心を保って最小の高さに広げ、帯の中に収める。同じ列で重なるか
/// 接する帯は 1 本にまとめる（半透明の色を重ねて濃くしないため）。並びは削除の列、追加の列の順で、
/// 列の中は上から。
#[must_use]
pub fn overview_zones(spans: &[OverviewSpan], scale: OverviewScale) -> Vec<OverviewZone> {
    if scale.content_height <= 0.0 || scale.ruler_height <= 0.0 {
        return Vec::new();
    }
    let ratio = scale.ruler_height / scale.content_height;
    let half_minimum = MIN_ZONE_HEIGHT / 2.0;
    let mut zones: Vec<OverviewZone> = spans
        .iter()
        .filter(|span| span.rows > 0)
        .map(|span| {
            let top = f64::from(span.first_row).mul_add(scale.row_height, scale.top_inset);
            let bottom = f64::from(span.rows).mul_add(scale.row_height, top);
            let (y1, y2) = (ratio * top, ratio * bottom);
            let half = ((y2 - y1) / 2.0).max(half_minimum);
            let center = f64::midpoint(y1, y2).clamp(half, (scale.ruler_height - half).max(half));
            OverviewZone {
                lane: span.lane,
                top: center - half,
                bottom: center + half,
            }
        })
        .collect();
    zones.sort_by(|a, b| {
        lane_order(a.lane)
            .cmp(&lane_order(b.lane))
            .then(a.top.total_cmp(&b.top))
    });
    let mut merged: Vec<OverviewZone> = Vec::with_capacity(zones.len());
    for zone in zones {
        match merged.last_mut() {
            Some(last) if last.lane == zone.lane && last.reaches(zone.top) => {
                last.bottom = last.bottom.max(zone.bottom);
            }
            _ => merged.push(zone),
        }
    }
    merged
}

const fn lane_order(lane: Side) -> u8 {
    match lane {
        Side::Original => 0,
        Side::Modified => 1,
    }
}

/// つまみ（表示している範囲）の縦の位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverviewSlider {
    pub top: f64,
    pub height: f64,
}

/// 変更後の側の差分ペインのスクロールの状態（pt）。Monaco のつまみは変更後の側のエディタに従う。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OverviewScroll {
    /// 表示している高さ。
    pub visible: f64,
    /// 文書の全体の高さ（`OverviewScale::content_height`）。
    pub content: f64,
    /// 表示の上端の y。
    pub scroll_top: f64,
}

impl OverviewScroll {
    /// スクロールできるか（文書が表示より高いか）。
    #[must_use]
    pub fn scrollable(&self) -> bool {
        self.content > 0.0 && self.content > self.visible
    }

    /// つまみの位置と高さ。スクロールできなければ、表示の全体を覆う。
    #[must_use]
    pub fn slider(&self) -> OverviewSlider {
        if !self.scrollable() {
            return OverviewSlider {
                top: 0.0,
                height: self.visible.max(0.0).round(),
            };
        }
        let height = self.slider_height();
        OverviewSlider {
            top: (self.scroll_top * self.ratio(height)).round(),
            height,
        }
    }

    /// 帯の `y` を押したときのスクロールの位置。つまみの中心が `y` に来るようにする。
    #[must_use]
    pub fn scroll_top_for_click(&self, y: f64) -> f64 {
        if !self.scrollable() {
            return 0.0;
        }
        let height = self.slider_height();
        self.clamp((y - height / 2.0) / self.ratio(height))
    }

    /// つまみを `delta` だけ動かしたときのスクロールの位置。`slider_top` はドラッグを始めたときのつまみの上端。
    #[must_use]
    pub fn scroll_top_for_drag(&self, slider_top: f64, delta: f64) -> f64 {
        if !self.scrollable() {
            return 0.0;
        }
        self.clamp((slider_top + delta) / self.ratio(self.slider_height()))
    }

    fn slider_height(&self) -> f64 {
        (self.visible * self.visible / self.content)
            .floor()
            .max(MIN_SLIDER_HEIGHT)
            .round()
    }

    /// つまみの動ける幅と、スクロールの動ける幅の比。
    fn ratio(&self, slider_height: f64) -> f64 {
        (self.visible - slider_height) / (self.content - self.visible)
    }

    fn clamp(&self, scroll_top: f64) -> f64 {
        scroll_top.round().clamp(0.0, self.content - self.visible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DetailedLineRangeMapping, LineRange, LinesDiff};
    use crate::view::{SideText, project};

    fn text(text: &str) -> SideText {
        SideText::new(text.encode_utf16().collect())
    }

    fn change(original: (u32, u32), modified: (u32, u32)) -> DetailedLineRangeMapping {
        DetailedLineRangeMapping {
            original: LineRange::new(original.0, original.1),
            modified: LineRange::new(modified.0, modified.1),
            inner_changes: None,
        }
    }

    fn span(lane: Side, first_row: u32, rows: u32) -> OverviewSpan {
        OverviewSpan {
            lane,
            first_row,
            rows,
        }
    }

    /// 左 a b c d e / 右 a B X c e: 2 行目を 2 行に書き換え、4 行目を削除。
    fn projection(layout: Layout) -> Projection {
        let diff = LinesDiff {
            changes: vec![change((2, 3), (2, 4)), change((4, 5), (5, 5))],
            hit_timeout: false,
        };
        project(
            &diff,
            &text("a\nb\nc\nd\ne"),
            &text("a\nB\nX\nc\ne"),
            layout,
            &[],
            None,
        )
    }

    #[test]
    fn side_by_sideは各列にその側のペインの段と変更の行数を使う() {
        // 左: a / b / (すき間) / c / d / e、右: a / B / X / c / (すき間) / e。
        assert_eq!(
            overview_spans(&projection(Layout::SideBySide)),
            [
                span(Side::Original, 1, 1),
                span(Side::Modified, 1, 2),
                span(Side::Original, 4, 1),
            ]
        );
    }

    #[test]
    fn unifiedは1枚のペインで削除の後に追加が並ぶ段を使う() {
        // a / b(削除) / B / X / c / d(削除) / e。
        assert_eq!(
            overview_spans(&projection(Layout::Unified)),
            [
                span(Side::Original, 1, 1),
                span(Side::Modified, 2, 2),
                span(Side::Original, 5, 1),
            ]
        );
    }

    const SCALE: OverviewScale = OverviewScale {
        row_height: 10.0,
        top_inset: 0.0,
        content_height: 1000.0,
        ruler_height: 100.0,
    };

    #[test]
    fn 帯は文書の高さとの比で写し_低い帯は中心を保って最小の高さに広げる() {
        let zones = overview_zones(
            &[span(Side::Modified, 10, 20), span(Side::Original, 50, 1)],
            SCALE,
        );
        assert_eq!(
            zones,
            [
                // 段 50 の 1 段は y 50〜51。中心 50.5 を保って 4 に広げる。
                OverviewZone {
                    lane: Side::Original,
                    top: 48.5,
                    bottom: 52.5,
                },
                OverviewZone {
                    lane: Side::Modified,
                    top: 10.0,
                    bottom: 30.0,
                },
            ]
        );
    }

    #[test]
    fn 端の低い帯は帯の中に収める() {
        let zones = overview_zones(
            &[span(Side::Original, 0, 1), span(Side::Modified, 99, 1)],
            SCALE,
        );
        assert_eq!(
            zones,
            [
                OverviewZone {
                    lane: Side::Original,
                    top: 0.0,
                    bottom: 4.0,
                },
                OverviewZone {
                    lane: Side::Modified,
                    top: 96.0,
                    bottom: 100.0,
                },
            ]
        );
    }

    #[test]
    fn 同じ列で重なるか接する帯はまとめ_ほかの列とはまとめない() {
        let zones = overview_zones(
            &[
                span(Side::Modified, 0, 10),
                span(Side::Modified, 10, 5),
                span(Side::Modified, 30, 1),
                span(Side::Original, 5, 10),
            ],
            SCALE,
        );
        assert_eq!(
            zones,
            [
                OverviewZone {
                    lane: Side::Original,
                    top: 5.0,
                    bottom: 15.0,
                },
                OverviewZone {
                    lane: Side::Modified,
                    top: 0.0,
                    bottom: 15.0,
                },
                OverviewZone {
                    lane: Side::Modified,
                    top: 28.5,
                    bottom: 32.5,
                },
            ]
        );
    }

    #[test]
    fn 高さのない文書と帯には何も描かない() {
        let spans = [span(Side::Original, 0, 1)];
        for scale in [
            OverviewScale {
                content_height: 0.0,
                ..SCALE
            },
            OverviewScale {
                ruler_height: 0.0,
                ..SCALE
            },
        ] {
            assert_eq!(overview_zones(&spans, scale), []);
        }
    }

    #[test]
    fn つまみはmonacoのscrollbar_stateと同じ大きさと位置() {
        let scroll = OverviewScroll {
            visible: 400.0,
            content: 4000.0,
            scroll_top: 1800.0,
        };
        // 高さ floor(400 × 400 / 4000) = 40。動ける幅の比 (400 − 40) / (4000 − 400) = 0.1。
        assert_eq!(
            scroll.slider(),
            OverviewSlider {
                top: 180.0,
                height: 40.0,
            }
        );
        // 長い文書では最小の 20 にする。
        let long = OverviewScroll {
            content: 400_000.0,
            ..scroll
        };
        assert_eq!(long.slider().height, MIN_SLIDER_HEIGHT);
    }

    #[test]
    fn スクロールできなければつまみは表示の全体を覆い_押しても動かない() {
        let scroll = OverviewScroll {
            visible: 400.0,
            content: 300.0,
            scroll_top: 0.0,
        };
        assert!(!scroll.scrollable());
        assert_eq!(
            scroll.slider(),
            OverviewSlider {
                top: 0.0,
                height: 400.0,
            }
        );
        assert!(scroll.scroll_top_for_click(200.0).abs() < f64::EPSILON);
        assert!(scroll.scroll_top_for_drag(0.0, 50.0).abs() < f64::EPSILON);
    }

    #[test]
    fn 押した位置につまみの中心を移し_ドラッグはつまみの動きの比でスクロールする() {
        let scroll = OverviewScroll {
            visible: 400.0,
            content: 4000.0,
            scroll_top: 0.0,
        };
        // つまみの上端を 200 − 20 = 180 にする: 180 / 0.1 = 1800。
        assert!((scroll.scroll_top_for_click(200.0) - 1800.0).abs() < f64::EPSILON);
        // 上端 180 のつまみを 30 下げる: 210 / 0.1 = 2100。
        assert!((scroll.scroll_top_for_drag(180.0, 30.0) - 2100.0).abs() < f64::EPSILON);
        // 端より先へは動かさない。
        assert!(scroll.scroll_top_for_click(-50.0).abs() < f64::EPSILON);
        assert!((scroll.scroll_top_for_drag(180.0, 1000.0) - 3600.0).abs() < f64::EPSILON);
    }
}
