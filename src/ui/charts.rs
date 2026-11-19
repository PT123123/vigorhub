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

/// 24 小时睡眠钟面：午夜在正上方，顺时针一圈 24 小时；
/// 阴影扇形从入睡画到醒来，跨天时自动绕经午夜。
/// `screen` 是 ActivityWatch 屏幕活动推算的起止时刻，用内圈细弧叠加，便于和手环对比。
pub fn sleep_clock(
    bed_minutes: i64,
    wake_minutes: i64,
    screen: Option<(i64, i64)>,
    size: f32,
) -> impl IntoElement {
    let bed = bed_minutes.rem_euclid(1440) as f32;
    let wake = wake_minutes.rem_euclid(1440) as f32;
    // 跨天（如 23:10 → 07:00）时把醒来时刻顺延一圈，扇形才会绕过午夜。
    let span = if wake > bed {
        wake - bed
    } else if wake < bed {
        wake + 1440.0 - bed
    } else {
        0.0
    };
    let screen = screen.map(|(b, w)| (b.rem_euclid(1440) as f32, w.rem_euclid(1440) as f32));
    let size = size.max(72.0);

    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, _, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let cx = ox + size / 2.0;
            let cy = oy + size / 2.0;
            let r = size / 2.0 - 6.0;
            // 0 点在正上方；屏幕坐标 y 向下，角度增大即顺时针。
            let polar = |minutes: f32, radius: f32| {
                let a = minutes / 1440.0 * std::f32::consts::TAU
                    - std::f32::consts::FRAC_PI_2;
                gpui::point(px(cx + radius * a.cos()), px(cy + radius * a.sin()))
            };

            // 底盘
            let mut base = PathBuilder::fill();
            base.move_to(polar(0.0, r));
            for i in 1..=72 {
                base.line_to(polar(i as f32 * 20.0, r));
            }
            base.close();
            if let Ok(path) = base.build() {
                window.paint_path(path, c::tint(theme::TRACK, 0.55));
            }

            // 24 个小时刻度，0 / 6 / 12 / 18 点加长
            for h in 0..24 {
                let major = h % 6 == 0;
                let inner = if major { r - 9.0 } else { r - 5.0 };
                let mut tick = PathBuilder::stroke(px(if major { 1.6 } else { 1.0 }));
                tick.move_to(polar(h as f32 * 60.0, r - 1.0));
                tick.line_to(polar(h as f32 * 60.0, inner));
                if let Ok(path) = tick.build() {
                    window.paint_path(
                        path,
                        c::tint(theme::TEXT_DIM, if major { 0.9 } else { 0.45 }),
                    );
                }
            }

            // 睡眠区间：扇形填充 + 外弧描边
            if span > 0.0 {
                let steps = ((span / 1440.0) * 120.0).ceil().max(6.0) as usize;
                let at = |i: usize| polar(bed + span * i as f32 / steps as f32, r - 1.0);
                let mut sector = PathBuilder::fill();
                sector.move_to(gpui::point(px(cx), px(cy)));
                for i in 0..=steps {
                    sector.line_to(at(i));
                }
                sector.close();
                if let Ok(path) = sector.build() {
                    window.paint_path(path, c::tint(theme::MINT, 0.30));
                }

                let mut arc = PathBuilder::stroke(px(2.0));
                for i in 0..=steps {
                    let pt = at(i);
                    if i == 0 {
                        arc.move_to(pt);
                    } else {
                        arc.line_to(pt);
                    }
                }
                if let Ok(path) = arc.build() {
                    window.paint_path(path, rgb(theme::MINT));
                }
            }

            // 屏幕推算区间：内圈蓝色细弧，和手环扇形对照看。
            if let Some((screen_bed, screen_wake)) = screen {
                let screen_span = if screen_wake > screen_bed {
                    screen_wake - screen_bed
                } else if screen_wake < screen_bed {
                    screen_wake + 1440.0 - screen_bed
                } else {
                    0.0
                };
                if screen_span > 0.0 {
                    let steps = ((screen_span / 1440.0) * 120.0).ceil().max(6.0) as usize;
                    let mut arc = PathBuilder::stroke(px(1.6));
                    for i in 0..=steps {
                        let pt = polar(
                            screen_bed + screen_span * i as f32 / steps as f32,
                            r - 8.0,
                        );
                        if i == 0 {
                            arc.move_to(pt);
                        } else {
                            arc.line_to(pt);
                        }
                    }
                    if let Ok(path) = arc.build() {
                        window.paint_path(path, rgb(theme::ACCENT));
                    }
                }
            }
        },
    )
    .w(px(size))
    .h(px(size))
}

