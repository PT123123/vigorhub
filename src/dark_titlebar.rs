//! Windows 原生标题栏强制跟随应用的深色主题。
//!
//! GPUI 0.2.2 在 Windows 上按「系统外观」调用 DWM 的沉浸式暗色模式，没有公开
//! 强制设为 Dark 的 API。系统若处于浅色模式，深色内容区上面会顶一条亮色标题栏。
//! 因此在窗口创建之后，用窗口标题找到 HWND 并补设一次 DWM 属性；找不到窗口时
//! 静默跳过（此时仍由系统外观决定），不影响应用运行。

use windows_sys::Win32::{
    Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
    UI::WindowsAndMessaging::FindWindowW,
};
use windows_sys::core::BOOL;

pub fn force_dark(window_title: &str) {
    let mut title: Vec<u16> = window_title.encode_utf16().collect();
    title.push(0); // PCWSTR 需要 NUL 结尾
    unsafe {
        // GPUI 的窗口类名不固定，标题是我们自己设置的，按标题定位即可。
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return;
        }
        let enabled: BOOL = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &enabled as *const BOOL as *const std::ffi::c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}
