//! VigorHub 共享库：主程序（vigorhub.exe）的数据模型、同步、托盘与主界面。
//!
//! 进程分工（2026-12-08 起）：
//! - `vigorhub.exe`：同步 / 托盘 / GPUI 主界面 / 数据落盘（state.json）；
//! - `glassdeck.exe`（独立仓库 GlassDeck）：**独立进程**的 Win11 桌面组件框架，
//!   只读 state.json 渲染桌面卡片，自己持有窗口/渲染设备/拖动/位置持久化，
//!   不占用主进程的 UI / 事件循环。主程序负责拉起与回收（`widget_host`）。

pub mod adb;
pub mod autostart;
pub mod aw;
pub mod clash;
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
pub mod stocks;
pub mod store;
pub mod sync;
pub mod tray;
pub mod ui;
pub mod weather;
pub mod win_window;
pub mod ipc_host;
pub mod widget_host;

/// 主窗口标题：带编译期版本号（用户可在标题栏直接看到当前版本）。
/// 小组件进程「点标题唤醒主窗」和暗色标题栏都按这个标题找窗口。
pub const WINDOW_TITLE: &str = concat!("VigorHub v", env!("CARGO_PKG_VERSION"));