/// 主页的一晚：钟面 + 日期；鼠标移上去高亮并露出具体的入睡 / 醒来时刻。
/// `band` 是手环给的范围，`screen` 是设备活动推算的范围（`screen_label` 说明
/// 是「手机未用」还是「电脑熄屏」）；手环缺失时直接用推算范围画主扇形。
pub fn sleep_clock_tile(
    label: &str,
    band: Option<(i64, i64)>,
    screen: Option<(i64, i64)>,
    screen_label: &str,
    size: f32,
) -> Div {
    let primary = band.or(screen).unwrap_or((0, 0));
    let (bed, wake) = (primary.0.rem_euclid(1440), primary.1.rem_euclid(1440));
    let span = if wake > bed {
        wake - bed
    } else if wake < bed {
        wake + 1440 - bed
    } else {
        0
    };
    // 手环和屏幕都有时才叠加内圈蓝弧；只有屏幕时它就是主扇形。
    let overlay = if band.is_some() { screen } else { None };
    let group = format!("sleep-tile-{label}-{bed}-{wake}");
    let mut detail = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(1.))
        .opacity(0.)
        .group_hover(group.clone(), |s| s.opacity(1.))
        .child(
            div()
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::MINT))
                .child(format!(
                    "{:02}:{:02} → {:02}:{:02}",
                    bed / 60,
                    bed % 60,
                    wake / 60,
                    wake % 60
                )),
        )
        .child(
            div()
                .text_size(px(10.))
                .text_color(rgb(theme::TEXT_DIM))
                .child(format!(
                    "{:.1} 小时 · {}",
                    span as f32 / 60.0,
                    if band.is_some() { "手环" } else { screen_label }
                )),
        );
    if let Some((sb, sw)) = overlay {
        let sb = sb.rem_euclid(1440);
        let sw = sw.rem_euclid(1440);
        // 跨天时补一圈，悬停里显示的时长才和钟面扇形一致。
        let screen_span = if sw >= sb { sw - sb } else { sw + 1440 - sb };
        detail = detail.child(
            div()
                .text_size(px(10.))
                .text_color(rgb(theme::ACCENT))
                .child(format!(
                    "{screen_label} {:02}:{:02} → {:02}:{:02} · {:.1} 小时",
                    sb / 60,
                    sb % 60,
                    sw / 60,
                    sw % 60,
                    screen_span as f32 / 60.0
                )),
        );
    }

    div()
        .group(group)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .p(px(8.))
        .rounded(px(12.))
        .hover(|s| s.bg(c::tint(theme::CARD_HOVER, 0.75)))
        .child(sleep_clock(bed, wake, overlay, size))
        .child(
            div()
                .text_size(px(10.))
                .text_color(rgb(theme::TEXT_DIM))
                .child(label.to_string()),
        )
        // 悬停前只占位不显示，避免布局跳动。
        .child(detail)
}

/// 训练日历的一格：哪天、练了什么部位、是否还没到。
pub struct CalCell {
    pub epoch_day: i64,
    pub color: Option<u32>,
    pub future: bool,
}

/// 训练部位日历：每列一周（周一→周日），`color` 有值表示那天练了，
/// 颜色就是当天的主要训练部位；格子里直接写日期，顶部标月份、左侧标星期。
pub fn part_calendar(
    columns: &[Vec<CalCell>],
    month_labels: &[Option<String>],
    legend_items: &[(String, u32)],
) -> Div {
    if columns.is_empty() {
        return empty_hint("还没有训练记录");
    }
    const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
    const CELL: f32 = 16.;
    const GAP: f32 = 4.;
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(6.))
                // 左侧星期标签：与右侧 7 行格子逐行对齐。
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(GAP))
                        .child(div().h(px(12.)))
                        .children(WEEKDAYS.iter().map(|day| {
                            div()
                                .w(px(10.))
                                .h(px(CELL))
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .text_size(px(9.))
                                        .text_color(rgb(theme::TEXT_DIM))
                                        .child(*day),
                                )
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(GAP))
                        // 顶部月份标签：列宽与下面的格子一致。
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(GAP))
                                .children(columns.iter().enumerate().map(|(i, _)| {
                                    div().w(px(CELL)).h(px(12.)).child(
                                        div()
                                            .text_size(px(9.))
                                            .whitespace_nowrap()
                                            .text_color(rgb(theme::TEXT_DIM))
                                            .child(
                                                month_labels
                                                    .get(i)
                                                    .cloned()
                                                    .flatten()
                                                    .unwrap_or_default(),
                                            ),
                                    )
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(GAP))
                                .children(columns.iter().map(|week| {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(GAP))
                                        .children(week.iter().map(|cell| {
                                            let trained = cell.color.is_some();
                                            let bg = cell
                                                .color
                                                .map(rgb)
                                                .unwrap_or_else(|| rgb(theme::TRACK));
                                            let text_color = if trained {
                                                rgb(theme::INPUT)
                                            } else {
                                                c::tint(theme::TEXT_DIM, 0.55)
                                            };
                                            let label = if cell.future {
                                                String::new()
                                            } else {
                                                let iso = crate::model::epoch_day_to_iso(cell.epoch_day);
                                                iso[8..10].trim_start_matches('0').to_string()
                                            };
                                            div()
                                                .w(px(CELL))
                                                .h(px(CELL))
                                                .rounded(px(4.))
                                                .bg(bg)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    div()
                                                        .text_size(px(9.))
                                                        .text_color(text_color)
                                                        .child(label),
                                                )
                                        }))
                                })),
                        ),
                ),
        )
        .child(legend(legend_items))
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
