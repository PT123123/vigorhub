//! 进程间「唤出界面」轻量 IPC：一个隐藏的顶层窗口 + 一条自定义消息。
//!
//! 用途：主程序开机自启时以**托盘后台模式**运行（不建 GPUI 窗口，省内存）；
//! 之后用户再次双击 exe、或点击桌面组件标题时，不能再起第二个实例（会抢托盘/
//! 端口/state.json），而是向已在跑的后台实例发一条消息，让它按需建窗。
//!
//! 实现刻意用 Win32 最小面：固定类名 + `WM_APP+1`，不需要 socket / pipe / 权限。
//! - 后台实例：`spawn_host()` 在独立线程建隐藏窗口并泵消息；
//! - 唤起方：`request_show()` 找窗口、`PostMessageW(WM_APP+1)`；
//! - 找不到窗口（没装新版/没在跑）返回 false，调用方按旧逻辑继续。
//!
//! 隐藏窗口的**标题 = 本 exe 的完整路径**：既便于排查，也让「再次双击启动」
//! 能区分同版本（唤出已有界面并退出）与旧版本（走退役握手升级）。
//!
//! 仅 Windows；非 Windows 空实现。

/// 隐藏窗口类名（固定契约，跨版本兼容）。
pub const IPC_WINDOW_CLASS: &str = "vigorhub_ipc_host";

/// 唤起界面的自定义消息（WM_APP + 1）。
pub const IPC_SHOW_MESSAGE: u32 = 0x8001;

/// 请求进程优雅退出的自定义消息（WM_APP + 2）。升级握手用：新版本统一发它，
/// 走托盘「退出」同一条链路；只有没有 IPC 通道的更老版本才回退到 WM_CLOSE
/// （新版本的 WM_CLOSE 已被定义为「隐藏到托盘」）。
pub const IPC_QUIT_MESSAGE: u32 = 0x8002;

#[cfg(windows)]
mod imp {
    use std::sync::Once;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW,
        GetWindowTextW, PostMessageW, RegisterClassW, TranslateMessage, WNDCLASSW,
        WS_EX_TOOLWINDOW, WS_OVERLAPPED,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn host_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == super::IPC_SHOW_MESSAGE {
            // 跨线程只投递命令；真正的建窗在 GPUI 主循环里做。
            // 托盘 dispatch 任务可能还没 set_sender：短暂重试。
            for _ in 0..50 {
                if crate::tray::request(crate::tray::TrayCommand::Show) {
                    // 已成功投递命令
                    return 0;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            return 0;
        }
        if msg == super::IPC_QUIT_MESSAGE {
            // 升级握手：让旧实例走正常退出链路（托盘/端口/子进程都能收干净）。
            // 与 SHOW 一样预留重试：托盘 dispatch 任务可能还没 set_sender。
            for _ in 0..50 {
                if crate::tray::request(crate::tray::TrayCommand::Quit) {
                    return 0;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            return 0;
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// 请求已在跑的实例显示界面（不校验 exe 路径；组件进程点标题也用它）。
    pub fn request_show() -> bool {
        unsafe {
            let class = wide(super::IPC_WINDOW_CLASS);
            let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
            if hwnd.is_null() {
                return false;
            }
            let _ = PostMessageW(hwnd, super::IPC_SHOW_MESSAGE, 0, 0);
            true
        }
    }

    /// 仅当在跑实例与当前 exe 是**同一路径**时才请求唤出界面。
    /// 用于「再次双击启动」：同版本 → 唤出已有界面并退出本进程；
    /// 不同路径（升级/旧版本）→ 返回 false，调用方走退役握手。
    pub fn request_show_if_same_exe() -> bool {
        unsafe {
            let class = wide(super::IPC_WINDOW_CLASS);
            let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
            if hwnd.is_null() {
                return false;
            }
            let mut buf = [0u16; 1024];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            let current = std::env::current_exe()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let norm = |s: &str| s.replace('/', "\\").to_lowercase();
            if norm(&title) != norm(&current) {
                return false;
            }
            let _ = PostMessageW(hwnd, super::IPC_SHOW_MESSAGE, 0, 0);
            true
        }
    }

    /// 在当前进程启动后台 IPC 宿主线程（幂等）。
    pub fn spawn_host() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            std::thread::Builder::new()
                .name("vigorhub-ipc-host".into())
                .spawn(|| unsafe {
                    let module = GetModuleHandleW(std::ptr::null());
                    let class = wide(super::IPC_WINDOW_CLASS);
                    // 标题 = 本 exe 路径（同版本判定的依据）。
                    let title = wide(
                        &std::env::current_exe()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    );
                    let wc = WNDCLASSW {
                        lpfnWndProc: Some(host_wndproc),
                        hInstance: module as _,
                        lpszClassName: class.as_ptr(),
                        ..Default::default()
                    };
                    if RegisterClassW(&wc) == 0 {
                        return;
                    }
                    // 隐藏的顶层窗口：FindWindow 能找到，任务栏不显示。
                    let hwnd = CreateWindowExW(
                        WS_EX_TOOLWINDOW,
                        class.as_ptr(),
                        title.as_ptr(),
                        WS_OVERLAPPED,
                        0,
                        0,
                        0,
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        module as _,
                        std::ptr::null_mut(),
                    );
                    if hwnd.is_null() {
                        return;
                    }
                    let mut msg = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) != 0 {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                })
                .ok();
        });
    }
}

#[cfg(windows)]
pub use imp::{request_show, request_show_if_same_exe, spawn_host};

#[cfg(not(windows))]
pub fn request_show() -> bool {
    false
}

#[cfg(not(windows))]
pub fn request_show_if_same_exe() -> bool {
    false
}

#[cfg(not(windows))]
pub fn spawn_host() {}
