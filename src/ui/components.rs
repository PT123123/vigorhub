//! 设计系统组件：新界面里所有可复用的视觉积木。
//!
//! 这里只负责「长什么样」，不持有任何状态、不绑任何事件：需要交互的元素
//! （按钮 / 开关 / 分段项）都返回 `Div`，由调用方继续 `.id(...).on_click(...)`。
//! 这样样式集中在一处，业务逻辑仍留在 app.rs。

use gpui::{
    div, linear_color_stop, linear_gradient, px, rgb, svg, Background, Div,
    FontWeight, IntoElement, Rgba, SharedString,
};
use gpui::prelude::*;

use crate::ui::theme as t;

/// 给颜色加透明度（用于淡底、网格、分隔线）。
pub fn tint(color: u32, a: f32) -> Rgba {
    let mut c = rgb(color);
    c.a = a;
    c
}

/// 给已有颜色改透明度（KPI / 图表拿到的是 `Rgba` 而不是 `u32`）。
pub fn tint_rgba(color: Rgba, a: f32) -> Rgba {
    let mut c = color;
    c.a = a;
    c
}

/// 从左到右的线性渐变背景。
pub fn gradient(from: u32, to: u32) -> Background {
    linear_gradient(
        90.0,
        linear_color_stop(rgb(from), 0.0),
        linear_color_stop(rgb(to), 1.0),
    )
}

/// 带 alpha 的渐变（用于装饰性细条，右端淡出）。
pub fn gradient_fade(from: Rgba, to: Rgba) -> Background {
    linear_gradient(
        90.0,
        linear_color_stop(from, 0.0),
        linear_color_stop(to, 1.0),
    )
}

// ---------------------------------------------------------------- 基础表面

/// 统一卡片表面：大圆角 + 极细描边，去掉旧版满屏硬边框小方块的感觉。
pub fn surface() -> Div {
    div()
        .bg(rgb(t::CARD))
        .rounded(px(t::R_CARD))
        .border_1()
        .border_color(rgb(t::STROKE))
        .p(px(t::GAP_BASE))
}

/// 一条极淡的分隔线。
pub fn divider() -> Div {
    div().h(px(1.)).w_full().bg(rgb(t::STROKE))
}

/// 彩色小圆点（状态灯 / 图例 / 色标）。
pub fn dot(color: u32, size: f32) -> Div {
    div()
        .w(px(size))
        .h(px(size))
        .min_w(px(size))
        .rounded(px(size / 2.0))
        .bg(rgb(color))
}

/// 图标底片：淡彩圆角方块里放一个单色 SVG。
pub fn icon_tile(path: &'static str, color: u32, size: f32) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(size))
        .h(px(size))
        .min_w(px(size))
        .rounded(px(t::R_CONTROL))
        .bg(tint(color, 0.14))
        .child(
            svg()
                .path(path)
                .w(px(size * 0.52))
                .h(px(size * 0.52))
                .text_color(rgb(color)),
        )
}

/// 顶部小标签（章节眉标），薄荷青、字号小，用来建立页面层级。
pub fn eyebrow(text: &str) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(t::MINT))
        .child(text.to_string())
}

/// 侧栏分组标题。
pub fn group_label(text: &str) -> Div {
    div()
        .text_size(px(10.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(t::TEXT_DIM))
        .child(text.to_string())
}

/// 页面大标题区：眉标 → 标题 → 一行说明。
pub fn page_header(title: &str, description: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(t::GAP_BASE))
        .child(eyebrow("VIGORHUB / 健康数据台"))
        .child(
            div()
                .text_size(px(26.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(t::TEXT))
                .child(title.to_string()),
        )
        .when(!description.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(t::TEXT_MUTED))
                    .child(description.to_string()),
            )
        })
}

/// 带标题的内容面板：标题行 → 细分隔线 → 内容。
pub fn panel(title: &str, hint: impl Into<SharedString>, body: impl IntoElement) -> Div {
    let hint = hint.into().to_string();
    let has_hint = !hint.is_empty();
    let head = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(t::GAP_BASE))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(t::GAP_BASE))
                .child(dot(t::MINT, 6.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(t::TEXT))
                        .child(title.to_string()),
                ),
        )
        .when(has_hint, |d| {
            d.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(t::TEXT_DIM))
                    .child(hint),
            )
        });

    surface()
        .flex()
        .flex_col()
        .gap(px(t::GAP_MEDIUM))
        .p(px(t::PAD_CARD))
        .child(head)
        .child(divider())
        .child(body)
}

/// 空状态：居中、克制，不再是一片白字提示。
pub fn empty_state(title: &str, hint: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(t::GAP_BASE))
        .py(px(t::GAP_LARGE))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(40.))
                .h(px(40.))
                .rounded(px(t::R_PILL))
                .bg(tint(t::MINT, 0.09))
                .child(dot(t::MINT, 9.)),
        )
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(t::TEXT))
                .child(title.to_string()),
        )
        .when(!hint.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(t::TEXT_DIM))
                    .child(hint.to_string()),
            )
        })
}

// ---------------------------------------------------------------- 徽章 / KPI

/// 状态胶囊：淡彩底 + 彩色文字 + 前置状态灯。
pub fn pill(label: impl Into<SharedString>, color: u32, with_dot: bool) -> Div {
    let base = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(7.))
        .px(px(11.))
        .py(px(6.))
        .rounded(px(t::R_PILL))
        .bg(tint(color, 0.12));
    let base = if with_dot {
        base.child(dot(color, 6.))
    } else {
        base
    };
    base.child(
        div()
            .text_size(px(11.))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(color))
            .child(label.into()),
    )
}

