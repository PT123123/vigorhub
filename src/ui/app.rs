//! VigorHub 的主界面（「深空玻璃」版）。
//!
//! 布局：左侧 216px 分组导航 → 顶栏（状态 / 开关 / 主操作）→ 内容区。
//! 每个页面统一「眉标 + 大标题 + 说明 → 卡片内容」的层级。
//!
//! 手机地址完全由 UDP 组播自动发现，界面上不再有手填 IP 的输入框；
//! 数据图表集中在 [`crate::ui::dashboard`]，可切换 5 种视图 × 4 个时间范围。
//! 视觉积木全部来自 [`crate::ui::components`]，这里只负责组装与业务事件。

use gpui::{
    App, AsyncApp, ClickEvent, Context, Div, Entity, Focusable, FocusHandle, FontWeight, Render,
    SharedString, Window, div, px, rgb, svg,
};
use gpui::prelude::*;

use crate::model::{epoch_day_to_date, now_string, AppModel, AppUsage, Measure, SleepNight};
use crate::store;
use crate::ui::charts::{app_color, bars, bars_fmt, section, stat_card, stat_card_text, usage_timeline};
use crate::ui::components as c;
use crate::ui::dashboard::{self, DashboardView, Range};
use crate::ui::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Dashboard,
    Training,
    Band,
    Usage,
    Lan,
    Log,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Overview => "概览",
            Tab::Dashboard => "数据图表",
            Tab::Training => "训练记录",
            Tab::Band => "手环数据",
            Tab::Usage => "使用数据",
            Tab::Lan => "局域网同步",
            Tab::Log => "同步日志",
        }
    }
}

pub struct RootView {
    model: Entity<AppModel>,
    active_tab: Tab,
    dashboard_view: DashboardView,
    range: Range,
    focus_handle: FocusHandle,
}

impl RootView {
    pub fn new(model: Entity<AppModel>, cx: &mut Context<Self>) -> Self {
        // 模型变化时重绘本视图
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        let focus_handle = cx.focus_handle();
        RootView {
            model,
            active_tab: Tab::Overview,
            dashboard_view: DashboardView::Summary,
            range: Range::D14,
            focus_handle,
        }
    }

    // ---- 侧栏切换 ----
    fn show_overview(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Overview;
        cx.notify();
    }
    fn show_dashboard(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Dashboard;
        cx.notify();
    }
    fn show_training(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Training;
        cx.notify();
    }
    fn show_band(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Band;
        cx.notify();
    }
    fn show_usage(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Usage;
        cx.notify();
    }
    fn show_lan(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Lan;
        cx.notify();
    }
    fn show_log(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Log;
        cx.notify();
    }

