//! 主窗口的「隐藏到托盘 / 从托盘唤回」。
//!
//! GPUI 0.2.2 没有公开 `hide_window()`：`WM_CLOSE` 默认销毁窗口，而最后一个窗口
//! 销毁会让整个 App 退出（`PostQuitMessage`）。VigorHub 常驻托盘，所以：
//!
//! 1. `main.rs` 用 `Window::on_window_should_close` 拦下关闭请求并返回 `false`，
//!    窗口不销毁、进程不退出；
//! 2. 再在这里用 Win32 `ShowWindow(SW_HIDE)` 把窗口从任务栏收起；
//! 3. 托盘「显示窗口」/ 再次双击 exe 时 `ShowWindow(SW_SHOW|SW_RESTORE)` 唤回。
//!
//! 句柄用 `EnumWindows` 在**本进程**窗口里按标题匹配：不依赖 `FindWindow`
//! （实测对 GPUI 窗口不可靠），也不会误伤其它进程的同名窗口。
//! 非 Windows 平台为空实现。

#[cfg(windows)]
pub fn hide_main_window() {
    imp::hide();
}

/// 从托盘唤回主窗口：已隐藏的显示出来，最小化的还原。
#[cfg(windows)]
pub fn show_main_window() {
    imp::show();
}

#[cfg(not(windows))]
pub fn hide_main_window() {}

#[cfg(not(windows))]
pub fn show_main_window() {}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, SW_HIDE, SW_RESTORE,
        SW_SHOW, ShowWindowAsync,
    };

    struct Search {
        pid: u32,
        /// 目标标题（UTF-16，不含结尾 NUL）。
        title: Vec<u16>,
        found: HWND,
    }

    /// 主窗口句柄；窗口还没建（托盘后台模式）时返回空。
    fn main_hwnd() -> HWND {
        let mut search = Search {
            pid: unsafe { GetCurrentProcessId() },
            title: crate::WINDOW_TITLE.encode_utf16().collect(),
            found: std::ptr::null_mut(),
        };
        // EnumWindows 同步调用回调；指针只在本次调用期间有效。
        unsafe {
            EnumWindows(Some(find), &mut search as *mut Search as isize);
        }
        search.found
    }

    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> i32 {
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if pid != search.pid {
            return 1;
        }
        let mut buf = [0u16; 128];
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if n > 0 && buf[..n as usize] == search.title[..] {
            search.found = hwnd;
            return 0; // 命中即停止枚举
        }
        1
    }

    pub fn hide() {
        let hwnd = main_hwnd();
        if !hwnd.is_null() {
            unsafe {
                ShowWindowAsync(hwnd, SW_HIDE);
            }
        }
    }

    pub fn show() {
        let hwnd = main_hwnd();
        if hwnd.is_null() {
            return;
        }
        unsafe {
            // SW_SHOW 不会还原最小化的窗口，分开处理。
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            } else {
                ShowWindowAsync(hwnd, SW_SHOW);
            }
        }
    }
}
