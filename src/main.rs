//! VigorHub：桌面中转站（主程序）。
//! 把手机上的「手环应用」与「gymbuddy」数据通过 WiFi ADB 拉取到本机，
//! 存入本地 JSON，并在 GPUI 窗口里展示训练 / 睡眠 / 心率的汇总与图表。
//! 同时提供系统托盘（显示/隐藏/同步/退出）与开机自启（注册表 Run 键）。
//!
//! 桌面小组件（今日碎片 / 昨晚睡眠）运行在**独立进程** `vigorhub-widget.exe`
//! 里（见 `widget_host` 与 `widget`），主程序只负责拉起/回收，不渲染卡片。

// 本程序是 GUI 应用，exe 必须以「Windows GUI 子系统」链接。
// 不加这一行，默认按「控制台子系统」链接：Windows 每次启动它（双击、开机自启、
// 托盘重启）都会分配一个控制台，桌面上就多出一个黑框 cmd 窗口。
// 加了之后进程没有控制台；子进程（netsh / powershell / adb）另由 src/proc.rs
// 用 CREATE_NO_WINDOW 挡住，避免它们反过来开窗口。
#![cfg_attr(windows, windows_subsystem = "windows")]

use gpui::{
    App, AppContext, Application, AsyncApp, Bounds, Entity, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};

use vigorhub::model::AppModel;
use vigorhub::tray::TrayCommand;
use vigorhub::ui::app::RootView;
use vigorhub::ui::text_input::bind_keys;