    // ---- 同步 ----
    /// 立即同步：自动对**所有在线设备**拉取快照，不需要手填 IP。
    /// 发现是 UDP 组播完成的，后台 `lan::start_auto_sync()` 还会定时自动拉，
    /// 这个按钮只是让用户想立刻刷新时有个手动入口（托盘「同步」也走这里）。
    ///
    /// gymbuddy 目前还没接 LAN，所以用发现到的手机 IP 顺带走一次无线 ADB
    /// 补训练数据；这条链路失败只记 warn，不影响 LAN 已经拿到的手环数据。
    pub fn trigger_sync(&mut self, cx: &mut Context<Self>) {
        // ActivityWatch 使用数据（桌面 aw-qt + 手机 AW）也立即拉一轮，
        // 平时由 aw::start_polling 每 5 分钟自动轮询。
        crate::aw::pull_now();
        // 目标全部来自 UDP 组播自动发现，界面上没有任何手填地址。
        let peers = crate::lan::request_pull_all();
        let count = peers.len();
        let adb_ip = peers.first().map(|(ip, _)| ip.clone());
        self.model.update(cx, |m, cx| {
            if count == 0 {
                m.set_status("正在自动搜索设备…");
                m.log("info", "暂未发现手机，正在等待局域网组播宣告（无需填写 IP）");
            } else {
                m.set_status("正在同步…");
                m.log("info", format!("已自动发现 {count} 台设备，开始拉取快照"));
            }
            cx.notify();
        });

        let Some(ip) = adb_ip else {
            return;
        };
        let model = self.model.clone();
        cx.spawn(async move |_, app: &mut AsyncApp| {
            let outcome = crate::sync::run(&ip);
            let _ = app.update(|app: &mut App| {
                model.update(app, |m, cx| {
                    match &outcome {
                        Ok(result) => {
                            crate::sync::apply(result, m);
                            m.connected = true;
                            m.log("ok", format!("已从 {ip} 补充同步 gymbuddy 训练数据"));
                        }
                        Err(e) => {
                            m.log(
                                "warn",
                                format!("ADB 补充同步不可用（不影响局域网同步）：{e}"),
                            );
                        }
                    }
                    // 只是缓存，界面不展示、也不需要用户填写。
                    m.phone_ip = ip.clone();
                    m.set_status(if count == 0 {
                        "等待设备上线".to_string()
                    } else {
                        "同步完成".to_string()
                    });
                    if count > 0 {
                        m.last_sync_at = Some(now_string());
                    }
                    let _ = store::save(m);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// UI 同步按钮：仅做事件转发。
    fn sync(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.trigger_sync(cx);
    }

    /// 切换开机自启：写入 / 删除注册表 Run 键，并持久化状态。
    fn toggle_autostart(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        model.update(cx, |m, cx| {
            let new_state = !m.auto_start;
            let res = if new_state {
                crate::autostart::enable()
            } else {
                crate::autostart::disable()
            };
            match res {
                Ok(_) => {
                    m.auto_start = new_state;
                    // 用户显式设置过之后，启动时不再自作主张改回默认值。
                    m.autostart_configured = true;
                    m.log("ok", format!("开机自启已{}", if new_state { "开启" } else { "关闭" }));
                }
                Err(e) => {
                    m.log("error", format!("开机自启设置失败：{e}"));
                }
            }
            let _ = store::save(m);
            cx.notify();
        });
    }

    /// 切换后台自动同步（手机上线即自动拉数据，默认开）。
    fn toggle_auto_sync(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let new_state = !crate::lan::auto_sync();
        crate::lan::set_auto_sync(new_state);
        self.model.update(cx, |m, cx| {
            m.auto_sync = new_state;
            m.log(
                "info",
                format!("自动同步已{}", if new_state { "开启" } else { "关闭" }),
            );
            let _ = store::save(m);
            cx.notify();
        });
    }

    /// 启动 / 停止局域网伴随服务器。
    fn toggle_lan_server(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (enabled, port) = {
            let m = self.model.read(cx);
            (m.lan_enabled, m.lan_port)
        };
        if enabled {
            crate::lan::stop_server();
            self.model.update(cx, |m, cx| {
                m.lan_enabled = false;
                m.log("info", "已停止局域网服务");
                let _ = store::save(m);
                cx.notify();
            });
        } else {
            match crate::lan::start_server(port) {
                Ok(_) => {
                    self.model.update(cx, |m, cx| {
                        m.log(
                            "info",
                            format!("正在启动局域网服务（首选 :{port}，被占用时自动改用空闲端口）"),
                        );
                        cx.notify();
                    });
                }
                Err(e) => {
                    self.model.update(cx, |m, cx| {
                        m.log("error", format!("启动局域网服务失败：{e}"));
                        cx.notify();
                    });
                }
            }
        }
    }

    /// 向某个已发现设备发起拉取（后台线程，结果经 LAN 事件回传并自动合并）。
    fn pull_peer(&mut self, ip: String, port: u16, cx: &mut Context<Self>) {
        self.model.update(cx, |m, cx| {
            m.log("info", format!("正在从 {ip}:{port} 拉取数据"));
            cx.notify();
        });
        crate::lan::request_pull(ip, port);
    }
}

impl Focusable for RootView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let model = (*self.model.read(cx)).clone();

        div()
            .track_focus(&self.focus_handle(cx))
            .flex()
            .flex_row()
            .h_full()
            .w_full()
            .bg(rgb(theme::ROOT))
            .text_color(rgb(theme::TEXT))
            .child(self.render_sidebar(&model, cx))
            // 侧栏与主区之间一根 1px 分隔线（不依赖 border_r_* API）
            .child(div().w(px(1.)).h_full().bg(rgb(theme::STROKE)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .child(self.render_topbar(&model, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .p(px(28.))
                            .id("content-scroll")
                            .overflow_y_scroll()
                            .when(self.active_tab == Tab::Overview, |d| {
                                d.child(self.render_overview(&model))
                            })
                            .when(self.active_tab == Tab::Dashboard, |d| {
                                d.child(self.render_dashboard(&model, cx))
                            })
                            .when(self.active_tab == Tab::Training, |d| {
                                d.child(self.render_training(&model))
                            })
                            .when(self.active_tab == Tab::Band, |d| {
                                d.child(self.render_band(&model))
                            })
                            .when(self.active_tab == Tab::Usage, |d| {
                                d.child(self.render_usage(&model))
                            })
                            .when(self.active_tab == Tab::Lan, |d| {
                                d.child(self.render_lan(&model, cx))
                            })
                            .when(self.active_tab == Tab::Log, |d| {
                                d.child(self.render_log(&model))
                            }),
                    ),
            )
    }
}

impl RootView {
    // ================================================================ 侧栏

    fn render_sidebar(&self, m: &AppModel, cx: &mut Context<Self>) -> Div {
        let online = m.peers.len();
        let online_color = if online > 0 {
            theme::MINT
        } else {
            theme::TEXT_DIM
        };
        let last_sync = m
            .last_sync_at
            .clone()
            .unwrap_or_else(|| "尚未同步".to_string());

        let brand = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .px(px(18.))
            .py(px(20.))
            .child(c::icon_tile("icons/logo.svg", theme::MINT, 38.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .child("VIGORHUB"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child("桌面数据中转站"),
                    ),
            );

        let status_card = div().p(px(14.)).child(
            c::surface()
                .flex()
                .flex_col()
                .gap(px(11.))
                .p(px(14.))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(theme::TEXT_DIM))
                                .child("连接状态"),
                        )
                        .child(c::pill(
                            if online > 0 { "在线" } else { "待机" },
                            online_color,
                            true,
                        )),
                )
                .child(c::divider())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(c::dot(online_color, 7.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .child(format!("{online} 台设备在线")),
                        ),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(format!("最近同步 {last_sync}")),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child(format!(
                            "v{} · 数据仅存本机",
                            env!("CARGO_PKG_VERSION")
                        )),
                ),
        );

        div()
            .flex()
            .flex_col()
            .w(px(216.))
            .min_w(px(216.))
            .h_full()
            .bg(rgb(theme::SIDEBAR))
            .child(brand)
            .child(div().px(px(18.)).child(c::divider()))
            .child(div().px(px(20.)).py(px(12.)).child(c::group_label("数据")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .px(px(12.))
                    .children(self.tab_button(
                        "icons/overview.svg",
                        "概览",
                        self.active_tab == Tab::Overview,
                        cx.listener(Self::show_overview),
                    ))
                    .children(self.tab_button(
                        "icons/chart.svg",
                        "数据图表",
                        self.active_tab == Tab::Dashboard,
                        cx.listener(Self::show_dashboard),
                    ))
                    .children(self.tab_button(
                        "icons/training.svg",
                        "训练记录",
                        self.active_tab == Tab::Training,
                        cx.listener(Self::show_training),
                    ))
                    .children(self.tab_button(
                        "icons/band.svg",
                        "手环数据",
                        self.active_tab == Tab::Band,
                        cx.listener(Self::show_band),
                    ))
                    .children(self.tab_button(
                        "icons/usage.svg",
                        "使用数据",
                        self.active_tab == Tab::Usage,
                        cx.listener(Self::show_usage),
                    )),
            )
            .child(div().px(px(20.)).pt(px(20.)).pb(px(8.)).child(c::group_label("连接")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .px(px(12.))
                    .children(self.tab_button(
                        "icons/lan.svg",
                        "局域网",
                        self.active_tab == Tab::Lan,
                        cx.listener(Self::show_lan),
                    ))
                    .children(self.tab_button(
                        "icons/log.svg",
                        "同步日志",
                        self.active_tab == Tab::Log,
                        cx.listener(Self::show_log),
                    )),
            )
            .child(div().flex_1())
            .child(status_card)
    }

    /// 侧栏按钮：选中态是淡蓝底 + 右侧薄荷竖条，不再整块亮蓝。
    fn tab_button(
        &self,
        icon_path: &'static str,
        label: &str,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Vec<impl gpui::IntoElement> {
        let text = div()
            .flex_1()
            .text_size(px(13.))
            .text_color(if active {
                rgb(theme::TEXT)
            } else {
                rgb(theme::TEXT_MUTED)
            })
            .child(label.to_string());
        let text = if active {
            text.font_weight(FontWeight::BOLD)
        } else {
            text
        };

        vec![div()
            .id(SharedString::from(label.to_string()))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(if active {
                rgb(theme::ACCENT_SOFT)
            } else {
                c::tint(theme::CARD, 0.0)
            })
            .hover(|s| {
                s.bg(if active {
                    rgb(theme::ACCENT_SOFT)
                } else {
                    rgb(theme::CARD_HOVER)
                })
            })
            .cursor_pointer()
            .on_click(on_click)
            .child(
                svg()
                    .path(icon_path)
                    .w(px(16.))
                    .h(px(16.))
                    .text_color(if active {
                        rgb(theme::MINT)
                    } else {
                        rgb(theme::TEXT_MUTED)
                    }),
            )
            .child(text)
            .child(
                div()
                    .w(px(3.))
                    .h(px(18.))
                    .rounded(px(2.))
                    .bg(if active {
                        rgb(theme::MINT)
                    } else {
                        c::tint(theme::CARD, 0.0)
                    }),
            )]
    }

    // ================================================================ 顶栏

    fn render_topbar(&self, m: &AppModel, cx: &mut Context<Self>) -> Div {
        let online = m.peers.len();
        let discovery = if online > 0 {
            format!("已发现 {online} 台设备")
        } else {
            "等待设备上线 · 组播自动发现中".to_string()
        };
        let dot_color = if online > 0 {
            theme::MINT
        } else {
            theme::TEXT_DIM
        };
        let last_sync = m
            .last_sync_at
            .clone()
            .unwrap_or_else(|| "尚未同步".to_string());

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .h(px(76.))
            .px(px(28.))
            .bg(rgb(theme::TOPBAR))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child(self.active_tab.title()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .child(c::dot(dot_color, 7.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(format!("{discovery} · 最近同步 {last_sync}")),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(self.toggle_control(
                        "自动同步",
                        crate::lan::auto_sync(),
                        cx.listener(Self::toggle_auto_sync),
                    ))
                    .child(self.toggle_control(
                        "开机自启",
                        m.auto_start,
                        cx.listener(Self::toggle_autostart),
                    ))
                    .child(div().w(px(1.)).h(px(28.)).bg(rgb(theme::STROKE)))
                    .child(
                        c::primary_button("立即同步")
                            .id("sync-button")
                            .on_click(cx.listener(Self::sync))
                            .child(
                                svg()
                                    .path("icons/sync.svg")
                                    .w(px(14.))
                                    .h(px(14.))
                                    .text_color(rgb(theme::BUTTON_TEXT)),
                            ),
                    ),
            )
    }

    /// 「文字 + 真开关」的可点击整行。
    fn toggle_control(
        &self,
        label: &str,
        enabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl gpui::IntoElement {
        div()
            .id(SharedString::from(format!("toggle-{label}")))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(9.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(10.))
            .hover(|s| s.bg(rgb(theme::CARD_HOVER)))
            .cursor_pointer()
            .on_click(on_click)
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(if enabled {
                        rgb(theme::TEXT)
                    } else {
                        rgb(theme::TEXT_MUTED)
                    })
                    .child(label.to_string()),
            )
            .child(c::toggle_switch(enabled))
    }

    // ================================================================ 图表页

    fn render_dashboard(&self, m: &AppModel, cx: &mut Context<Self>) -> Div {
        let view_buttons: Vec<_> = DashboardView::ALL
            .iter()
            .map(|v| {
                let target = *v;
                c::segment(target.label(), target == self.dashboard_view)
                    .id(SharedString::from(format!("dash-view-{}", target.label())))
                    .on_click(cx.listener(
                        move |view: &mut RootView,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            view.dashboard_view = target;
                            cx.notify();
                        },
                    ))
            })
            .collect();
        let range_buttons: Vec<_> = Range::ALL
            .iter()
            .map(|r| {
                let target = *r;
                c::segment(target.label(), target == self.range)
                    .id(SharedString::from(format!("dash-range-{}", target.label())))
                    .on_click(cx.listener(
                        move |view: &mut RootView,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            view.range = target;
                            cx.notify();
                        },
                    ))
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(c::page_header(
                "数据图表",
                "五种视角看同一份数据 · 可选 7 / 14 / 30 天或全部范围",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child("视图"),
                    )
                    .child(c::segmented_shell().children(view_buttons))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child("范围"),
                    )
                    .child(c::segmented_shell().children(range_buttons)),
            )
            .child(dashboard::render(m, self.dashboard_view, self.range))
    }

    // ================================================================ 概览

    fn render_overview(&self, m: &AppModel) -> impl gpui::IntoElement {
        let total_records = m.records.len();
        let total_notes = m.notes.len();
        let total_sleep = m.sleeps.len();
        let total_hr = m.hr_samples.len();
        let total_measure = m.measures.len();
        let avg_sleep_hours = if m.sleeps.is_empty() {
            0.0
        } else {
            m.sleeps.iter().map(|s| s.hours()).sum::<f32>() / m.sleeps.len() as f32
        };
        let last_sleep = m.sleeps.iter().max_by_key(|s| s.epoch_day);

        let mut cards: Vec<Div> = vec![
            stat_card("训练记录", total_records as f32, rgb(theme::ACCENT)),
            stat_card("笔记", total_notes as f32, rgb(theme::PURPLE)),
            stat_card("睡眠晚数", total_sleep as f32, rgb(theme::GREEN)),
            stat_card_text("平均睡眠", format!("{avg_sleep_hours:.1} 小时"), rgb(theme::GREEN)),
            stat_card("心率样本", total_hr as f32, rgb(theme::ORANGE)),
            stat_card("心率测量", total_measure as f32, rgb(theme::RED)),
        ];
        if let Some(s) = last_sleep {
            cards.push(stat_card_text("最近一晚", s.hours_label(), rgb(theme::MINT)));
            cards.push(stat_card_text("起止时刻", s.range_label(), rgb(theme::TEXT_MUTED)));
        }
        // 今日屏幕时间（ActivityWatch 使用数据，AFK 已裁剪）
        let today = crate::model::today_epoch_day();
        cards.push(stat_card_text(
            "今日屏幕时间",
            AppUsage::duration_label(m.usage_seconds_on_day(today)),
            rgb(theme::CYAN),
        ));

        let hero = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(20.))
            .p(px(22.))
            .rounded(px(theme::R_CARD))
            .bg(c::gradient(theme::HERO_FROM, theme::HERO_TO))
            .border_1()
            .border_color(rgb(theme::STROKE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(c::eyebrow("本地优先 · 数据不上云"))
                    .child(
                        div()
                            .text_size(px(21.))
                            .font_weight(FontWeight::BOLD)
                            .child("你的健康数据，都在这台电脑上"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("同一 WiFi 下自动发现手机并定期同步，训练、睡眠、心率与屏幕时间归一到本地。"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(9.))
                    .child(c::pill(
                        format!("{} 台设备在线", m.peers.len()),
                        theme::MINT,
                        true,
                    ))
                    .child(c::pill(
                        format!("{} 条训练 / {} 晚睡眠", total_records, total_sleep),
                        theme::ACCENT,
                        true,
                    )),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(c::page_header(
                "概览",
                "训练 / 睡眠 / 心率 / 屏幕时间，一眼看清本机全部健康数据",
            ))
            .child(hero)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(14.))
                    .children(cards),
            )
            .child(self.recent_training_chart(m))
            .child(self.sleep_chart(m))
            .child(self.sleep_list(m))
    }

    fn recent_training_chart(&self, m: &AppModel) -> impl gpui::IntoElement {
        // 按训练日聚合记录数，取最近的 14 天
        use std::collections::BTreeMap;
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for r in &m.records {
            if !r.date.is_empty() {
                *counts.entry(r.date.clone()).or_insert(0) += 1;
            }
        }
        let rows: Vec<(String, f32)> = counts
            .into_iter()
            .rev()
            .take(14)
            .map(|(d, count)| (d, count as f32))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        section("最近训练 · 按训练日", bars(&rows, theme::ACCENT))
    }

    fn sleep_chart(&self, m: &AppModel) -> impl gpui::IntoElement {
        // 按 epochDay 取最近 14 晚，纵轴一律用小时。
        let mut sleeps = m.sleeps.clone();
        sleeps.sort_by_key(|s| s.epoch_day);
        let rows: Vec<(String, f32)> = sleeps
            .iter()
            .rev()
            .take(14)
            .map(|s| (epoch_day_to_date(s.epoch_day), s.hours()))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        section("最近睡眠 · 小时", bars_fmt(&rows, theme::GREEN, 1, "h"))
    }

    /// 每晚睡眠明细：表格化，时长用小时并写清「哪天几点 → 哪天几点」。
    fn sleep_list(&self, m: &AppModel) -> impl gpui::IntoElement {
        const HEADER: &[(f32, &str)] = &[
            (78., "起床日"),
            (84., "时长"),
            (210., "起止时刻"),
            (250., "睡眠阶段"),
            (60., "评分"),
        ];
        let mut sleeps: Vec<&SleepNight> = m.sleeps.iter().collect();
        sleeps.sort_by(|a, b| b.epoch_day.cmp(&a.epoch_day));
        let rows: Vec<Div> = sleeps
            .iter()
            .take(14)
            .map(|s| {
                c::table_row(
                    vec![
                        (78., s.wake_date()),
                        (84., s.hours_label()),
                        (210., s.range_label()),
                        (
                            250.,
                            format!(
                                "深 {:.1}h · 浅 {:.1}h · REM {:.1}h · 清醒 {:.1}h",
                                SleepNight::stage_hours(s.deep_minutes),
                                SleepNight::stage_hours(s.light_minutes),
                                SleepNight::stage_hours(s.rem_minutes),
                                SleepNight::stage_hours(s.awake_minutes),
                            ),
                        ),
                        (60., format!("{} 分", s.score)),
                    ],
                    Some(theme::GREEN),
                )
            })
            .collect();
        let body = if rows.is_empty() {
            c::empty_state("还没有睡眠记录", "设备同步后，每晚的时长与起止时刻会显示在这里")
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(c::table_header(HEADER))
                .child(c::table_body(rows))
        };
        section("每晚睡眠明细 · 最近 14 晚", body)
    }

    // ================================================================ 训练

    fn render_training(&self, m: &AppModel) -> impl gpui::IntoElement {
        const HEADER: &[(f32, &str)] = &[
            (100., "日期"),
            (170., "动作"),
            (110., "部位"),
            (130., "组数 / 重量"),
            (190., "备注"),
        ];
        let mut records = m.records.clone();
        records.sort_by(|a, b| {
            b.ts.unwrap_or(0).cmp(&a.ts.unwrap_or(0)).then(b.date.cmp(&a.date))
        });
        let rows: Vec<Div> = records
            .iter()
            .take(60)
            .map(|r| {
                c::table_row(
                    vec![
                        (100., r.date.clone()),
                        (170., r.action.clone().unwrap_or_default()),
                        (110., r.part.clone().unwrap_or_default()),
                        (
                            130.,
                            format!("{} × {} kg", r.reps.unwrap_or(0), r.weight.unwrap_or(0.0)),
                        ),
                        (190., r.note.clone().unwrap_or_default()),
                    ],
                    None,
                )
            })
            .collect();
        let body = if rows.is_empty() {
            c::empty_state("还没有训练记录", "gymbuddy 数据同步后会自动出现在这里")
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(c::table_header(HEADER))
                .child(c::table_body(rows))
        };

        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(c::page_header(
                "训练记录",
                "动作 / 部位 / 组数与重量 · 按最近同步时间倒序",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(14.))
                    .child(stat_card("训练记录", m.records.len() as f32, rgb(theme::ACCENT)))
                    .child(stat_card("训练笔记", m.notes.len() as f32, rgb(theme::PURPLE)))
                    .child(stat_card("HIIT", m.hiit_sessions.len() as f32, rgb(theme::ORANGE)))
                    .child(stat_card("爬楼", m.stair_sessions.len() as f32, rgb(theme::MINT))),
            )
            .child(c::panel(
                "训练明细",
                format!("共 {} 条 · 显示最近 60 条", m.records.len()),
                body,
            ))
    }

    // ================================================================ 手环

    fn render_band(&self, m: &AppModel) -> impl gpui::IntoElement {
        let avg_sleep_hours = if m.sleeps.is_empty() {
            0.0
        } else {
            m.sleeps.iter().map(|s| s.hours()).sum::<f32>() / m.sleeps.len() as f32
        };
        let avg_score = if m.sleeps.is_empty() {
            0.0
        } else {
            m.sleeps.iter().map(|s| s.score as f32).sum::<f32>() / m.sleeps.len() as f32
        };
        let max_hr = m.hr_samples.iter().map(|h| h.bpm).max().unwrap_or(0);
        let min_hr = m.hr_samples.iter().map(|h| h.bpm).min().unwrap_or(0);
        let last_sleep = m.sleeps.iter().max_by_key(|s| s.epoch_day);

        let mut sleep_cards: Vec<Div> = vec![
            stat_card("睡眠晚数", m.sleeps.len() as f32, rgb(theme::GREEN)),
            stat_card_text("平均睡眠", format!("{avg_sleep_hours:.1} 小时"), rgb(theme::GREEN)),
            stat_card("平均睡眠分", avg_score, rgb(theme::PURPLE)),
        ];
        if let Some(s) = last_sleep {
            sleep_cards.push(stat_card_text("最近一晚", s.hours_label(), rgb(theme::MINT)));
            sleep_cards.push(stat_card_text("起止时刻", s.range_label(), rgb(theme::TEXT_MUTED)));
        }

        let device_name = m
            .device_name
            .clone()
            .unwrap_or_else(|| "未连接设备".to_string());
        let device_mac = m.device_mac.clone().unwrap_or_default();
        let device_card = c::surface()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.))
            .p(px(16.))
            .child(c::icon_tile("icons/band.svg", theme::MINT, 44.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .child(device_name),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(if device_mac.is_empty() {
                                "尚未写入设备 MAC".to_string()
                            } else {
                                device_mac
                            }),
                    ),
            )
            .child(div().flex_1())
            .child(c::pill(
                if m.device_name.is_some() { "已配对" } else { "未配对" },
                if m.device_name.is_some() {
                    theme::MINT
                } else {
                    theme::TEXT_DIM
                },
                true,
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(c::page_header(
                "手环数据",
                "睡眠分期 / 心率样本 / 手环与手机闪光灯测量记录",
            ))
            .child(device_card)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(14.))
                    .children(sleep_cards),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(14.))
                    .child(stat_card("心率样本", m.hr_samples.len() as f32, rgb(theme::ORANGE)))
                    .child(stat_card("最高心率", max_hr as f32, rgb(theme::RED)))
                    .child(stat_card("最低心率", min_hr as f32, rgb(theme::ACCENT)))
                    .child(stat_card("心率测量", m.measures.len() as f32, rgb(theme::RED))),
            )
            .child(self.sleep_list(m))
            .child(self.hr_chart(m))
            .child(self.measure_list(m))
    }

    /// 心率测量记录：手环 + 手机闪光灯合并成一条时间线，逐条标来源。
    fn measure_list(&self, m: &AppModel) -> impl gpui::IntoElement {
        const HEADER: &[(f32, &str)] = &[
            (120., "测量时刻"),
            (100., "心率"),
            (110., "耗时"),
            (110., "来源"),
        ];
        let stamp = |ms: i64| {
            let (h, min, _s, mo, d) = crate::model::epoch_to_hms(ms / 1000);
            format!("{mo:02}-{d:02} {h:02}:{min:02}")
        };
        let mut sorted: Vec<&Measure> = m.measures.iter().collect();
        sorted.sort_by(|a, b| b.finished_at_millis.cmp(&a.finished_at_millis));
        let rows: Vec<Div> = sorted
            .iter()
            .take(12)
            .map(|r| {
                let color = if r.source_id() == "phone_ppg" {
                    theme::HR_SOURCE_PPG
                } else {
                    theme::HR_SOURCE_BAND
                };
                c::table_row(
                    vec![
                        (120., stamp(r.finished_at_millis)),
                        (100., format!("{} BPM", r.bpm)),
                        (110., format!("{} s", r.duration_sec)),
                        (110., r.source_label().to_string()),
                    ],
                    Some(color),
                )
            })
            .collect();
        let count = rows.len();
        let body = if count == 0 {
            c::empty_state("还没有心率测量记录", "手环 BLE 与手机闪光灯 PPG 测量会合并成一条时间线")
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(c::table_header(HEADER))
                .child(c::table_body(rows))
        };
        c::panel(
            "心率测量记录",
            format!("最近 {count} / 共 {} 条 · 蓝=手环 紫=手机闪光灯", m.measures.len()),
            body,
        )
    }

    fn hr_chart(&self, m: &AppModel) -> impl gpui::IntoElement {
        // 按小时聚合平均心率（用 atMillis 推算小时）
        use std::collections::BTreeMap;
        let mut by_hour: BTreeMap<i64, (f32, usize)> = BTreeMap::new();
        for h in &m.hr_samples {
            let hour = (h.at_millis / 3_600_000) % 24;
            let e = by_hour.entry(hour).or_insert((0.0, 0));
            e.0 += h.bpm as f32;
            e.1 += 1;
        }
        let rows: Vec<(String, f32)> = by_hour
            .iter()
            .map(|(h, (sum, n))| (format!("{h:02}时"), sum / *n as f32))
            .collect();
        section("全天平均心率 · 按小时", bars(&rows, theme::ORANGE))
    }

    // ================================================================ 使用数据

    fn render_usage(&self, m: &AppModel) -> impl gpui::IntoElement {
        let today = crate::model::today_epoch_day();
        let today_sec = m.usage_seconds_on_day(today);
        let week_days = 7;
        let week_sec: i64 = (today - week_days + 1..=today).map(|d| m.usage_seconds_on_day(d)).sum();
        let week_avg_sec = week_sec / week_days;
        let top_today = m
            .usage_top_apps(today, 1)
            .first()
            .map(|(a, _)| a.clone())
            .unwrap_or_else(|| "暂无".into());
        let sources = m.usage_by_source(today - 6);
        let active_sources = sources.len();

        // 最近 14 天的每日总时长（小时）
        let daily: Vec<(String, f32)> = (today - 13..=today)
            .map(|d| (epoch_day_to_date(d), m.usage_seconds_on_day(d) as f32 / 3600.0))
            .collect();

        // 来源标签：desktop → 桌面 (aw-qt)；其他为 adb 设备序列号
        let source_rows: Vec<(String, f32)> = sources
            .iter()
            .map(|(s, sec)| {
                let label = if s == "desktop" {
                    "桌面 (aw-qt)".to_string()
                } else {
                    format!("手机 ({s})")
                };
                (label, *sec as f32 / 3600.0)
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(c::page_header(
                "使用数据",
                "来自 ActivityWatch · 时长已用 AFK 记录裁剪，只算「人真正在用」的时间",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(14.))
                    .child(stat_card_text(
                        "今日使用",
                        AppUsage::duration_label(today_sec),
                        rgb(theme::CYAN),
                    ))
                    .child(stat_card_text(
                        "近 7 天日均",
                        AppUsage::duration_label(week_avg_sec),
                        rgb(theme::PURPLE),
                    ))
                    .child(stat_card_text("今日最常用", top_today, rgb(theme::ORANGE)))
                    .child(stat_card("数据源", active_sources as f32, rgb(theme::MINT))),
            )
            .child(c::panel(
                "今日使用时间轴 · 碎片图",
                "按应用时长占比拼成 · 数据为聚合值，非严格时间先后",
                usage_timeline(
                    &m.usage_top_apps(today, 12)
                        .iter()
                        .enumerate()
                        .map(|(i, (app, sec))| {
                            (app.clone(), *sec as f32 / 3600.0, app_color(i))
                        })
                        .collect::<Vec<_>>(),
                    "h",
                ),
            ))
            .child(c::panel(
                "每日屏幕时长 · 近 14 天",
                "单位：小时",
                bars_fmt(&daily, theme::CYAN, 1, "h"),
            ))
            .child(c::panel(
                "今日 Top 应用",
                "单位：小时",
                bars_fmt(
                    &m.usage_top_apps(today, 10)
                        .into_iter()
                        .map(|(a, s)| (a, s as f32 / 3600.0))
                        .collect::<Vec<_>>(),
                    theme::ORANGE,
                    1,
                    "h",
                ),
            ))
            .child(c::panel(
                "近 7 天 Top 应用",
                "单位：小时",
                bars_fmt(
                    &m.usage_top_apps(today - 6, 10)
                        .into_iter()
                        .map(|(a, s)| (a, s as f32 / 3600.0))
                        .collect::<Vec<_>>(),
                    theme::PURPLE,
                    1,
                    "h",
                ),
            ))
            .child(c::panel(
                "按设备 · 近 7 天",
                "单位：小时",
                bars_fmt(&source_rows, theme::MINT, 1, "h"),
            ))
    }

    // ================================================================ 局域网

    fn render_lan(&self, m: &AppModel, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let enabled = m.lan_enabled;
        let port = m.lan_port;
        let status_text = if enabled {
            format!("服务运行中 · 监听 :{port}")
        } else {
            "服务未启动".to_string()
        };
        let status_color = if enabled {
            theme::MINT
        } else {
            theme::RED
        };
        let toggle_label = if enabled { "停止服务" } else { "启动服务" };

        let server_card = c::surface()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.))
            .p(px(18.))
            .child(c::icon_tile("icons/lan.svg", status_color, 46.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .child("桌面伴随服务"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(format!(
                                "{status_text} · 端口被占用时会自动顺延并用真实端口宣告"
                            )),
                    ),
            )
            .child(div().flex_1())
            .child(c::pill(
                if enabled { "运行中" } else { "已停止" },
                status_color,
                true,
            ))
            .child(
                c::ghost_button(toggle_label)
                    .id("lan-toggle")
                    .on_click(cx.listener(Self::toggle_lan_server)),
            );

        let hints = c::surface()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(18.))
            .child(c::eyebrow("怎么连上"))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child("自动同步默认开启：手机组播上线后桌面会定期自动拉取，不需要填写 IP。手机端 App 发现本机后也会主动推送数据。"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(c::pill("同一 WiFi / 子网", theme::ACCENT, true))
                    .child(c::pill("手机端为 LAN 模式", theme::PURPLE, true))
                    .child(c::pill("防火墙放行入站", theme::ORANGE, true)),
            );

        let device_rows: Vec<Div> = m
            .peers
            .iter()
            .map(|p| {
                let ip = p.ip.clone();
                let port = p.port;
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(10.))
                    .bg(c::tint(theme::INPUT, 0.75))
                    .hover(|s| s.bg(rgb(theme::CARD_HOVER)))
                    .child(c::icon_tile("icons/logo.svg", theme::MINT, 32.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .w(px(150.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(p.alias.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme::TEXT_DIM))
                                    .child(format!("{}:{}", p.ip, p.port)),
                            ),
                    )
                    .child(c::badge(
                        p.device_type_label().to_string(),
                        theme::CYAN,
                    ))
                    .child(div().flex_1())
                    .child(
                        c::ghost_button("拉取")
                            .id(SharedString::from(format!("pull-{}", p.fingerprint)))
                            .on_click(cx.listener(
                                move |view: &mut RootView,
                                      _: &ClickEvent,
                                      _: &mut Window,
                                      cx: &mut Context<Self>| {
                                    view.pull_peer(ip.clone(), port, cx);
                                },
                            )),
                    )
            })
            .collect();
        let device_body = if device_rows.is_empty() {
            c::empty_state(
                "还没有发现设备",
                "确认手机与电脑在同一 WiFi，且手机端已开启 LAN 模式",
            )
        } else {
            c::table_body(device_rows)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(c::page_header(
                "局域网同步",
                "UDP 组播自动发现 + HTTP 伴随服务 · 全程点对点，不经过任何服务器",
            ))
            .child(server_card)
            .child(hints)
            .child(c::panel(
                "已发现设备",
                format!("{} 台", m.peers.len()),
                device_body,
            ))
    }

    // ================================================================ 日志

    fn render_log(&self, m: &AppModel) -> impl gpui::IntoElement {
        let color_for = |lvl: &str| match lvl {
            "ok" => theme::GREEN,
            "warn" => theme::ORANGE,
            "error" => theme::RED,
            _ => theme::TEXT_DIM,
        };
        let rows: Vec<Div> = m
            .log
            .iter()
            .rev()
            .map(|e| {
                let color = color_for(&e.level);
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(9.))
                    .bg(c::tint(theme::INPUT, 0.7))
                    .hover(|s| s.bg(rgb(theme::CARD_HOVER)))
                    .child(
                        div()
                            .w(px(3.))
                            .h(px(18.))
                            .rounded(px(2.))
                            .bg(rgb(color)),
                    )
                    .child(
                        div()
                            .w(px(96.))
                            .min_w(px(96.))
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(e.at.clone()),
                    )
                    .child(c::badge(e.level.clone(), color))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT))
                            .child(e.msg.clone()),
                    )
            })
            .collect();
        let body = if rows.is_empty() {
            c::empty_state("暂无日志", "同步、发现与服务状态变化会记录在这里")
        } else {
            c::table_body(rows)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(c::page_header(
                "同步日志",
                "发现 / 拉取 / 推送 / 服务状态 · 最新事件在最上方",
            ))
            .child(c::panel(
                "事件流",
                format!("{} 条", m.log.len()),
                body,
            ))
    }
}
