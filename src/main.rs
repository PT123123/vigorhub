//! VigorHub：桌面中转站（主程序）。
//! 把手机上的「手环应用」与「gymbuddy」数据通过 WiFi ADB 拉取到本机，
//! 存入本地 JSON，并在 GPUI 窗口里展示训练 / 睡眠 / 心率的汇总与图表。
//! 同时提供系统托盘（显示/隐藏/同步/退出）与开机自启（注册表 Run 键）。
//! 窗口的 X / Alt+F4 = 隐藏到托盘（进程与后台任务继续运行）；真正退出只走
//! 托盘菜单「退出」或版本升级握手。
//!
//! 桌面组件（今日碎片 / 昨晚睡眠）运行在**独立进程** `glassdeck.exe`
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
    // 同一 exe 已有实例在跑（含托盘后台模式）：请求它唤出界面后直接退出。
    // 避免抢托盘/端口/state.json；不同路径的旧版本仍走下面的退役握手升级。
    if vigorhub::ipc_host::request_show_if_same_exe() {
        return;
    }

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
    // 开机自启（Run 键带 --autostart）以「托盘后台」模式启动：**不建主窗口**。
    // GPUI/wgpu 的窗口内存只在用户真正打开界面时占用；手动双击启动仍直接开窗。
    let start_headless = std::env::args().any(|a| a == vigorhub::autostart::HEADLESS_ARG);

    Application::new()
        .with_assets(vigorhub::ui::assets::Assets)
        .run(move |cx: &mut App| {
            bind_keys(cx);

            // 应用退出（托盘「退出」/升级握手）时显式收掉 LAN / AW 线程与端口，
            // 以及独立的桌面组件进程。关窗不走这里：X = 隐藏到托盘。
            cx.on_app_quit(|_| async {
                vigorhub::lan::shutdown();
                vigorhub::aw::shutdown();
                vigorhub::report_push::shutdown();
                vigorhub::weather::shutdown();
                vigorhub::stocks::shutdown();
                vigorhub::clash::shutdown();
                vigorhub::widget_host::shutdown();
                vigorhub::tray::remove_tray();
            })
            .detach();

            // 模型实体与窗口解耦：后台同步/托盘在没有窗口时也照常更新它。
            let model_entity: Entity<AppModel> = cx.new(|_| model.clone());
            // 当前 UI 根视图（窗口按需创建后才存在）；托盘 Sync 用它触发界面反馈。
            type RootSlot = std::rc::Rc<std::cell::RefCell<Option<gpui::WeakEntity<RootView>>>>;
            let root_slot: RootSlot = std::rc::Rc::new(std::cell::RefCell::new(None));

            // 按需建窗（幂等：已有窗口就激活）。开机自启不开窗，
            // 点托盘「显示」/手动双击启动时才调用。
            fn open_ui(app: &mut App, model_entity: Entity<AppModel>, root_slot: RootSlot) {
                if let Some(wh) = app.windows().first().copied() {
                    // 从托盘/再次双击唤回：隐藏的窗口先显示（最小化的顺带还原），
                    // 再交给 GPUI 激活。
                    vigorhub::win_window::show_main_window();
                    let _ = app.update_window(wh, |_, window, _| window.activate_window());
                    return;
                }
                let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), app);
                let opened = app.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: Some(TitlebarOptions {
                            title: Some(vigorhub::WINDOW_TITLE.into()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    {
                        let model_for_window = model_entity.clone();
                        move |window, cx| {
                            window.set_window_title(vigorhub::WINDOW_TITLE);
                            // X / Alt+F4 = 收进托盘：拦下关闭请求并隐藏窗口，
                            // 进程、托盘、同步与桌面组件继续运行；真正退出只走
                            // 托盘菜单「退出」（app.quit 不走 WM_CLOSE）。
                            // 非 Windows 没有对应的隐藏实现，保持默认关窗行为。
                            #[cfg(target_os = "windows")]
                            window.on_window_should_close(cx, |_, _| {
                                vigorhub::win_window::hide_main_window();
                                false
                            });
                            let root = cx.new(|cx| RootView::new(model_for_window.clone(), cx));
                            *root_slot.borrow_mut() = Some(root.downgrade());
                            root
                        }
                    },
                );
                match opened {
                    Ok(_) => {
                        // GPUI 按系统外观画标题栏；强制 DWM 沉浸暗色。
                        #[cfg(target_os = "windows")]
                        vigorhub::dark_titlebar::force_dark(vigorhub::WINDOW_TITLE);
                    }
                    Err(e) => {
                        model_entity.update(app, |m, cx| {
                            m.log("warn", format!("主窗口创建失败：{e}"));
                            cx.notify();
                        });
                    }
                }
            }

            if !start_headless {
                open_ui(cx, model_entity.clone(), root_slot.clone());
            }

            // ---- 系统托盘：常驻（无论界面是否打开）----
            let tray_model = model_entity.clone();
            let tray_root_slot = root_slot.clone();
            cx.spawn(async move |app: &mut AsyncApp| {
                let (tx, rx) = async_channel::unbounded::<TrayCommand>();
                vigorhub::tray::set_sender(tx);
                // 循环接收托盘命令，在主线程安全地操作窗口（AsyncApp 不跨线程）
                while let Ok(cmd) = rx.recv().await {
                    let _ = app.update(|app| match cmd {
                        TrayCommand::Show => {
                            open_ui(app, tray_model.clone(), tray_root_slot.clone());
                        }
                        TrayCommand::Hide => {
                            // 与关窗同一语义：收进托盘（不是最小化到任务栏），
                            // 托盘「显示窗口」原样唤回。
                            vigorhub::win_window::hide_main_window();
                        }
                        TrayCommand::Sync => {
                            let root = tray_root_slot
                                .borrow()
                                .as_ref()
                                .and_then(|weak| weak.upgrade());
                            if let Some(rv) = root {
                                rv.update(app, |view, cx| view.trigger_sync(cx));
                            } else {
                                // 无界面时的「立即同步」：直接拉一轮，结果写进模型；
                                // 下次打开界面即可看到（界面侧不丢事件）。
                                vigorhub::aw::pull_now();
                                let peers = vigorhub::lan::request_pull_all();
                                let count = peers.len();
                                tray_model.update(app, |m, cx| {
                                    if count == 0 {
                                        m.set_status("正在自动搜索设备…");
                                        m.log("info", "后台模式：正在等待局域网组播宣告");
                                    } else {
                                        m.set_status("正在同步…");
                                        m.log("info", format!("后台模式：开始拉取 {count} 台设备"));
                                    }
                                    let _ = vigorhub::store::save(m);
                                    cx.notify();
                                });
                            }
                        }
                        TrayCommand::Widgets(show) => {
                            // 托盘开关 = 设置页开关：同一处落盘，widget_host
                            // 拉起 / 回收独立的小组件进程。
                            tray_model.update(app, |m, cx| {
                                m.widgets_enabled = show;
                                m.log(
                                    "info",
                                    format!(
                                        "桌面组件已{}",
                                        if show { "显示" } else { "隐藏" }
                                    ),
                                );
                                let _ = vigorhub::store::save(m);
                                cx.notify();
                            });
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
                //（主程序是 GUI 程序，没有控制台可打印）。
                let msg = format!("托盘图标创建失败：{e}");
                model_entity.update(cx, |m, cx| {
                    m.log("warn", msg);
                    cx.notify();
                });
            }

            // 隐藏 IPC 宿主：托盘后台模式下，再次双击 exe / 点组件标题时用它
            // 唤出界面（避免起第二实例）。
            vigorhub::ipc_host::spawn_host();

            // 桌面组件（今日碎片 / 昨晚睡眠）：独立进程，这里只负责拉起；
            // 数据经 state.json 单向传递（主程序落盘 → 组件进程读盘重绘）。
            vigorhub::widget_host::start_if_enabled(&model);

            // ---- 天气 / 行情：桌面组件的另外两块数据源，无窗口也轮询 ----
            vigorhub::weather::init(&model);
            vigorhub::stocks::init(&model);
            let weather_entity = model_entity.clone();
            cx.spawn(async move |app: &mut AsyncApp| {
                let (tx, rx) = async_channel::unbounded::<vigorhub::weather::WeatherEvent>();
                vigorhub::weather::set_sender(tx);
                vigorhub::weather::start_polling();
                while let Ok(ev) = rx.recv().await {
                    let _ = app.update(|app| {
                        weather_entity.update(app, |m, cx| {
                            vigorhub::weather::apply_event(m, ev);
                            let _ = vigorhub::store::save(m);
                            cx.notify();
                        });
                    });
                }
            })
            .detach();
            let stock_entity = model_entity.clone();
            cx.spawn(async move |app: &mut AsyncApp| {
                let (tx, rx) = async_channel::unbounded::<vigorhub::stocks::StockEvent>();
                vigorhub::stocks::set_sender(tx);
                vigorhub::stocks::start_polling();
                while let Ok(ev) = rx.recv().await {
                    let _ = app.update(|app| {
                        stock_entity.update(app, |m, cx| {
                            vigorhub::stocks::apply_event(m, ev);
                            let _ = vigorhub::store::save(m);
                            cx.notify();
                        });
                    });
                }
            })
            .detach();

            // ---- Clash 流量：桌面组件「Clash 流量」卡片的数据源，无窗口也轮询 ----
            // 采集与累计都在后台线程（纯 Rust，不依赖 node / python 运行时）；
            // 快照单独写 clash_traffic.json，不进 1.6MB 的 state.json。
            // 这里只消费「值得进日志」的事件（越阈值 / 拉取失败），不每轮发。
            let clash_entity = model_entity.clone();
            cx.spawn(async move |app: &mut AsyncApp| {
                let (tx, rx) = async_channel::unbounded::<vigorhub::clash::ClashEvent>();
                vigorhub::clash::set_sender(tx);
                vigorhub::clash::start_polling();
                while let Ok(ev) = rx.recv().await {
                    let _ = app.update(|app| {
                        clash_entity.update(app, |m, cx| {
                            vigorhub::clash::apply_event(m, ev);
                            let _ = vigorhub::store::save(m);
                            cx.notify();
                        });
                    });
                }
            })
            .detach();

            // ---- 局域网同步：后台任务与界面解耦，无窗口也运行 ----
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
                // 发现常驻（轻量 UDP 组播，不占 TCP 端口）；宣告里的端口由服务
                // 启动后写入的 ACTIVE_PORT 决定，不需要在这里传固定值。
                vigorhub::lan::start_discovery("VigorHub".into());
                vigorhub::lan::start_auto_sync();
                if autostart_lan {
                    // 端口被占用时由程序自动顺延并把真实端口回写模型，不依赖外部脚本。
                    if let Err(e) = vigorhub::lan::start_server(preferred_port) {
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

            // ---- ActivityWatch 使用数据：无窗口也轮询 ----
            let aw_entity = model_entity.clone();
            let aw_cursors = model.aw_cursors.clone();
            cx.spawn(async move |app: &mut AsyncApp| {
                let (tx, rx) = async_channel::unbounded::<vigorhub::aw::AwEvent>();
                vigorhub::aw::set_sender(tx);
                // 先把启动时读到的桶游标灌给拉取线程，保证增量幂等。
                vigorhub::aw::sync_cursors(&aw_cursors);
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

            // ---- 状态报告调度：无窗口也运行 ----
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
        });
}