fn main() {
    // 防火墙特权子实例：只加端口规则然后立刻退出，不启动界面、不碰数据。
    // 必须放在最前面，否则它会被当成正常实例去抢窗口和端口。
    if std::env::args().any(|a| a == vigorhub::firewall::HELPER_FLAG) {
        std::process::exit(vigorhub::firewall::run_helper());
    }

    // 版本化部署每次换目录，旧 exe 从不被覆盖。先请仍在运行的旧实例走正常退出
    // 链路（释放托盘 / 端口 / 后台线程 / state.json），再读状态、开窗口，避免
    // 「跑了新版却还是旧界面」和两个实例抢同一份资源。
    let outcome = vigorhub::instance::retire_legacy_instances();

    // 读回上次落盘的数据（重置连接状态，启动时尚未连上手机）
    let mut model = vigorhub::store::load();
    if !outcome.retired.is_empty() {
        let pids = outcome
            .retired
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        model.log("ok", format!("旧版本实例已优雅退出（pid: {pids}）"));
    }
    // 没退干净的旧实例：主程序是 GUI 程序，没有控制台可打印，告警写进界面日志。
    for w in &outcome.warnings {
        model.log("warn", w.clone());
    }
    model.connected = false;
    model.status = "未连接".to_string();
    model.adb_path = String::new();
    // 版本化部署会换 exe 路径：启动时把指向旧目录的开机自启条目重指到当前 exe。
    // 这一步在程序内完成，不依赖部署脚本 / 外部命令。
    match vigorhub::autostart::refresh_if_stale() {
        Ok(true) => model.log("ok", "开机自启已重指到当前版本"),
        Ok(false) => {}
        Err(e) => model.log("warn", format!("开机自启路径校正失败：{e}")),
    }
    // 防火墙按端口放行后，换 exe 目录不会再触发「允许访问」。没放行时提示一次，
    // 但不自动弹 UAC：由用户在「设置 → 防火墙放行」里主动点。
    if !vigorhub::firewall::rules_ready() {
        model.log(
            "warn",
            "Windows 防火墙尚未放行局域网端口，新版本启动时可能再次询问。可在「设置 → 防火墙放行」点一次（仅需一次）",
        );
    }

    // 首次运行（或升级自没有该标记的旧版本）默认开启开机自启。
    // 用户之后在界面上手动开关过就把 autostart_configured 置 true，此后启动
    // 一律尊重用户选择，绝不擅自改回「开」。
    if vigorhub::autostart::needs_default_enable(
        model.autostart_configured,
        vigorhub::autostart::is_enabled(),
    ) {
        match vigorhub::autostart::enable() {
            Ok(_) => {
                model.autostart_configured = true;
                model.log("ok", "首次运行已默认开启开机自启");
            }
            Err(e) => model.log("warn", format!("默认开启开机自启失败：{e}")),
        }
    }
    // 用注册表实际状态回填「开机自启」开关，避免界面与系统设置不一致。
    model.auto_start = vigorhub::autostart::is_enabled();
    vigorhub::lan::set_auto_sync(model.auto_sync);
    // 状态报告的调度状态（间隔、上次推送时间、待重投的报告）以落盘的数据为准。
    vigorhub::report_push::init(&model);
    // 「已配置」标记必须落盘，否则每次启动都会被当成首次运行。
    let _ = vigorhub::store::save(&model);

    Application::new()
        .with_assets(vigorhub::ui::assets::Assets)
        .run(move |cx: &mut App| {
            bind_keys(cx);

            // 应用退出（窗口关闭或托盘退出）时显式收掉 LAN / AW 线程与端口，
            // 以及独立的桌面小组件进程。
            cx.on_app_quit(|_| async {
                vigorhub::lan::shutdown();
                vigorhub::aw::shutdown();
                vigorhub::report_push::shutdown();
                vigorhub::widget_host::shutdown();
                vigorhub::tray::remove_tray();
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
            let mut root_entity: Option<Entity<RootView>> = None;
            let mut model_entity: Option<Entity<AppModel>> = None;
            let _ = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(vigorhub::WINDOW_TITLE.into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    window.set_window_title(vigorhub::WINDOW_TITLE);
                    // 手机地址完全靠 UDP 组播自动发现，界面不再需要手填 IP 输入框。
                    // AppModel 需包成 Entity 再交给 RootView。
                    let me = cx.new(|_| model.clone());
                    let root = cx.new(|cx| RootView::new(me.clone(), cx));
                    root_entity = Some(root.clone());
                    model_entity = Some(me);
                    root
                },
            );

            // GPUI 按系统外观画标题栏；强制 DWM 沉浸暗色，避免浅色系统下顶一条亮标题栏。
            #[cfg(target_os = "windows")]
            vigorhub::dark_titlebar::force_dark(vigorhub::WINDOW_TITLE);

            // 初始化系统托盘：启动主线程 dispatch 任务接收托盘命令，并创建托盘图标
            if let Some(root) = root_entity {
                let root_weak = root.downgrade();
                // 托盘命令里的「桌面组件开关」要落盘模型；此刻 open_window 已同步返回，
                // model_entity 必然是 Some，先克隆一份给这个 dispatch 任务。
                let tray_model = model_entity.clone();
                cx.spawn(async move |app: &mut AsyncApp| {
                    let (tx, rx) = async_channel::unbounded::<TrayCommand>();
                    vigorhub::tray::set_sender(tx);
                    // 循环接收托盘命令，在主线程安全地操作窗口（AsyncApp 不跨线程）
                    while let Ok(cmd) = rx.recv().await {
                        let _ = app.update(|app| match cmd {
                            TrayCommand::Show => {
                                if let Some(wh) = app.windows().first().copied() {
                                    let _ = app.update_window(wh, |_, w, _| w.activate_window());
                                }
                            }
                            TrayCommand::Hide => {
                                if let Some(wh) = app.windows().first().copied() {
                                    let _ = app.update_window(wh, |_, w, _| w.minimize_window());
                                }
                            }
                            TrayCommand::Sync => {
                                if let Some(rv) = root_weak.upgrade() {
                                    rv.update(app, |view, cx| view.trigger_sync(cx));
                                }
                            }
                            TrayCommand::Widgets(show) => {
                                // 托盘开关 = 设置页开关：同一处落盘，widget_host
                                // 拉起 / 回收独立的小组件进程。
                                if let Some(me) = tray_model.as_ref() {
                                    let _ = me.update(app, |m, _cx| {
                                        m.widgets_enabled = show;
                                        m.log(
                                            "info",
                                            format!(
                                                "桌面组件已{}",
                                                if show { "显示" } else { "隐藏" }
                                            ),
                                        );
                                        let _ = vigorhub::store::save(m);
                                    });
                                }
                                vigorhub::widget_host::set_enabled(show);
                            }
                            TrayCommand::Quit => {
                                app.quit();
                            }
                        });
                    }
                })
                .detach();

                if let Err(e) = vigorhub::tray::create_tray() {
                    // 托盘建不出来是用户看得见的故障：写进界面日志
                    // （主程序是 GUI 程序，没有控制台可打印）。
                    let msg = format!("托盘图标创建失败：{e}");
                    if let Some(me) = model_entity.as_ref() {
                        let _ = me.update(cx, |m, _cx| m.log("warn", msg.clone()));
                    }
                }

                // 桌面小组件（今日碎片 / 昨晚睡眠）：独立进程，这里只负责拉起；
                // 数据经 state.json 单向传递（主程序落盘 → 组件进程读盘重绘）。
                // 必须放在 aw 循环之前：那个 async move 闭包会搬走 model.aw_cursors。
                vigorhub::widget_host::start_if_enabled(&model);

                // 初始化局域网同步：主线程 dispatch 任务接收 LAN 事件，并启动发现 + 伴随服务器
                let model_entity = model_entity.clone().expect("model entity");
                let autostart_lan = model.lan_enabled;
                let preferred_port = if model.lan_port == 0 {
                    vigorhub::lan::DEFAULT_HTTP_PORT
                } else {
                    model.lan_port
                };
                let lan_entity = model_entity.clone();
                cx.spawn(async move |app: &mut AsyncApp| {
                    let (tx, rx) = async_channel::unbounded::<vigorhub::lan::LanEvent>();
                    vigorhub::lan::set_sender(tx);
                    // 发现常驻（轻量 UDP 组播，不占 TCP 端口）；宣告里的端口由服务启动后
                    // 写入的 ACTIVE_PORT 决定，不需要在这里传固定值。
                    vigorhub::lan::start_discovery("VigorHub".into());
                    // 发现 → 自动拉数据：手机一上线就开始同步，不用点按钮、不用填 IP。
                    vigorhub::lan::start_auto_sync();
                    if autostart_lan {
                        // 端口被占用时由程序自动顺延并把真实端口回写模型，不依赖外部脚本。
                        if let Err(e) = vigorhub::lan::start_server(preferred_port) {
                            // 服务起不来要看得见：写进界面日志（没有控制台可打印）。
                            let msg = format!("局域网服务启动失败：{e}");
                            let _ = app.update(|app| {
                                lan_entity.update(app, |m, _cx| m.log("warn", msg.clone()));
                            });
                        }
                    }
                    while let Ok(ev) = rx.recv().await {
                        let _ = app.update(|app| {
                            lan_entity.update(app, |m, cx| {
                                vigorhub::lan::apply_event(m, ev);
                                let _ = vigorhub::store::save(m);
                                cx.notify();
                            });
                        });
                    }
                })
                .detach();

                // ActivityWatch 使用数据：桌面 aw-server + 手机 AW（adb 端口转发）。
                // 启动即拉一次，之后每 5 分钟轮询；拉取线程读不到 GPUI 模型，
                // 先把已持久化的桶游标灌给它，保证增量幂等。
                let aw_entity = model_entity.clone();
                cx.spawn(async move |app: &mut AsyncApp| {
                    let (tx, rx) = async_channel::unbounded::<vigorhub::aw::AwEvent>();
                    vigorhub::aw::set_sender(tx);
                    // 先灌入启动时读到的游标，再开轮询
                    vigorhub::aw::sync_cursors(&model.aw_cursors);
                    vigorhub::aw::start_polling();
                    while let Ok(ev) = rx.recv().await {
                        let _ = app.update(|app| {
                            aw_entity.update(app, |m, cx| {
                                vigorhub::aw::apply_event(m, ev);
                                vigorhub::aw::sync_cursors(&m.aw_cursors);
                                let _ = vigorhub::store::save(m);
                                cx.notify();
                            });
                        });
                    }
                })
                .detach();

                // 状态报告（默认每 5 天一次）：后台调度线程只判断「到没到点」，
                // 到点发事件；主线程用最新数据生成报告、弹 Windows 通知、
                // 再把同一份报告推给手机；投递回执回到主线程落盘。
                let report_entity = model_entity.clone();
                cx.spawn(async move |app: &mut AsyncApp| {
                    let (tx, rx) = async_channel::unbounded::<vigorhub::report_push::ReportEvent>();
                    vigorhub::report_push::set_sender(tx);
                    vigorhub::report_push::start_scheduler();
                    while let Ok(ev) = rx.recv().await {
                        let _ = app.update(|app| {
                            report_entity.update(app, |m, cx| {
                                let changed = match ev {
                                    vigorhub::report_push::ReportEvent::Due => {
                                        vigorhub::report_push::handle_due(m)
                                    }
                                    vigorhub::report_push::ReportEvent::Retry => {
                                        vigorhub::report_push::handle_retry(m)
                                    }
                                    vigorhub::report_push::ReportEvent::Delivered {
                                        target,
                                        ok,
                                        error,
                                    } => vigorhub::report_push::handle_delivered(
                                        m, target, ok, error,
                                    ),
                                    // 本机 toast 没弹出来：写进界面日志（程序没有控制台可打印）。
                                    vigorhub::report_push::ReportEvent::NotifyFailed(msg) => {
                                        m.log("warn", msg);
                                        true
                                    }
                                };
                                if changed {
                                    let _ = vigorhub::store::save(m);
                                }
                                cx.notify();
                            });
                        });
                    }
                })
                .detach();
            }
        });
}
