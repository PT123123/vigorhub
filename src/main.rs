//! 健康运动：桌面中转站。
//! 把手机上的「手环应用」与「gymbuddy」数据通过 WiFi ADB 拉取到本机，
//! 存入本地 JSON，并在 GPUI 窗口里展示训练 / 睡眠 / 心率的汇总与图表。
//! 同时提供系统托盘（显示/隐藏/同步/退出）与开机自启（注册表 Run 键）。

mod adb;
mod autostart;
#[cfg(target_os = "windows")]
mod dark_titlebar;
mod datastore;
mod lan;
mod model;
mod sources;
mod store;
mod sync;
mod tray;
mod ui;

use gpui::{
    App, AppContext, Application, AsyncApp, Bounds, Entity, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};

use crate::tray::TrayCommand;
use crate::ui::app::RootView;
use crate::ui::text_input::bind_keys;
use crate::model::AppModel;

fn main() {
    // 读回上次落盘的数据（重置连接状态，启动时尚未连上手机）
    let mut model = store::load();
    model.connected = false;
    model.status = "未连接".to_string();
    model.adb_path = String::new();
    // 用注册表实际状态回填「开机自启」开关，避免界面与系统设置不一致
    model.auto_start = crate::autostart::is_enabled();

    Application::new()
        .with_assets(crate::ui::assets::Assets)
        .run(move |cx: &mut App| {
            bind_keys(cx);

            let bounds = Bounds::centered(None, size(px(1024.0), px(700.0)), cx);
            let mut root_entity: Option<Entity<RootView>> = None;
            let mut model_entity: Option<Entity<AppModel>> = None;
            let _ = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("健康运动".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    window.set_window_title("健康运动");
                    // 回填上次保存的手机 IP（若有），否则显示占位符
                    let saved_ip = model.phone_ip.clone();
                    let ip_input = cx.new(|cx| {
                        let mut t =
                            crate::ui::text_input::TextInput::new(cx, "手机 IP，如 192.168.1.20");
                        if !saved_ip.is_empty() {
                            t.set_content(&saved_ip);
                        }
                        t
                    });
                    // AppModel 需包成 Entity 再交给 RootView
                    let me = cx.new(|_| model.clone());
                    let root = cx.new(|cx| RootView::new(me.clone(), ip_input, cx));
                    root_entity = Some(root.clone());
                    model_entity = Some(me);
                    root
                },
            );

            // GPUI 按系统外观画标题栏；强制 DWM 沉浸暗色，避免浅色系统下顶一条亮标题栏。
            #[cfg(target_os = "windows")]
            crate::dark_titlebar::force_dark("健康运动");

            // 初始化系统托盘：启动主线程 dispatch 任务接收托盘命令，并创建托盘图标
            if let Some(root) = root_entity {
                let root_weak = root.downgrade();
                cx.spawn(async move |app: &mut AsyncApp| {
                    let (tx, rx) = async_channel::unbounded::<TrayCommand>();
                    crate::tray::set_sender(tx);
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
                            TrayCommand::Quit => {
                                app.quit();
                            }
                        });
                    }
                })
                .detach();

                if let Err(e) = crate::tray::create_tray() {
                    eprintln!("托盘图标创建失败：{e}");
                }

                // 初始化局域网同步：主线程 dispatch 任务接收 LAN 事件，并启动发现 + 伴随服务器
                let model_entity = model_entity.clone().expect("model entity");
                let autostart_lan = model.lan_enabled;
                cx.spawn(async move |app: &mut AsyncApp| {
                    let (tx, rx) = async_channel::unbounded::<crate::lan::LanEvent>();
                    crate::lan::set_sender(tx);
                    // 发现常驻（轻量 UDP 组播，不占 TCP 端口）；伴随服务器按上次开关状态决定
                    crate::lan::start_discovery("健康运动".into(), crate::lan::DEFAULT_HTTP_PORT);
                    if autostart_lan {
                        if let Err(e) = crate::lan::start_server(crate::lan::DEFAULT_HTTP_PORT) {
                            eprintln!("局域网服务启动失败：{e}");
                        }
                    }
                    while let Ok(ev) = rx.recv().await {
                        let _ = app.update(|app| {
                            model_entity.update(app, |m, cx| {
                                crate::lan::apply_event(m, ev);
                                let _ = store::save(m);
                                cx.notify();
                            });
                        });
                    }
                })
                .detach();
            }
        });
}
