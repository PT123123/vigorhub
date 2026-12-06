//! vigorhub-widget：桌面小组件的独立进程。
//!
//! 只做三件事：读 `state.json`（主程序落盘的数据）、渲染两块桌面卡片、
//! 自行处理拖动与位置持久化。不拉起主界面、不碰网络/托盘/同步。
//!
//! 生命周期：由主程序拉起（`widget_host`）；主程序退出时被杀；
//! `widgets_enabled` 变为 false 时读盘自退；也可被主程序用 WM_CLOSE 请退。
//!
//! 关于 DPI：本 exe 的 manifest 声明 **PerMonitorV2**（winresource 默认模板），
//! 因此窗口创建 / GetWindowRect / WM_MOVE / SetWindowPos 全部落在物理像素
//! 空间。组件内部按「96dpi 逻辑设计 + 每张卡所在显示器真实 DPI 换算」处理：
//! 位置持久化（v4）存物理屏幕绝对坐标，渲染按窗口 DPI 由 D2D 映射，跨混合
//! 缩放显示器不走样。外部测试脚本若也要比对坐标，必须同样声明 PMv2
//! （tools/test_widgets.ps1 已做），否则 DWM 会给 unaware 进程返回虚拟化坐标。

#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    vigorhub::widget::run_standalone();
}
