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
    Report,
    Lan,
    Log,
    Settings,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Overview => "概览",
            Tab::Dashboard => "数据图表",
            Tab::Training => "训练记录",
            Tab::Band => "手环数据",
            Tab::Usage => "使用数据",
            Tab::Report => "状态报告",
            Tab::Lan => "局域网同步",
            Tab::Log => "同步日志",
            Tab::Settings => "设置",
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
    fn show_report(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Report;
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
    fn show_settings(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = Tab::Settings;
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

    /// 切换桌面组件（今日碎片 / 昨晚睡眠卡片）的显隐：落盘设置，
    /// 由 widget_host 拉起 / 回收独立的小组件进程（glassdeck.exe）。
    fn toggle_widgets(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let new_state = {
            let m = self.model.read(cx);
            !m.widgets_enabled
        };
        self.model.update(cx, |m, cx| {
            m.widgets_enabled = new_state;
            m.log(
                "info",
                format!("桌面组件已{}", if new_state { "显示" } else { "隐藏" }),
            );
            let _ = store::save(m);
            cx.notify();
        });
        crate::widget_host::set_enabled(new_state);
    }

    /// 一次性放行局域网端口：之后换版本不再触发 Windows 防火墙询问。
    fn allow_firewall(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let result = crate::firewall::request_elevated();
        self.model.update(cx, |m, cx| {
            match &result {
                Ok(_) => m.log(
                    "info",
                    "已请求管理员权限添加端口规则；在系统提示里点「是」后长期生效，之后换版本不再询问",
                ),
                Err(e) => m.log("error", format!("请求管理员权限失败：{e}")),
            }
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
                            .p(px(theme::PAD_PAGE))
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
                            .when(self.active_tab == Tab::Report, |d| {
                                d.child(self.render_report(&model, cx))
                            })
                            .when(self.active_tab == Tab::Lan, |d| {
                                d.child(self.render_lan(&model, cx))
                            })
                            .when(self.active_tab == Tab::Log, |d| {
                                d.child(self.render_log(&model))
                            })
                            .when(self.active_tab == Tab::Settings, |d| {
                                d.child(self.render_settings(&model, cx))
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
            .gap(px(theme::GAP_BASE))
            .px(px(18.))
            .py(px(theme::GAP_LARGE))
            .child(c::icon_tile("icons/logo.svg", theme::MINT, 38.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::GAP_BASE))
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

        let status_card = div().p(px(theme::PAD_ELEMENT)).child(
            c::surface()
                .flex()
                .flex_col()
                .gap(px(theme::GAP_BASE))
                .p(px(theme::GAP_MEDIUM))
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
                        .gap(px(theme::GAP_BASE))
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
            .child(div().px(px(20.)).py(px(theme::GAP_MEDIUM)).child(c::group_label("数据")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::GAP_BASE))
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
            .child(div().px(px(20.)).py(px(theme::GAP_MEDIUM)).child(c::group_label("推送")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::GAP_BASE))
                    .px(px(12.))
                    .children(self.tab_button(
                        "icons/report.svg",
                        "状态报告",
                        self.active_tab == Tab::Report,
                        cx.listener(Self::show_report),
                    )),
            )
            .child(div().px(px(20.)).pt(px(theme::GAP_LARGE)).pb(px(theme::GAP_MEDIUM)).child(c::group_label("连接")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::GAP_BASE))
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
            .child(div().px(px(20.)).pt(px(theme::GAP_LARGE)).pb(px(theme::GAP_MEDIUM)).child(c::group_label("系统")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::GAP_BASE))
                    .px(px(12.))
                    .children(self.tab_button(
                        "icons/settings.svg",
                        "设置",
                        self.active_tab == Tab::Settings,
                        cx.listener(Self::show_settings),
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
            .gap(px(theme::GAP_BASE))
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
            .gap(px(theme::GAP_MEDIUM))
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
                            .gap(px(theme::GAP_BASE))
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
                    .gap(px(theme::GAP_BASE))
                    .child(self.toggle_control(
                        "auto-sync",
                        "自动同步",
                        crate::lan::auto_sync(),
                        cx.listener(Self::toggle_auto_sync),
                    ))
                    .child(self.toggle_control(
                        "autostart",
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

    /// 「文字 + 真开关」的可点击整行。`label` 为空时只渲染开关（设置页的行已有标题）。
    fn toggle_control(
        &self,
        id: &str,
        label: &str,
        enabled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl gpui::IntoElement {
        div()
            .id(SharedString::from(format!("toggle-{id}")))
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
            .when(!label.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(11.))
                        .text_color(if enabled {
                            rgb(theme::TEXT)
                        } else {
                            rgb(theme::TEXT_MUTED)
                        })
                        .child(label.to_string()),
                )
            })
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
            .gap(px(theme::GAP_LARGE))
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
                    .gap(px(theme::GAP_BASE))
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
        use std::collections::BTreeMap;

        // 主页训练部位配色：胸 / 背 / 腿各一色，腹 / 肩各一色。
        const PART_COLORS: &[(&str, u32)] = &[
            ("胸", theme::ACCENT),
            ("背", theme::PURPLE),
            ("腿", theme::ORANGE),
            ("腹", theme::CYAN),
            ("肩", theme::PINK),
        ];

        let today = crate::model::today_epoch_day();

        // ---- 睡眠：每晚一个钟面，放在最上面；手环不一定准，设备活动用来交叉验证 ----
        // 推算口径：电脑取 ActivityWatch 当天最长的一段 afk（3–16 小时），
        // 手机取「最后一次用手机 → 早上第一次用手机」之间的夜间空档（同样 3–16 小时）。
        // 两者都有时优先手机（见 `screen_sleep_entry_on_day`），范围太离谱的在 aw.rs 里就滤掉了。
        let screen_window = |day: i64| -> Option<((i64, i64), &'static str)> {
            m.screen_sleep_entry_on_day(day).map(|d| {
                (
                    (
                        crate::model::local_minutes_of_day(d.start_ms),
                        crate::model::local_minutes_of_day(d.end_ms),
                    ),
                    d.sleep_source_label(),
                )
            })
        };
        let mut sleep_tiles: Vec<Div> = Vec::new();
        // 最近 7 天里有手环或屏幕数据的先取；不够 7 个再往前补最近的手环夜，
        // 避免手环停更几天后主页空掉。
        let mut days: Vec<i64> = (0..7i64)
            .map(|back| today - back)
            .filter(|day| {
                m.sleeps
                    .iter()
                    .any(|s| s.epoch_day == *day && s.has_clock_range())
                    || screen_window(*day).is_some()
            })
            .collect();
        if days.len() < 7 {
            let mut older: Vec<i64> = m
                .sleeps
                .iter()
                .filter(|s| s.has_clock_range())
                .map(|s| s.epoch_day)
                .filter(|d| !days.contains(d))
                .collect();
            older.sort_unstable();
            older.dedup();
            for day in older.into_iter().rev() {
                if days.len() >= 7 {
                    break;
                }
                days.push(day);
            }
        }
        days.sort_unstable();
        for day in days {
            let band = m
                .sleeps
                .iter()
                .find(|s| s.epoch_day == day && s.has_clock_range())
                .map(|s| (s.bed_minutes, s.wake_minutes));
            let (screen, screen_label) = match screen_window(day) {
                Some((range, label)) => (Some(range), label),
                None => (None, "屏幕推算"),
            };
            sleep_tiles.push(crate::ui::charts::sleep_clock_tile(
                &epoch_day_to_date(day),
                band,
                screen,
                screen_label,
                88.,
            ));
        }
        let sleep_body: Div = if sleep_tiles.is_empty() {
            c::empty_state(
                "还没有睡眠数据",
                "同步手环或 ActivityWatch 后这里会自动画出每晚的睡眠区间",
            )
        } else {
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(theme::GAP_MEDIUM))
                .children(sleep_tiles)
        };

        // ---- 训练部位日历：最近 26 周，练过的日子按当天主要部位涂色 ----
        let mut by_day: BTreeMap<String, BTreeMap<&str, usize>> = BTreeMap::new();
        for r in &m.records {
            if r.date.is_empty() {
                continue;
            }
            if let Some(part) = r.part.as_deref().filter(|p| !p.is_empty()) {
                *by_day
                    .entry(r.date.clone())
                    .or_default()
                    .entry(part)
                    .or_insert(0) += 1;
            }
        }
        let color_for = |iso: &str| -> Option<u32> {
            let counts = by_day.get(iso)?;
            let mut best: Option<(usize, u32)> = None;
            for (part, color) in PART_COLORS {
                if let Some(n) = counts.get(part) {
                    // 严格大于：同一天多个部位时按上面的优先级取第一个。
                    if best.map(|(bn, _)| *n > bn).unwrap_or(true) {
                        best = Some((*n, *color));
                    }
                }
            }
            best.map(|(_, color)| color)
        };
        let weekday = (today + 3).rem_euclid(7); // 周一 = 0
        let this_monday = today - weekday;
        const WEEKS: i64 = 26;
        let first_monday = this_monday - 7 * (WEEKS - 1);
        let mut columns: Vec<Vec<crate::ui::charts::CalCell>> = Vec::new();
        for w in 0..WEEKS {
            let mut col = Vec::with_capacity(7);
            for i in 0..7 {
                let day = first_monday + w * 7 + i;
                let future = day > today;
                col.push(crate::ui::charts::CalCell {
                    epoch_day: day,
                    color: if future {
                        None
                    } else {
                        color_for(&crate::model::epoch_day_to_iso(day))
                    },
                    future,
                });
            }
            columns.push(col);
        }
        // 月份标签：每列在包含 1 号的那周标一次；第一列无条件标当前月，避免开头没日期。
        let month_labels: Vec<Option<String>> = (0..WEEKS)
            .map(|w| {
                let monday = first_monday + w * 7;
                let day = if w == 0 {
                    Some(monday)
                } else {
                    (0..7)
                        .map(|i| monday + i)
                        .find(|d| *d <= today && crate::model::epoch_day_to_iso(*d).ends_with("-01"))
                };
                day.map(|d| {
                    let iso = crate::model::epoch_day_to_iso(d);
                    format!("{}月", iso[5..7].trim_start_matches('0'))
                })
            })
            .collect();
        let legend_items: Vec<(String, u32)> = PART_COLORS
            .iter()
            .map(|(name, color)| (name.to_string(), *color))
            .collect();

        // ---- 上次练某个部位是几天前 ----
        let mut last_by_part: BTreeMap<&str, &str> = BTreeMap::new();
        for r in &m.records {
            if r.date.is_empty() {
                continue;
            }
            if let Some(part) = r.part.as_deref().filter(|p| !p.is_empty()) {
                last_by_part
                    .entry(part)
                    .and_modify(|d| {
                        if r.date.as_str() > *d {
                            *d = r.date.as_str();
                        }
                    })
                    .or_insert(r.date.as_str());
            }
        }
        let date_to_epoch = |d: &str| -> Option<i64> {
            if d.len() < 10 {
                return None;
            }
            Some(crate::model::ymd_to_epoch_day(
                d[..4].parse().ok()?,
                d[5..7].parse().ok()?,
                d[8..10].parse().ok()?,
            ))
        };
        let last_rows: Vec<Div> = PART_COLORS
            .iter()
            .filter_map(|(part, color)| {
                let date = *last_by_part.get(part)?;
                let days = date_to_epoch(date).map(|d| today - d);
                let label = match days {
                    Some(0) => "今天".to_string(),
                    Some(1) => "昨天".to_string(),
                    Some(d) if d > 0 => format!("{d} 天前"),
                    _ => date.to_string(),
                };
                Some(c::pill(format!("{part} · {label}"), *color, true))
            })
            .collect();
        let last_body: Div = if last_rows.is_empty() {
            c::empty_state("还没有训练记录", "练过一次之后这里会显示各部位上次是几天前")
        } else {
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(theme::GAP_BASE))
                .children(last_rows)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(theme::GAP_LARGE))
            .child(c::page_header("概览", ""))
            .child(c::eyebrow("睡眠"))
            .child(c::surface().p(px(18.)).child(sleep_body))
            .child(c::eyebrow("训练部位"))
            .child(
                c::surface()
                    .p(px(18.))
                    .child(crate::ui::charts::part_calendar(
                        &columns,
                        &month_labels,
                        &legend_items,
                    )),
            )
            .child(c::eyebrow("上次训练"))
            .child(last_body)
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
                .gap(px(theme::GAP_BASE))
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
                .gap(px(theme::GAP_BASE))
                .child(c::table_header(HEADER))
                .child(c::table_body(rows))
        };

        div()
            .flex()
            .flex_col()
            .gap(px(theme::GAP_LARGE))
            .child(c::page_header(
                "训练记录",
                "动作 / 部位 / 组数与重量 · 按最近同步时间倒序",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(theme::GAP_MEDIUM))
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
            .gap(px(theme::GAP_MEDIUM))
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
            .gap(px(theme::GAP_LARGE))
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
                    .gap(px(theme::GAP_MEDIUM))
                    .children(sleep_cards),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(theme::GAP_MEDIUM))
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
                .gap(px(theme::GAP_BASE))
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
            .gap(px(theme::GAP_LARGE))
            .child(c::page_header(
                "使用数据",
                "来自 ActivityWatch · 时长已用 AFK 记录裁剪，只算「人真正在用」的时间",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(theme::GAP_MEDIUM))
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

    // ================================================================ 状态报告

    /// 切换「自动推送状态报告」。
    fn toggle_report(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        model.update(cx, |m, cx| {
            let on = !m.report_enabled;
            m.report_enabled = on;
            crate::report_push::set_enabled(on);
            m.log(
                "info",
                format!("状态报告自动推送已{}", if on { "开启" } else { "关闭" }),
            );
            let _ = store::save(m);
            cx.notify();
        });
    }

    /// 设置推送间隔（天）。间隔同时决定「多久推一次」与「报告覆盖多少天」。
    fn set_report_interval(
        &mut self,
        days: i64,
        _: &ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = self.model.clone();
        model.update(cx, |m, cx| {
            m.report_interval_days = days.clamp(1, 30);
            crate::report_push::set_interval_days(days);
            m.log("info", format!("状态报告推送间隔改为 {days} 天"));
            let _ = store::save(m);
            cx.notify();
        });
    }

    /// 立刻推一次，不用等间隔到点。
    fn push_report_now(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        model.update(cx, |m, cx| {
            let interval = m.report_interval_days;
            let report =
                crate::report::build_report(m, interval, crate::model::today_epoch_day());
            if !report.has_data {
                m.log("warn", "最近这段时间还没有数据，生成不了状态报告");
                cx.notify();
                return;
            }
            crate::report_push::deliver(m, report, true);
            let _ = store::save(m);
            cx.notify();
        });
    }

    fn render_report(&self, m: &AppModel, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let interval = m.report_interval_days.clamp(1, 30);
        let enabled = m.report_enabled;
        let last_push = m.report_last_push_at.clone().unwrap_or_else(|| "还没推送过".into());
        // 下次推送日 = 上次推送日 + 间隔；还没推过就是「随时（下次检查时）」。
        let next_push = match m.report_last_push_day {
            Some(d) => {
                let due = d + interval;
                let today = crate::model::today_epoch_day();
                if due <= today {
                    "到点后会推送".to_string()
                } else {
                    format!("{}（还有 {} 天）", epoch_day_to_date(due), due - today)
                }
            }
            None => "随时（下次检查时推送）".to_string(),
        };

        // 间隔选择：3 / 5 / 7 / 14 天。
        let interval_buttons: Vec<_> = [3i64, 5, 7, 14]
            .iter()
            .map(|d| {
                let days = *d;
                c::segment(format!("{days} 天"), days == interval)
                    .id(SharedString::from(format!("report-interval-{days}")))
                    .on_click(cx.listener(
                        move |view: &mut RootView,
                              evt: &ClickEvent,
                              win: &mut Window,
                              cx: &mut Context<Self>| {
                            view.set_report_interval(days, evt, win, cx);
                        },
                    ))
            })
            .collect();

        // 设置卡：图标 + 说明 + 开关 + 立即推送。
        let setup_card = c::surface()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::GAP_MEDIUM))
            .p(px(18.))
            .child(c::icon_tile(
                "icons/report.svg",
                if enabled { theme::MINT } else { theme::TEXT_DIM },
                46.,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .child("自动推送状态报告"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(format!(
                                "每 {interval} 天推一次 · 报告覆盖最近 {interval} 天 · 同时发到这台电脑和手机"
                            )),
                    ),
            )
            .child(div().flex_1())
            .child(self.toggle_control(
                "report-enabled",
                "启用",
                enabled,
                cx.listener(Self::toggle_report),
            ))
            .child(
                c::primary_button("立即推送一次")
                    .id("report-push-now")
                    .on_click(cx.listener(Self::push_report_now)),
            );

        // 状态行：上次 / 下次 / 投递结果。
        let status_row = c::surface()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(theme::GAP_BASE))
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .w(px(190.))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child("上次推送"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .child(last_push),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .w(px(240.))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child("下次推送"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .child(next_push),
                    ),
            )
            .child(div().flex_1())
            .child(
                c::pill(
                    if enabled { "自动推送已开" } else { "自动推送已关" },
                    if enabled { theme::MINT } else { theme::SLATE },
                    true,
                ),
            )
            .child(
                c::pill(
                    if m.report_pending_delivery {
                        "手机端待送达"
                    } else {
                        "手机端已同步"
                    },
                    if m.report_pending_delivery {
                        theme::ORANGE
                    } else {
                        theme::GREEN
                    },
                    true,
                ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(
                        m.report_last_delivery
                            .clone()
                            .unwrap_or_else(|| "还没有投递记录".into()),
                    ),
            );

        // 最近一次报告正文。
        let last_body = match &m.report_last {
            None => c::empty_state(
                "还没有生成过状态报告",
                "到点自动推送，或点右上角「立即推送一次」",
            ),
            Some(r) => {
                let lines: Vec<Div> = r
                    .lines
                    .iter()
                    .map(|l| {
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme::TEXT))
                            .child(l.clone())
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::GAP_BASE))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::TEXT))
                            .child(r.summary.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(format!(
                                "{} · 窗口 {} ~ {} · 报告编号 {}",
                                r.title, r.window_start, r.window_end, r.report_id
                            )),
                    )
                    .child(c::divider())
                    .children(lines)
            }
        };

        // 历史：新的在前。
        let history_rows: Vec<Div> = m
            .report_history
            .iter()
            .skip(1)
            .take(12)
            .map(|r| {
                c::table_row(
                    vec![
                        (150.0, r.window_end.clone()),
                        (420.0, r.summary.clone()),
                    ],
                    Some(theme::MINT),
                )
            })
            .collect();
        let history_body = if history_rows.is_empty() {
            c::empty_state("还没有历史报告", "每次推送都会在这里留下一条记录")
        } else {
            c::table_body(history_rows)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(theme::GAP_LARGE))
            .child(c::page_header(
                "状态报告",
                "每隔几天把「最近状态」推一次 · 电脑弹通知，手机也弹一条",
            ))
            .child(setup_card)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(theme::GAP_BASE))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child("推送间隔"),
                    )
                    .child(c::segmented_shell().children(interval_buttons)),
            )
            .child(status_row)
            .child(c::panel(
                "最近一次报告",
                m.report_last
                    .as_ref()
                    .map(|r| r.window_end.clone())
                    .unwrap_or_default(),
                last_body,
            ))
            .child(c::panel("历史报告", "最近 12 条", history_body))
    }

    // ================================================================ 设置

    /// 设置页的一行：图标 + 标题/说明 + 开关。
    fn setting_row(
        &self,
        icon: &'static str,
        title: &str,
        desc: String,
        enabled: bool,
        id: &str,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        c::surface()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(theme::GAP_MEDIUM))
            .p(px(18.))
            .child(c::icon_tile(
                icon,
                if enabled { theme::MINT } else { theme::TEXT_DIM },
                42.,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::TEXT))
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(desc),
                    ),
            )
            .child(div().flex_1())
            .child(self.toggle_control(id, "", enabled, on_click))
    }

    /// 设置页：把所有后台能力集中在一处，每项都能单独关掉。
    fn render_settings(&self, m: &AppModel, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let auto_sync = crate::lan::auto_sync();
        let lan_enabled = m.lan_enabled;
        let lan_desc = if lan_enabled {
            format!("运行中 · 监听 :{} · 手机可向本机推送数据", m.lan_port)
        } else {
            "已停止 · 手机无法把数据推送到本机".to_string()
        };
        let report_desc = format!(
            "每 {} 天推送一次 · 同时发到这台电脑和手机",
            m.report_interval_days.clamp(1, 30)
        );
        let widgets_desc = if m.widgets_enabled {
            "桌面上显示「今日碎片 / 昨晚睡眠」卡片 · 拖标题移动 · 点标题打开主窗口".to_string()
        } else {
            "已隐藏 · 数据仍在后台同步，重新打开立即可见".to_string()
        };
        let fw_ready = crate::firewall::rules_ready();
        let fw_desc = if fw_ready {
            "已放行 TCP 18765-18780 / UDP 53317 · 换版本不再询问".to_string()
        } else {
            "按端口放行一次，之后换 exe 目录 Windows 不会再问；需要管理员权限".to_string()
        };
        let mut fw_action = div().flex().flex_row();
        if fw_ready {
            fw_action = fw_action.child(c::pill("已放行", theme::MINT, true));
        } else {
            fw_action = fw_action.child(
                c::ghost_button("放行（仅一次）")
                    .id("firewall-allow")
                    .on_click(cx.listener(Self::allow_firewall)),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(theme::GAP_LARGE))
            .child(c::page_header(
                "设置",
                "所有后台能力都可以单独关掉 · 关闭后重启也保持关闭",
            ))
            .child(self.setting_row(
                "icons/sync.svg",
                "自动同步",
                "发现手机后自动拉取快照；关掉后只能手动点「立即同步」".to_string(),
                auto_sync,
                "settings-auto-sync",
                cx.listener(Self::toggle_auto_sync),
            ))
            .child(self.setting_row(
                "icons/overview.svg",
                "桌面组件",
                widgets_desc,
                m.widgets_enabled,
                "settings-widgets",
                cx.listener(Self::toggle_widgets),
            ))
            .child(self.setting_row(
                "icons/lan.svg",
                "局域网伴随服务",
                lan_desc,
                lan_enabled,
                "settings-lan-server",
                cx.listener(Self::toggle_lan_server),
            ))
            .child(
                c::surface()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::GAP_MEDIUM))
                    .p(px(18.))
                    .child(c::icon_tile(
                        "icons/lan.svg",
                        if fw_ready { theme::MINT } else { theme::ORANGE },
                        42.,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::TEXT))
                                    .child("防火墙放行"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(fw_desc),
                            ),
                    )
                    .child(div().flex_1())
                    .child(fw_action),
            )
            .child(self.setting_row(
                "icons/settings.svg",
                "开机自启",
                "登录 Windows 后自动启动 VigorHub".to_string(),
                m.auto_start,
                "settings-autostart",
                cx.listener(Self::toggle_autostart),
            ))
            .child(self.setting_row(
                "icons/report.svg",
                "状态报告自动推送",
                report_desc,
                m.report_enabled,
                "settings-report",
                cx.listener(Self::toggle_report),
            ))
            .child(
                c::surface().p(px(16.)).child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme::TEXT_DIM))
                        .child("关闭只会停止对应动作，不会删除已经同步到本机的数据；报告推送间隔在「状态报告」页调整。"),
                ),
            )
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
            .gap(px(theme::GAP_MEDIUM))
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
            .gap(px(theme::GAP_BASE))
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
                    .gap(px(theme::GAP_BASE))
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
                    .gap(px(theme::GAP_BASE))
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
                            .gap(px(theme::GAP_BASE))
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
            .gap(px(theme::GAP_LARGE))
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
                    .gap(px(theme::GAP_BASE))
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
            .gap(px(theme::GAP_LARGE))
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
