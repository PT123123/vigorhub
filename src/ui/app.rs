//! 健康运动 的主界面：顶栏（手机 IP + 同步按钮 + 状态）、侧边栏（概览/训练/手环/日志）、内容区。

use gpui::{
    App, AsyncApp, ClickEvent, Context, Entity, Focusable, FocusHandle, FontWeight, Render, Rgba,
    SharedString, Window, div, px, rgb, svg,
};
use gpui::prelude::*;

use crate::model::{AppModel, Measure};
use crate::store;
use crate::ui::text_input::TextInput;
use crate::ui::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Training,
    Band,
    Lan,
    Log,
}

pub struct RootView {
    model: Entity<AppModel>,
    ip_input: Entity<TextInput>,
    active_tab: Tab,
    focus_handle: FocusHandle,
}

impl RootView {
    pub fn new(
        model: Entity<AppModel>,
        ip_input: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> Self {
        // 模型变化时重绘本视图
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        let focus_handle = cx.focus_handle();
        RootView {
            model,
            ip_input,
            active_tab: Tab::Overview,
            focus_handle,
        }
    }

    // ---- 侧栏切换 ----
    fn show_overview(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Overview;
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
    fn show_lan(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Lan;
        cx.notify();
    }
    fn show_log(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Log;
        cx.notify();
    }

    // ---- 同步 ----
    /// 执行一次同步（可被 UI 按钮与系统托盘菜单共同调用，不依赖 ClickEvent/Window）。
    pub fn trigger_sync(&mut self, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let ip = self.ip_input.read(cx).content().clone();
        let ip = ip.trim().to_string();
        if ip.is_empty() {
            model.update(cx, |m, cx| {
                m.set_status("请先填写手机 IP");
                m.log("warn", "未填写手机 IP，无法同步");
                cx.notify();
            });
            return;
        }
        // 记住填写的 IP，并即时回显状态
        model.update(cx, |m, cx| {
            m.phone_ip = ip.clone();
            m.set_status("正在同步…");
            m.log("info", format!("开始同步，目标 {ip}"));
            cx.notify();
        });

        cx.spawn(async move |_, app: &mut AsyncApp| {
            let outcome = crate::sync::run(&ip);
            let _ = app.update(|app: &mut App| {
                model.update(app, |m, cx| {
                    match &outcome {
                        Ok(result) => {
                            crate::sync::apply(result, m);
                            m.connected = true;
                            m.set_status("同步完成");
                            m.log("ok", "同步成功");
                            m.last_sync_at = Some(crate::model::now_string());
                        }
                        Err(e) => {
                            m.connected = false;
                            m.set_status("同步失败");
                            m.log("error", format!("同步失败：{e}"));
                        }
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
            rgb(theme::RED)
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
                    .children(self.tab_button("icons/training.svg", "训练", self.active_tab == Tab::Training, cx.listener(Self::show_training)))
                    .children(self.tab_button("icons/band.svg", "手环", self.active_tab == Tab::Band, cx.listener(Self::show_band)))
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
                                    .w(px(220.))
                                    .h(px(34.))
                                    .child(self.ip_input.clone()),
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
                            .when(self.active_tab == Tab::Training, |d| {
                                d.child(self.render_training(&model))
                            })
                            .when(self.active_tab == Tab::Band, |d| {
                                d.child(self.render_band(&model))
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
            .child("连接并同步")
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

    // ---- 概览 ----
    fn render_overview(&self, m: &AppModel) -> impl gpui::IntoElement {
        let total_records = m.records.len();
        let total_notes = m.notes.len();
        let total_sleep = m.sleeps.len();
        let total_hr = m.hr_samples.len();
        let total_measure = m.measures.len();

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
                    .gap(px(12.))
                    .child(stat_card("训练记录", total_records as f32, rgb(theme::ACCENT)))
                    .child(stat_card("笔记", total_notes as f32, rgb(theme::PURPLE)))
                    .child(stat_card("睡眠晚数", total_sleep as f32, rgb(theme::GREEN)))
                    .child(stat_card("心率样本", total_hr as f32, rgb(theme::ORANGE)))
                    .child(stat_card("心率测量", total_measure as f32, rgb(theme::RED))),
            )
            .child(self.recent_training_chart(m))
            .child(self.sleep_chart(m))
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
        // 按 epochDay 取最近 14 晚睡眠时长（分钟）
        let mut sleeps = m.sleeps.clone();
        sleeps.sort_by_key(|s| s.epoch_day);
        let rows: Vec<(String, f32)> = sleeps
            .iter()
            .rev()
            .take(14)
            .map(|s| {
                let day = epoch_day_to_date(s.epoch_day);
                (day, s.total_minutes as f32)
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        section("最近睡眠（时长/分钟）", bars(&rows, theme::GREEN))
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
        let avg_sleep = if m.sleeps.is_empty() {
            0.0
        } else {
            m.sleeps.iter().map(|s| s.total_minutes as f32).sum::<f32>() / m.sleeps.len() as f32
        };
        let avg_score = if m.sleeps.is_empty() {
            0.0
        } else {
            m.sleeps.iter().map(|s| s.score as f32).sum::<f32>() / m.sleeps.len() as f32
        };
        let max_hr = m.hr_samples.iter().map(|h| h.bpm).max().unwrap_or(0);
        let min_hr = m.hr_samples.iter().map(|h| h.bpm).min().unwrap_or(0);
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
                    .gap(px(12.))
                    .child(stat_card("睡眠晚数", m.sleeps.len() as f32, rgb(theme::GREEN)))
                    .child(stat_card("平均睡眠/分", avg_sleep, rgb(theme::GREEN)))
                    .child(stat_card("平均睡眠分", avg_score, rgb(theme::PURPLE))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.))
                    .child(stat_card("心率样本", m.hr_samples.len() as f32, rgb(theme::ORANGE)))
                    .child(stat_card("最高心率", max_hr as f32, rgb(theme::RED)))
                    .child(stat_card("最低心率", min_hr as f32, rgb(theme::ACCENT)))
                    .child(stat_card("心率测量", m.measures.len() as f32, rgb(theme::RED))),
            )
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
                        "手机端手环 / gymbuddy 应用发现本机后，会把数据推送到这里；也可在下方对发现的设备点「拉取」。",
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(
                        "提示：首次使用若发现不了设备，请确认手机与本机在同一 WiFi，并在 Windows 防火墙放行本程序的入站连接。",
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
                                .child(p.device_type.clone()),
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

/// 统计卡片。value 为 f32：整数显示不带小数，小数保留一位。
fn stat_card(label: &str, value: f32, color: Rgba) -> impl gpui::IntoElement {
    let text = if (value - value.round()).abs() < 1e-6 {
        format!("{:.0}", value)
    } else {
        format!("{:.1}", value)
    };
    div()
        .flex()
        .flex_col()
        .p(px(14.))
        .w(px(120.))
        .bg(rgb(theme::CARD))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .child(div().text_size(px(26.)).font_weight(FontWeight::BOLD).text_color(color).child(text))
        .child(div().text_size(px(12.)).text_color(rgb(theme::TEXT_MUTED)).child(label.to_string()))
}

/// 带标题的图表面板。
fn section(title: &str, chart: impl gpui::IntoElement) -> impl gpui::IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(14.))
        .bg(rgb(theme::CARD))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child(title.to_string()))
        .child(chart)
}

/// 横向条形图。
fn bars(items: &[(String, f32)], color: u32) -> impl gpui::IntoElement {
    let max = items
        .iter()
        .map(|(_, v)| *v)
        .fold(0.0_f32, f32::max)
        .max(1.0);
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .children(items.iter().map(|(label, v)| {
            let w = (v / max * 100.0) as f32;
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .w(px(78.))
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(label.clone()),
                )
                .child(div().h(px(14.)).w(px(if w > 200.0 { 200.0 } else { w })).bg(rgb(color)).rounded(px(2.)))
                .child(div().text_size(px(11.)).text_color(rgb(theme::TEXT_MUTED)).child(format!("{v:.0}")))
        }))
}

/// epochDay（LocalDate.toEpochDay，从 1970-01-01 起的天数）转成 `MM-DD` 便于展示。
fn epoch_day_to_date(epoch_day: i64) -> String {
    // 1970-01-01 是 epoch_day = 0（与 Java LocalDate 一致）
    let days = epoch_day;
    let mut y = 1970i64;
    let mut rem = days;
    loop {
        let leap = if (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0) {
            366
        } else {
            365
        };
        if rem < leap {
            break;
        }
        rem -= leap;
        y += 1;
    }
    let month_days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let md = if (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0) {
        let mut v = month_days;
        v[1] = 29;
        v
    } else {
        month_days
    };
    let mut mo = 1usize;
    let mut d = rem;
    while d >= md[mo - 1] as i64 {
        d -= md[mo - 1] as i64;
        mo += 1;
    }
    format!("{:02}-{:02}", mo, d + 1)
}
