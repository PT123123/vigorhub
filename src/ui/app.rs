//! 健康运动 的主界面：顶栏（自动发现 + 同步 + 自启开关）、侧边栏、内容区。
//!
//! 手机地址完全由 UDP 组播自动发现，界面上不再有手填 IP 的输入框；
//! 数据图表集中在 [`crate::ui::dashboard`]，可切换 5 种视图 × 4 个时间范围。

use gpui::{
    App, AsyncApp, ClickEvent, Context, Div, Entity, Focusable, FocusHandle, FontWeight, Render,
    SharedString, Window, div, px, rgb, svg,
};
use gpui::prelude::*;

use crate::model::{epoch_day_to_date, now_string, AppModel, AppUsage, Measure, SleepNight};
use crate::store;
use crate::ui::charts::{bars, bars_fmt, section, stat_card, stat_card_text};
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
        let status_color = if model.connected {
            rgb(theme::GREEN)
        } else {
            rgb(theme::TEXT_MUTED)
        };
        let discovery_color = if model.peers.is_empty() {
            rgb(theme::TEXT_MUTED)
        } else {
            rgb(theme::GREEN)
        };

        div()
            .track_focus(&self.focus_handle(cx))
            .flex()
            .flex_row()
            .h_full()
            .w_full()
            .bg(rgb(theme::ROOT))
            .text_color(rgb(theme::TEXT))
            // ===== 侧边栏 =====
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(150.))
                    .h_full()
                    .bg(rgb(theme::SIDEBAR))
                    .text_color(rgb(theme::BUTTON_TEXT))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .p(px(16.))
                            .text_size(px(18.))
                            .font_weight(FontWeight::BOLD)
                            .child(
                                svg()
                                    .path("icons/logo.svg")
                                    .w(px(22.))
                                    .h(px(22.))
                                    .text_color(rgb(theme::ACCENT)),
                            )
                            .child("健康运动"),
                    )
                    .children(self.tab_button("icons/overview.svg", "概览", self.active_tab == Tab::Overview, cx.listener(Self::show_overview)))
                    .children(self.tab_button("icons/chart.svg", "图表", self.active_tab == Tab::Dashboard, cx.listener(Self::show_dashboard)))
                    .children(self.tab_button("icons/training.svg", "训练", self.active_tab == Tab::Training, cx.listener(Self::show_training)))
                    .children(self.tab_button("icons/band.svg", "手环", self.active_tab == Tab::Band, cx.listener(Self::show_band)))
                    .children(self.tab_button("icons/usage.svg", "使用", self.active_tab == Tab::Usage, cx.listener(Self::show_usage)))
                    .children(self.tab_button("icons/lan.svg", "局域网", self.active_tab == Tab::Lan, cx.listener(Self::show_lan)))
                    .children(self.tab_button("icons/log.svg", "日志", self.active_tab == Tab::Log, cx.listener(Self::show_log))),
            )
            // ===== 主区域 =====
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    // 顶栏
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.))
                            .p(px(12.))
                            .bg(rgb(theme::TOPBAR))
                            .border_b_1()
                            .border_color(rgb(theme::BORDER))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::BOLD)
                                            .child("自动发现"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(discovery_color)
                                            .child(if model.peers.is_empty() {
                                                "等待手机上线…".to_string()
                                            } else {
                                                format!("已发现 {} 台设备", model.peers.len())
                                            }),
                                    ),
                            )
                            .child(self.sync_button(cx))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(status_color)
                                    .child(model.status.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(format!(
                                        "最近同步：{}",
                                        model.last_sync_at.clone().unwrap_or_else(|| "无".into())
                                    )),
                            )
                            .child(self.auto_sync_button(cx))
                            .child(self.autostart_button(cx)),
                    )
                    // 内容
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .p(px(16.))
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
    /// 侧栏按钮：返回包含单个按钮的迭代器（以便用 .children 拼接）。
    fn tab_button(
        &self,
        icon_path: &'static str,
        label: &str,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Vec<impl gpui::IntoElement> {
        let bg = if active {
            rgb(theme::ACCENT)
        } else {
            rgb(theme::SIDEBAR)
        };
        let icon_color = if active {
            rgb(theme::BUTTON_TEXT)
        } else {
            rgb(theme::TEXT_MUTED)
        };
        vec![div()
            .id(SharedString::from(label.to_string()))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .p(px(12.))
            .px(px(16.))
            .bg(bg)
            .text_size(px(14.))
            .cursor_pointer()
            .on_click(on_click)
            .hover(|s| s.bg(if active { rgb(theme::ACCENT_DARK) } else { rgb(theme::CARD_HOVER) }))
            .child(
                svg()
                    .path(icon_path)
                    .w(px(16.))
                    .h(px(16.))
                    .text_color(icon_color),
            )
            .child(label.to_string())]
    }

    fn sync_button(&self, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        div()
            .id("sync-button")
            .p(px(8.))
            .px(px(18.))
            .h(px(34.))
            .bg(rgb(theme::ACCENT))
            .hover(|s| s.bg(rgb(theme::ACCENT_DARK)))
            .rounded(px(6.))
            .text_color(rgb(theme::BUTTON_TEXT))
            .text_size(px(14.))
            .font_weight(FontWeight::BOLD)
            .cursor_pointer()
            .on_click(cx.listener(Self::sync))
            .child("立即同步")
    }

    /// 开机自启开关：绿色=已开启，灰色=未开启，点击切换并写注册表。
    fn autostart_button(&self, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let enabled = self.model.read(cx).auto_start;
        let label = if enabled { "开机自启：开" } else { "开机自启：关" };
        let bg = if enabled { rgb(theme::GREEN) } else { rgb(theme::SLATE) };
        div()
            .id("autostart-button")
            .p(px(8.))
            .px(px(14.))
            .h(px(34.))
            .bg(bg)
            .rounded(px(6.))
            .text_color(rgb(theme::BUTTON_TEXT))
            .text_size(px(13.))
            .font_weight(FontWeight::BOLD)
            .cursor_pointer()
            .on_click(cx.listener(Self::toggle_autostart))
            .hover(|s| s.bg(if enabled { rgb(theme::GREEN_DARK) } else { rgb(theme::SLATE_DARK) }))
            .child(label)
    }

    /// 后台自动同步开关（手机组播上线即自动拉数据，默认开）。
    fn auto_sync_button(&self, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let enabled = crate::lan::auto_sync();
        let label = if enabled { "自动同步：开" } else { "自动同步：关" };
        let bg = if enabled {
            rgb(theme::GREEN_DARK)
        } else {
            rgb(theme::SLATE)
        };
        div()
            .id("auto-sync-button")
            .p(px(8.))
            .px(px(12.))
            .h(px(34.))
            .bg(bg)
            .rounded(px(6.))
            .text_color(rgb(theme::BUTTON_TEXT))
            .text_size(px(12.))
            .font_weight(FontWeight::BOLD)
            .cursor_pointer()
            .on_click(cx.listener(Self::toggle_auto_sync))
            .hover(|s| s.bg(if enabled { rgb(theme::GREEN) } else { rgb(theme::SLATE_DARK) }))
            .child(label)
    }

    /// 图表页：视图切换 + 时间范围切换 + 对应视图内容。
    fn render_dashboard(&self, m: &AppModel, cx: &mut Context<Self>) -> Div {
        // `.id()` 会把 Div 变成 Stateful<Div>，这里让编译器自己推断具体类型。
        let view_buttons: Vec<_> = DashboardView::ALL
            .iter()
            .map(|v| {
                let target = *v;
                let active = target == self.dashboard_view;
                div()
                    .id(SharedString::from(format!("dash-view-{}", target.label())))
                    .px(px(14.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(if active {
                        rgb(theme::ACCENT)
                    } else {
                        rgb(theme::CARD)
                    })
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .text_size(px(13.))
                    .text_color(if active {
                        rgb(theme::BUTTON_TEXT)
                    } else {
                        rgb(theme::TEXT_MUTED)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(
                        move |view: &mut RootView,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            view.dashboard_view = target;
                            cx.notify();
                        },
                    ))
                    .child(target.label())
            })
            .collect();
        let range_buttons: Vec<_> = Range::ALL
            .iter()
            .map(|r| {
                let target = *r;
                let active = target == self.range;
                div()
                    .id(SharedString::from(format!("dash-range-{}", target.label())))
                    .px(px(12.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(if active {
                        rgb(theme::ACCENT_DARK)
                    } else {
                        rgb(theme::CARD)
                    })
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .text_size(px(12.))
                    .text_color(rgb(theme::BUTTON_TEXT))
                    .cursor_pointer()
                    .on_click(cx.listener(
                        move |view: &mut RootView,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            view.range = target;
                            cx.notify();
                        },
                    ))
                    .child(target.label())
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("视图"),
                    )
                    .children(view_buttons),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child("范围"),
                    )
                    .children(range_buttons),
            )
            .child(dashboard::render(m, self.dashboard_view, self.range))
    }

    // ---- 概览 ----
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
            cards.push(stat_card_text("最近一晚", s.hours_label(), rgb(theme::GREEN)));
            cards.push(stat_card_text("起止时刻", s.range_label(), rgb(theme::TEXT_MUTED)));
        }
        // 今日屏幕时间（ActivityWatch 使用数据，AFK 已裁剪）
        let today = crate::model::today_epoch_day();
        cards.push(stat_card_text(
            "今日屏幕时间",
            AppUsage::duration_label(m.usage_seconds_on_day(today)),
            rgb(theme::ACCENT),
        ));

        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child("概览"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.))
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
            .map(|(d, c)| (d, c as f32))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        section("最近训练（按训练日）", bars(&rows, theme::ACCENT))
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
        section("最近睡眠（小时）", bars_fmt(&rows, theme::GREEN, 1, "h"))
    }

    /// 每晚睡眠明细：时长用小时，并写清「哪天几点 → 哪天几点」。
    fn sleep_list(&self, m: &AppModel) -> impl gpui::IntoElement {
        let mut sleeps: Vec<&SleepNight> = m.sleeps.iter().collect();
        sleeps.sort_by(|a, b| b.epoch_day.cmp(&a.epoch_day));
        let rows: Vec<Div> = sleeps
            .iter()
            .take(14)
            .map(|s| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .p(px(8.))
                    .bg(rgb(theme::CARD))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .child(
                        div()
                            .w(px(70.))
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(s.wake_date()),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::GREEN))
                            .child(s.hours_label()),
                    )
                    .child(
                        div()
                            .w(px(210.))
                            .text_size(px(12.))
                            .child(s.range_label()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(format!(
                                "深 {:.1}h · 浅 {:.1}h · REM {:.1}h · 清醒 {:.1}h",
                                SleepNight::stage_hours(s.deep_minutes),
                                SleepNight::stage_hours(s.light_minutes),
                                SleepNight::stage_hours(s.rem_minutes),
                                SleepNight::stage_hours(s.awake_minutes),
                            )),
                    )
                    .child(
                        div()
                            .w(px(58.))
                            .text_size(px(12.))
                            .text_color(rgb(theme::PURPLE))
                            .child(format!("{} 分", s.score)),
                    )
            })
            .collect();
        let body = if rows.is_empty() {
            div()
                .text_size(px(13.))
                .text_color(rgb(theme::TEXT_MUTED))
                .child("还没有睡眠记录".to_string())
        } else {
            div().flex().flex_col().gap(px(4.)).children(rows)
        };
        section("每晚睡眠明细（小时 + 起止时刻）", body)
    }

    // ---- 训练 ----
    fn render_training(&self, m: &AppModel) -> impl gpui::IntoElement {
        let mut records = m.records.clone();
        records.sort_by(|a, b| {
            b.ts.unwrap_or(0).cmp(&a.ts.unwrap_or(0)).then(b.date.cmp(&a.date))
        });
        let shown = records.iter().take(60);
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(format!(
                        "训练记录（共 {} 条，显示最近 60 条）",
                        m.records.len()
                    )),
            )
            .children(shown.map(|r| {
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.))
                    .p(px(8.))
                    .bg(rgb(theme::CARD))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .child(div().w(px(96.)).text_size(px(13.)).text_color(rgb(theme::TEXT_MUTED)).child(r.date.clone()))
                    .child(div().flex_1().text_size(px(14.)).child(format!(
                        "{} / {}  {}×{}kg",
                        r.action.clone().unwrap_or_default(),
                        r.part.clone().unwrap_or_default(),
                        r.reps.unwrap_or(0),
                        r.weight.unwrap_or(0.0)
                    )))
                    .child(div().w(px(120.)).text_size(px(12.)).text_color(rgb(theme::TEXT_DIM)).child(r.note.clone().unwrap_or_default()))
            }))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .child(format!(
                        "笔记 {} 条 · HIIT {} 次 · 爬楼 {} 次",
                        m.notes.len(),
                        m.hiit_sessions.len(),
                        m.stair_sessions.len()
                    )),
            )
    }

    // ---- 手环 ----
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
            sleep_cards.push(stat_card_text("最近一晚", s.hours_label(), rgb(theme::GREEN)));
            sleep_cards.push(stat_card_text("起止时刻", s.range_label(), rgb(theme::TEXT_MUTED)));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child("手环数据"))
            .child(
                div()
                    .text_size(px(14.))
                    .child(format!(
                        "设备：{}（{}）",
                        m.device_name.clone().unwrap_or_else(|| "未连接".into()),
                        m.device_mac.clone().unwrap_or_default()
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.))
                    .children(sleep_cards),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.))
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
    ///
    /// 之前 `measures` 只被画成一个数量统计卡，bpm / 时刻 / 耗时一个都不显示；
    /// 现在两种来源的数据混在一起，不标出处就没法判断某个读数该信哪个。
    fn measure_list(&self, m: &AppModel) -> impl gpui::IntoElement {
        let stamp = |ms: i64| {
            let (h, min, _s, mo, d) = crate::model::epoch_to_hms(ms / 1000);
            format!("{mo:02}-{d:02} {h:02}:{min:02}")
        };
        let mut sorted: Vec<&Measure> = m.measures.iter().collect();
        sorted.sort_by(|a, b| b.finished_at_millis.cmp(&a.finished_at_millis));
        let shown: Vec<_> = sorted
            .iter()
            .take(12)
            .map(|r| {
                let color = if r.source_id() == "phone_ppg" {
                    theme::HR_SOURCE_PPG
                } else {
                    theme::HR_SOURCE_BAND
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .p(px(8.))
                    .bg(rgb(theme::CARD))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(theme::BORDER))
                    .child(
                        div()
                            .w(px(112.))
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(stamp(r.finished_at_millis)),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::RED))
                            .child(format!("{} BPM", r.bpm)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(format!("耗时 {}s", r.duration_sec)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(color))
                            .child(r.source_label().to_string()),
                    )
            })
            .collect();

        let count = shown.len();
        let body = if count == 0 {
            div()
                .text_size(px(13.))
                .text_color(rgb(theme::TEXT_MUTED))
                .child("还没有心率测量记录".to_string())
        } else {
            div().flex().flex_col().gap(px(4.)).children(shown)
        };
        section(
            &format!("心率测量记录（最近 {count} / 共 {} 条 · 蓝=手环 紫=手机闪光灯）", m.measures.len()),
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
        section("全天平均心率（按小时）", bars(&rows, theme::ORANGE))
    }

    // ---- 使用数据（ActivityWatch：桌面 aw-qt + 手机 AW）----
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
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::BOLD)
                            .child("使用数据"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(
                                "来自 ActivityWatch：桌面 aw-qt（本机 5600 端口）与手机 AW（adb 端口转发自动接入），\
                                 每 5 分钟自动增量拉取；时长已用 AFK 记录裁剪，即「人真正在用」的时间。",
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(stat_card_text(
                        "今日使用",
                        AppUsage::duration_label(today_sec),
                        rgb(theme::ACCENT),
                    ))
                    .child(stat_card_text(
                        "近 7 天日均",
                        AppUsage::duration_label(week_avg_sec),
                        rgb(theme::PURPLE),
                    ))
                    .child(stat_card_text("今日最常用", top_today, rgb(theme::ORANGE)))
                    .child(stat_card("数据源", active_sources as f32, rgb(theme::GREEN))),
            )
            .child(section(
                "每日屏幕时长（近 14 天，小时）",
                bars_fmt(&daily, theme::ACCENT, 1, "h"),
            ))
            .child(section(
                "今日 Top 应用（小时）",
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
            .child(section(
                "近 7 天 Top 应用（小时）",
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
            .child(section(
                "按设备（近 7 天，小时）",
                bars_fmt(&source_rows, theme::GREEN, 1, "h"),
            ))
    }

    // ---- 局域网 ----
    fn render_lan(&self, m: &AppModel, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let enabled = m.lan_enabled;
        let port = m.lan_port;
        let status_text = if enabled {
            format!("服务运行中：监听 :{port}（手机端可主动推送；端口被占用时会自动顺延）")
        } else {
            "服务未启动".to_string()
        };
        let status_color = if enabled {
            rgb(theme::GREEN)
        } else {
            rgb(theme::RED)
        };
        let toggle_label = if enabled { "停止服务" } else { "启动服务" };
        let toggle_bg = if enabled { rgb(theme::RED) } else { rgb(theme::GREEN) };

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child("局域网同步"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(status_color)
                            .child(status_text),
                    )
                    .child(
                        div()
                            .id("lan-toggle")
                            .p(px(8.))
                            .px(px(16.))
                            .h(px(34.))
                            .bg(toggle_bg)
                            .hover(|s| s.bg(if enabled { rgb(theme::RED_DARK) } else { rgb(theme::GREEN_DARK) }))
                            .rounded(px(6.))
                            .text_color(rgb(theme::BUTTON_TEXT))
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(Self::toggle_lan_server))
                        .child(toggle_label),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(
                        "自动同步默认开启：手机组播上线后桌面端会定期自动拉取，无需填写 IP；下方也可对单台设备手动点「拉取」。",
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(
                        "手机端应用发现本机后也会主动推送数据。若发现不到设备，请确认同一 WiFi、手机端为新版 LAN 模式，并在 Windows 防火墙放行本程序入站。",
                    ),
            )
            // 已发现设备
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::BOLD)
                    .child(format!("已发现设备（{}）", m.peers.len())),
            )
            .children(
                m.peers.iter().map(|p| {
                    let ip = p.ip.clone();
                    let port = p.port;
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.))
                        .p(px(8.))
                        .bg(rgb(theme::CARD))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(theme::BORDER))
                        .child(div().w(px(140.)).text_size(px(14.)).child(p.alias.clone()))
                        .child(
                            div()
                                .w(px(150.))
                                .text_size(px(13.))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(format!("{}:{}", p.ip, p.port)),
                        )
                        .child(
                            div()
                                .w(px(70.))
                                .text_size(px(12.))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(p.device_type_label().to_string()),
                        )
                        .child(
                            div()
                                .cursor_pointer()
                                .id(SharedString::from(format!("pull-{}", p.fingerprint)))
                                .bg(rgb(theme::ACCENT))
                                .text_color(rgb(theme::BUTTON_TEXT))
                                .rounded(px(4.))
                                .px(px(12.))
                                .py(px(4.))
                                .text_size(px(13.))
                                .on_click(
                                    cx.listener(move |view: &mut RootView,
                                                      _: &ClickEvent,
                                                      _: &mut Window,
                                                      cx: &mut Context<Self>| {
                                        view.pull_peer(ip.clone(), port, cx);
                                    }),
                                )
                                .child("拉取"),
                        )
                }),
            )
    }

    // ---- 日志 ----
    fn render_log(&self, m: &AppModel) -> impl gpui::IntoElement {
        let color_for = |lvl: &str| match lvl {
            "ok" => rgb(theme::GREEN),
            "warn" => rgb(theme::ORANGE),
            "error" => rgb(theme::RED),
            _ => rgb(theme::TEXT_MUTED),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child("同步日志"))
            .children(m.log.iter().rev().map(|e| {
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.))
                    .text_size(px(12.))
                    .child(div().w(px(90.)).text_color(rgb(theme::TEXT_DIM)).child(e.at.clone()))
                    .child(div().w(px(48.)).text_color(color_for(&e.level)).child(e.level.clone()))
                    .child(div().flex_1().text_color(rgb(theme::TEXT)).child(e.msg.clone()))
            }))
    }
}

// 统计卡片 / 图表面板 / 柱状图已移到 ui/charts.rs，日期换算移到 model.rs，
// 供概览、手环页、图表页共用，避免每个页面各写一份。
