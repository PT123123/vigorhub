//! VigorHub 共享库：主程序（vigorhub.exe）与桌面小组件进程（vigorhub-widget.exe）
//! 共用同一套数据模型、时间口径、小组件渲染与推导代码。
//!
//! 进程分工（2026-12-06 起）：
//! - `vigorhub.exe`：同步 / 托盘 / GPUI 主界面 / 数据落盘（state.json）；
//! - `vigorhub-widget.exe`：**独立进程**，只读 state.json 渲染两块桌面卡片，
//!   自己持有 D3D11/D2D 设备与窗口，不占用主进程的 UI / 事件循环。
//!   主程序负责拉起与回收（`widget_host`），排查进程占用时一目了然。

pub mod adb;
pub mod autostart;
pub mod aw;
#[cfg(target_os = "windows")]
pub mod dark_titlebar;
pub mod datastore;
pub mod firewall;
pub mod instance;
pub mod lan;
pub mod model;
pub mod notify;
pub mod proc;
pub mod report;
pub mod report_push;
pub mod sources;
pub mod store;
pub mod sync;
pub mod tray;
pub mod ui;
pub mod widget;
pub mod glyph_atlas;
pub mod ipc_host;
pub mod widget_host;
pub mod widget_layout;
#[cfg(target_os = "windows")]
pub(crate) mod widget_skins;

/// 主窗口标题：带编译期版本号（用户可在标题栏直接看到当前版本）。
/// 小组件进程「点标题唤醒主窗」和暗色标题栏都按这个标题找窗口。
pub const WINDOW_TITLE: &str = concat!("VigorHub v", env!("CARGO_PKG_VERSION"));