/// 纯文字小徽章（日志等级、来源标签）。
pub fn badge(label: impl Into<SharedString>, color: u32) -> Div {
    div()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(6.))
        .bg(tint(color, 0.13))
        .child(
            div()
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .child(label.into()),
        )
}

/// KPI 卡片：色点 + 标签 / 大数值 / 底部渐隐色条。
pub fn kpi(label: &str, value: impl Into<SharedString>, color: Rgba) -> Div {
    surface()
        .flex()
        .flex_col()
        .gap(px(t::GAP_MEDIUM))
        .w(px(176.))
        .min_w(px(176.))
        .p(px(t::PAD_ELEMENT))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(t::GAP_BASE))
                .child(dot_rgba(color, 7.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(t::TEXT_MUTED))
                        .child(label.to_string()),
                ),
        )
        .child(
            div()
                .text_size(px(26.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(t::TEXT))
                .child(value.into()),
        )
        .child(
            div()
                .h(px(3.))
                .w_full()
                .rounded(px(2.))
                .bg(gradient_fade(tint_rgba(color, 0.75), tint_rgba(color, 0.0))),
        )
}

fn dot_rgba(color: Rgba, size: f32) -> Div {
    div()
        .w(px(size))
        .h(px(size))
        .min_w(px(size))
        .rounded(px(size / 2.0))
        .bg(color)
}

// ---------------------------------------------------------------- 控件样式

/// 主操作按钮（深蓝渐变 + 白字）。返回 Div，调用方再挂 id / on_click。
pub fn primary_button(label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(t::GAP_BASE))
        .px(px(16.))
        .h(px(36.))
        .rounded(px(t::R_CONTROL))
        .bg(gradient(t::BTN_FROM, t::BTN_TO))
        .hover(|s| s.bg(gradient(t::BTN_HOVER_FROM, t::BTN_HOVER_TO)))
        .text_color(rgb(t::BUTTON_TEXT))
        .text_size(px(13.))
        .font_weight(FontWeight::BOLD)
        .cursor_pointer()
        .child(label.into())
}

/// 次级按钮：透明底 + 细描边。
pub fn ghost_button(label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(t::GAP_BASE))
        .px(px(14.))
        .h(px(34.))
        .rounded(px(t::R_CONTROL))
        .bg(rgb(t::ELEVATED))
        .border_1()
        .border_color(rgb(t::BORDER))
        .hover(|s| s.bg(rgb(t::CARD_HOVER)))
        .text_color(rgb(t::TEXT_MUTED))
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .cursor_pointer()
        .child(label.into())
}

/// 真·开关：轨道 + 滑块。绿色=开，灰=关；调用方挂 id / on_click。
pub fn toggle_switch(enabled: bool) -> Div {
    let track = div()
        .flex()
        .flex_row()
        .items_center()
        .w(px(36.))
        .h(px(20.))
        .min_w(px(36.))
        .px(px(3.))
        .rounded(px(10.))
        .bg(if enabled {
            rgb(t::MINT_DARK)
        } else {
            rgb(t::SLATE)
        });
    let knob = div()
        .w(px(14.))
        .h(px(14.))
        .rounded(px(7.))
        .bg(rgb(0xFFFFFF));
    if enabled {
        track.justify_end().child(knob)
    } else {
        track.justify_start().child(knob)
    }
}

/// 分段控件外壳（视图 / 范围切换用）。
pub fn segmented_shell() -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(12.))
        .bg(rgb(t::INPUT))
        .border_1()
        .border_color(rgb(t::STROKE))
}

/// 分段项：选中淡蓝底 + 亮蓝字，未选中透明 + 灰字。
pub fn segment(label: impl Into<SharedString>, active: bool) -> Div {
    div()
        .px(px(13.))
        .py(px(6.))
        .rounded(px(9.))
        .bg(if active {
            rgb(t::ACCENT_SOFT)
        } else {
            tint(t::CARD, 0.0)
        })
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .text_color(if active {
            rgb(t::ACCENT)
        } else {
            rgb(t::TEXT_MUTED)
        })
        .hover(|s| {
            if active {
                s.bg(rgb(t::ACCENT_SOFT))
            } else {
                s.bg(rgb(t::CARD_HOVER))
            }
        })
        .cursor_pointer()
        .child(label.into())
}

// ---------------------------------------------------------------- 表格

/// 表头：统一淡色小字 + 列宽。
pub fn table_header(cols: &[(f32, &str)]) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(t::GAP_BASE))
        .px(px(12.))
        .py(px(8.))
        .children(cols.iter().map(|(w, label)| {
            div()
                .w(px(*w))
                .min_w(px(*w))
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(t::TEXT_DIM))
                .child((*label).to_string())
        }))
}

/// 表格数据行：圆角内凹底 + 悬停高亮，可选前置色条。
pub fn table_row(cols: Vec<(f32, String)>, lead: Option<u32>) -> Div {
    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(t::GAP_BASE))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(t::R_CONTROL))
        .bg(tint(t::INPUT, 0.75))
        .hover(|s| s.bg(rgb(t::CARD_HOVER)))
        .children(cols.into_iter().map(|(w, text)| {
            div()
                .w(px(w))
                .min_w(px(w))
                .text_size(px(12.))
                .text_color(rgb(t::TEXT))
                .child(text)
        }));
    match lead {
        Some(color) => row.child(
            div()
                .w(px(3.))
                .h(px(16.))
                .rounded(px(2.))
                .bg(rgb(color)),
        ),
        None => row,
    }
}

/// 表格容器：行之间留细缝，不再每行一个硬边框。
pub fn table_body(rows: Vec<Div>) -> Div {
    div().flex().flex_col().gap(px(t::GAP_BASE)).children(rows)
}
