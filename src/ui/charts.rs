//! 通用图表与卡片组件（「深空玻璃」版）。
//!
//! 全部用 GPUI 原生元素实现，不引第三方绘图库：
//! - 折线 / 面积图用 `canvas` + `PathBuilder` 画路径；
//! - 柱状 / 堆叠占比 / 日历热力图用普通 `div` 拼；
//! - 视觉统一走 [`crate::ui::components`]，颜色走 [`crate::ui::theme`]。
//!
//! 公开 API 与旧版完全一致，`app.rs` / `dashboard.rs` 只需换皮不用改调用。

use gpui::{
    canvas, div, px, relative, rgb, Div, FontWeight, IntoElement, PathBuilder, Rgba,
    SharedString,
};
use gpui::prelude::*;

use crate::ui::components as c;
use crate::ui::theme;

/// 折线图的一个数据系列。单位写进 `unit`，图例会显示峰值与单位。
#[derive(Clone, Debug)]
pub struct LineSeries {
    pub label: String,
    pub color: u32,
    pub values: Vec<f32>,
    pub unit: String,
}

impl LineSeries {
    pub fn new(label: &str, color: u32, values: Vec<f32>, unit: &str) -> Self {
        LineSeries {
            label: label.to_string(),
            color,
            values,
            unit: unit.to_string(),
        }
    }
}

/// 统计卡片。value 为 f32：整数不带小数，小数保留一位。
pub fn stat_card(label: &str, value: f32, color: Rgba) -> Div {
    let text = if (value - value.round()).abs() < 1e-6 {
        format!("{:.0}", value)
    } else {
        format!("{:.1}", value)
    };
    stat_card_text(label, text, color)
}

/// 统计卡片（文本版），用于「7.8 小时」「23:10 → 07:00」这类非纯数字指标。
pub fn stat_card_text(label: &str, value: impl Into<SharedString>, color: Rgba) -> Div {
    c::kpi(label, value, color)
}

/// 带标题的图表面板。
pub fn section(title: &str, chart: impl IntoElement) -> Div {
    c::panel(title, "", chart)
}

/// 空数据提示：居中卡片，避免图表区域一片空白让人以为坏了。
pub fn empty_hint(text: &str) -> Div {
    c::empty_state(text, "同步设备数据后这里会自动填充")
}

/// 横向条形图（整数值）。
pub fn bars(items: &[(String, f32)], color: u32) -> Div {
    bars_fmt(items, color, 0, "")
}

/// 横向条形图：淡色轨道 + 亮色填充 + 右侧数值，铺满面板宽度。
pub fn bars_fmt(items: &[(String, f32)], color: u32, decimals: usize, suffix: &str) -> Div {
    if items.is_empty() {
        return empty_hint("这个时间范围内还没有数据");
    }
    let max = items
        .iter()
        .map(|(_, v)| *v)
        .fold(0.0_f32, f32::max)
        .max(1.0);
    let suffix = suffix.to_string();
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .children(items.iter().map(move |(label, v)| {
            let ratio = (v / max).clamp(0.0, 1.0);
            let value = format!("{:.*}{}", decimals, v, suffix);
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .py(px(5.))
                .px(px(6.))
                .rounded(px(8.))
                .hover(|s| s.bg(c::tint(theme::CARD_HOVER, 0.45)))
                .child(
                    div()
                        .w(px(110.))
                        .min_w(px(110.))
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(label.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .h(px(8.))
                        .rounded(px(4.))
                        .bg(rgb(theme::TRACK))
                        .child(
                            div()
                                .h_full()
                                .w(relative(ratio))
                                .rounded(px(4.))
                                .bg(c::gradient(
                                    mix(theme::TRACK, color, 0.55),
                                    color,
                                )),
                        ),
                )
                .child(
                    div()
                        .w(px(58.))
                        .min_w(px(58.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::TEXT))
                        .child(value),
                )
        }))
}

/// 把两个颜色按 t 混合，用于条形渐变起点（起点比主色暗一档，避免刺眼）。
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let chan = |shift: u32| -> u32 {
        let av = ((a >> shift) & 0xff) as f32;
        let bv = ((b >> shift) & 0xff) as f32;
        ((av + (bv - av) * t) as u32) << shift
    };
    chan(16) | chan(8) | chan(0)
}

