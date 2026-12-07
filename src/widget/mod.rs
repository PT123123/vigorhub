//! 桌面组件框架（`vigorhub-widget.exe` 的全部实现）。
//!
//! ## 分层架构（2026-12-07 二次重构）
//! 目标：把「和 Win32 打交道的部分」「渲染后端」「样式」「界面内容」「数据」
//! 彻底分层，让这套代码能作为**桌面组件基础框架**复用——以后加股票 / 天气
//! 等新卡片时只写皮肤，不碰框架。
//!
//! 依赖方向（上层依赖下层，下层不知道上层）：
//!
//! ```text
//!   engine    引擎：进程生命周期、数据监视、卡片调度（不含皮肤内容）
//!     │ 皮肤内容只通过 skins::SKINS 注册表进入引擎
//!     ▼
//!   skins     皮肤层：每块卡片的内容/视图模型，注册进 SKINS
//!     │ 只依赖 canvas 契约 + theme 样式，不知道 Win32 / D2D 的存在
//!     ▼
//!   canvas    绘制契约：Canvas trait —— 皮肤可见的全部绘制 API（跨平台纯 Rust）
//!   theme     样式层：调色板 / 圆角 / 字体 / 卡片外观原语
//!     ▲
//!   render    渲染后端：D3D11+D2D GPU 光栅 → 分层窗口呈现（实现 Canvas）
//!     ▲
//!   platform  Win32 平台层：窗口/消息泵/拖动/桌面 z 序/DPI/单实例
//!             （整个框架唯一允许直接调 Win32 窗口 API 的模块）
//!
//!   persist   位置持久化（按皮肤 id 存物理坐标，含 v4 迁移）
//!   layout    数据层：AppModel → WidgetSnapshot 快照（纯函数，可单测）
//! ```
//!
//! ## 进程分工（2026-06 起）
//! 主程序（vigorhub.exe）只管同步 / 托盘 / 主界面 / 数据落盘（state.json）；
//! 小组件进程只读 `state.json`，拥有自己的 D3D11/D2D 设备、窗口、拖动和位置
//! 持久化，不占主进程的 UI / 事件循环。数据流单向：主程序写盘 →
//! 本进程发现文件变化（mtime + 大小）→ 重绘。`widgets_enabled` 变 false 时
//! 进程自退；主程序退出时经 [`crate::widget_host`] 回收子进程。
//!
//! ## 渲染形态（Rainmeter OnDesktop 的形态 + GPU 光栅）
//! - **桌面层级**：顶层 `WS_EX_LAYERED` 窗口不做 owner 绑定，层级由
//!   EVENT_SYSTEM_FOREGROUND 驱动（见 `platform` / `engine` 内注释）。
//! - **逐像素 alpha**：`UpdateLayeredWindow` 预乘 BGRA；DWM 只对顶层窗口做
//!   alpha 合成（DComp 子窗口 = 黑角/不透明；分层子窗口跨进程不合成）。
//! - **GPU 光栅化**：D3D11 + D2D 画进纹理 → staging 读回 → DIB → 分层呈现。
//!   文字不走运行时 DirectWrite：用构建期预栅格化的字形图集
//!   （[`crate::glyph_atlas`]）在 DIB 里 1:1 合成，省掉 dwrite.dll + 字体映射
//!   的 ~60MB 私有内存开销。卡片只在数据变化/跨天/拖动停稳时重绘。
//! - **拖动**：自实现（SetCapture + 手动 SetWindowPos），标题小块点击唤醒
//!   主程序窗口。
//! - **位置持久化**：物理屏幕绝对坐标，v5 起按皮肤 id 存（`widget_pos.json`）。
//!
//! 仅 Windows 有效；非 Windows `run_standalone` 为不报错的空实现（同 autostart.rs）。

#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod render;

mod canvas;
mod layout;
mod persist;
mod skins;
mod theme;

/// 独立进程入口（`vigorhub-widget.exe` 的 main 调用）。
pub fn run_standalone() {
    #[cfg(windows)]
    engine::run_standalone();
}
