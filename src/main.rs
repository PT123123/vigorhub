//! 健康运动：桌面中转站。
//! 把手机上的「手环应用」与「gymbuddy」数据通过 WiFi ADB 拉取到本机，
//! 存入本地 JSON，并在 GPUI 窗口里展示训练 / 睡眠 / 心率的汇总与图表。

mod adb;
mod datastore;
mod model;
mod sources;
mod store;
mod sync;
mod ui;

use gpui::{AppContext, Application, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

use crate::ui::app::RootView;
use crate::ui::text_input::bind_keys;

fn main() {
    // 读回上次落盘的数据（重置连接状态，启动时尚未连上手机）
    let mut model = store::load();
    model.connected = false;
    model.status = "未连接".to_string();
    model.adb_path = String::new();

    Application::new()
        .run(move |cx: &mut App| {
            bind_keys(cx);

            let bounds = Bounds::centered(None, size(px(1024.0), px(700.0)), cx);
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
                    let model = cx.new(|_| model.clone());
                    cx.new(|cx| RootView::new(model, ip_input, cx))
                },
            );
        });
}