/// 图例：一串「色块 + 文字」。
pub fn legend(items: &[(String, u32)]) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(8.))
        .children(items.iter().map(|(label, color)| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(7.))
                .px(px(9.))
                .py(px(5.))
                .rounded(px(8.))
                .bg(c::tint(*color, 0.09))
                .child(c::dot(*color, 7.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(label.clone()),
                )
        }))
}

/// 折线 / 面积图。`labels` 是日期轴，`series` 每条线按自己的峰值归一化
/// （不同单位不共享刻度，避免「心率 70」把「训练 3 次」压成一条平线）。
pub fn line_chart(labels: &[String], series: &[LineSeries], height: f32) -> Div {
    const W: f32 = 760.0;
    const PAD_L: f32 = 10.0;
    const PAD_R: f32 = 10.0;
    const PAD_T: f32 = 14.0;
    const PAD_B: f32 = 10.0;
    let plot_w = W - PAD_L - PAD_R;
    let plot_h = (height - PAD_T - PAD_B).max(20.0);
    let n_points = labels.len().max(1);

    // paint 闭包要求 'static，数据 clone 一份进去。
    let paint_series: Vec<(u32, Vec<f32>)> = series
        .iter()
        .map(|s| (s.color, s.values.clone()))
        .collect();

    let plot = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, _, window, _cx| {
            // Pixels 的内部字段是 crate-private，用公开的 From<Pixels> for f32。
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            // 5 条横向网格线：极淡，只做读数参照。
            for i in 0..=4 {
                let y = oy + PAD_T + plot_h * (i as f32 / 4.0);
                let mut grid = PathBuilder::stroke(px(1.0));
                grid.move_to(gpui::point(px(ox + PAD_L), px(y)));
                grid.line_to(gpui::point(px(ox + PAD_L + plot_w), px(y)));
                if let Ok(path) = grid.build() {
                    window.paint_path(path, c::tint(theme::STROKE, 0.9));
                }
            }
            for (color, values) in &paint_series {
                if values.is_empty() {
                    continue;
                }
                let max = values.iter().cloned().fold(0.0_f32, f32::max).max(1.0);
                let denom = n_points.saturating_sub(1).max(1) as f32;
                let x_at = |i: usize| ox + PAD_L + plot_w * (i as f32 / denom);
                let y_at = |v: f32| oy + PAD_T + plot_h * (1.0 - (v / max).clamp(0.0, 1.0));
                let baseline = oy + PAD_T + plot_h;

                // 面积：两层不同透明度的同色填充，形成柔和的纵向渐隐观感。
                let mut area = PathBuilder::fill();
                area.move_to(gpui::point(px(x_at(0)), px(baseline)));
                for (i, v) in values.iter().enumerate() {
                    area.line_to(gpui::point(px(x_at(i)), px(y_at(*v))));
                }
                area.line_to(gpui::point(px(x_at(values.len() - 1)), px(baseline)));
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(path, c::tint(*color, 0.10));
                }

                let mut line = PathBuilder::stroke(px(2.5));
                for (i, v) in values.iter().enumerate() {
                    let p = gpui::point(px(x_at(i)), px(y_at(*v)));
                    if i == 0 {
                        line.move_to(p);
                    } else {
                        line.line_to(p);
                    }
                }
                if let Ok(path) = line.build() {
                    window.paint_path(path, rgb(*color));
                }
            }
        },
    )
    .w(px(W))
    .h(px(height));

    // 日期轴只挑 5 个刻度，避免 180 天时挤成一团。
    let picks = axis_labels(labels, 5);
    let axis = div()
        .flex()
        .flex_row()
        .w(px(W))
        .px(px(PAD_L))
        .children(picks.into_iter().map(|label| {
            div()
                .flex_1()
                .text_size(px(10.))
                .text_color(rgb(theme::TEXT_DIM))
                .child(label)
        }));

    let legend_items: Vec<(String, u32)> = series
        .iter()
        .map(|s| {
            let peak = s.values.iter().cloned().fold(0.0_f32, f32::max);
            (
                format!("{} · 峰值 {:.1}{}", s.label, peak, s.unit),
                s.color,
            )
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(legend(&legend_items))
        .child(plot)
        .child(axis)
}

/// 从日期数组里等距取 `count` 个标签（首尾都保留）。
fn axis_labels(labels: &[String], count: usize) -> Vec<String> {
    if labels.is_empty() {
        return vec!["—".to_string()];
    }
    if labels.len() <= count {
        return labels.to_vec();
    }
    (0..count)
        .map(|i| {
            let idx = (labels.len() - 1) * i / (count - 1);
            labels[idx].clone()
        })
        .collect()
}

/// 堆叠占比条。segments = (名称, 数值, 颜色)，下方列出每段的实际数值。
pub fn stacked_bar(segments: &[(String, f32, u32)], decimals: usize, suffix: &str) -> Div {
    let total: f32 = segments.iter().map(|(_, v, _)| *v).sum();
    let total = if total <= 0.0 { 1.0 } else { total };
    let suffix = suffix.to_string();
    let bar = div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(18.))
        .overflow_hidden()
        .rounded(px(9.))
        .bg(rgb(theme::INPUT))
        .children(segments.iter().map(|(_, v, color)| {
            div()
                .h_full()
                .w(relative((v / total).clamp(0.0, 1.0)))
                .bg(rgb(*color))
        }));
    let legend_items: Vec<(String, u32)> = segments
        .iter()
        .map(|(name, v, color)| {
            let pct = v / total * 100.0;
            (
                format!("{} {:.*}{} · {:.0}%", name, decimals, v, suffix, pct),
                *color,
            )
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(bar)
        .child(legend(&legend_items))
}

/// 热力图格子：label 用于分组列标题，level 0..4 表示强度。
pub struct HeatColumn {
    pub label: String,
    pub cells: Vec<u8>,
}

/// 颜色按强度从轨道底色渐变到 `base`。
fn heat_color(base: u32, level: u8) -> u32 {
    let t = match level {
        0 => return theme::TRACK,
        1 => 0.25,
        2 => 0.45,
        3 => 0.7,
        _ => 1.0,
    };
    mix(theme::TRACK, base, t)
}

/// 日历热力图：每列一周、每列 7 格，格子按 level 着色。
pub fn heatmap(columns: &[HeatColumn], base: u32) -> Div {
    if columns.is_empty() {
        return empty_hint("这个时间范围内还没有数据");
    }
    let cells = columns.iter().map(|col| {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(col.cells.iter().map(|lv| {
                div()
                    .w(px(14.))
                    .h(px(14.))
                    .rounded(px(4.))
                    .bg(rgb(heat_color(base, *lv)))
            }))
            .child(
                div()
                    .w(px(14.))
                    .text_size(px(9.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(col.label.clone()),
            )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(4.))
                .children(cells),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("少".to_string()),
                )
                .children((0..=4).map(|lv| {
                    div()
                        .w(px(14.))
                        .h(px(14.))
                        .rounded(px(4.))
                        .bg(rgb(heat_color(base, lv)))
                }))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("多".to_string()),
                ),
        )
}

/// 应用色板：使用时间轴碎片图按应用循环取色，保证彼此可区分且与「深空玻璃」不冲突。
pub const USAGE_PALETTE: &[u32] = &[
    theme::CYAN,
    theme::ORANGE,
    theme::PURPLE,
    theme::MINT,
    theme::PINK,
    theme::ACCENT,
    theme::GREEN,
    theme::RED,
];

/// 按索引（应用排名）取色，循环复用色板。
pub fn app_color(index: usize) -> u32 {
    USAGE_PALETTE[index % USAGE_PALETTE.len()]
}

/// 使用时间轴碎片图：把一段时间（如今日）的使用时长按应用拼成一条彩色碎片带，
/// 每段宽度 = 该应用时长占当天总量的比例。下方图例给出应用、时长与百分比。
///
/// 说明：源数据只保存「天 × 来源 × 应用」的聚合秒数（不存原始事件起止时刻），
/// 因此碎片按「时长从大到小」排列、是「构成式」而非严格按真实时间先后——这是
/// 现有数据模型的诚实呈现，要换成真·时间轴需改模型保留事件级数据。
pub fn usage_timeline(segments: &[(String, f32, u32)], unit: &str) -> Div {
    if segments.is_empty() {
        return empty_hint("今天还没有使用记录");
    }
    let total: f32 = segments.iter().map(|(_, v, _)| *v).sum();
    let total = if total <= 0.0 { 1.0 } else { total };
    let unit = unit.to_string();
    let bar = div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(26.))
        .overflow_hidden()
        .rounded(px(13.))
        .bg(rgb(theme::INPUT))
        .children(segments.iter().map(|(_label, v, color)| {
            let w = (v / total).clamp(0.0, 1.0);
            div()
                .h_full()
                .w(relative(w))
                .bg(rgb(*color))
                .when(w > 0.07, |d| {
                    d.child(
                        div()
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xFFFFFF))
                                    .child(format!("{:.0}%", (w * 100.0).round())),
                            ),
                    )
                })
        }));
    let legend_items: Vec<(String, u32)> = segments
        .iter()
        .map(|(label, v, color)| {
            let pct = v / total * 100.0;
            (
                format!("{} {:.1}{} · {:.0}%", label, v, unit, pct),
                *color,
            )
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(bar)
        .child(legend(&legend_items))
}

/// 把数值映射成 0..4 的强度档位（用于热力图）。
pub fn heat_level(value: f32, max: f32) -> u8 {
    if value <= 0.0 || max <= 0.0 {
        return 0;
    }
    let r = value / max;
    if r < 0.25 {
        1
    } else if r < 0.5 {
        2
    } else if r < 0.75 {
        3
    } else {
        4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_labels_keep_first_and_last() {
        let labels: Vec<String> = (1..=30).map(|d| format!("01-{d:02}")).collect();
        let picks = axis_labels(&labels, 5);
        assert_eq!(picks.len(), 5);
        assert_eq!(picks[0], "01-01");
        assert_eq!(picks[4], "01-30");
        assert!(picks.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn axis_labels_handle_short_or_empty_input() {
        assert_eq!(axis_labels(&[], 5), vec!["—".to_string()]);
        assert_eq!(axis_labels(&["a".into(), "b".into()], 5), vec!["a", "b"]);
    }

    #[test]
    fn heat_level_maps_zero_to_empty_and_scales() {
        assert_eq!(heat_level(0.0, 10.0), 0);
        assert_eq!(heat_level(1.0, 0.0), 0);
        assert_eq!(heat_level(1.0, 10.0), 1);
        assert_eq!(heat_level(5.0, 10.0), 3);
        assert_eq!(heat_level(10.0, 10.0), 4);
    }

    #[test]
    fn heat_color_is_not_black_and_increases() {
        let c0 = heat_color(theme::GREEN, 0);
        let c4 = heat_color(theme::GREEN, 4);
        assert_eq!(c0, theme::TRACK);
        assert_eq!(c4, theme::GREEN);
        assert_ne!(c0, c4);
    }
}
