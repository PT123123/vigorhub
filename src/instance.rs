//! 单实例升级握手：启动新版本时，让仍在运行的旧版本实例优雅退出。
//!
//! 版本化部署每次换 `C:\workshop\vigorhub-<版本>\` 目录，旧 exe 从不被覆盖。
//! 于是「明明跑了新版、界面却还是旧的」几乎总是因为旧进程还活着：它占着系统托盘、
//! TCP 端口、UDP 组播，以及 `%LOCALAPPDATA%\vigorhub\state.json`。
//!
//! 这里在 `Application::new()` **之前**做一次握手：
//!
//! 1. 枚举所有顶层窗口，找出 exe 名为 `vigorhub.exe`（或更名前的
//!    `health-motion.exe`）、**路径与当前 exe 不同**的进程（即旧版本实例）。
//!    同路径实例不动，避免误伤用户有意的双开；
//! 2. 对带隐藏 IPC 通道（`ipc_host`）的实例发 `IPC_QUIT`，走托盘「退出」同一条
//!    链路（`app.quit` → `on_app_quit` → `lan/aw::shutdown` → 注销托盘）；
//!    只有更老的、没有 IPC 通道的实例才发 `WM_CLOSE`——新版本把 `WM_CLOSE`
//!    定义为「隐藏到托盘」，不能再拿它当退出信号；
//! 3. 最多等 8 秒确认进程真的退出，超时只警告，绝不硬杀。
//!
//! 保留旧 exe 名是为了这次更名本身：桌面此刻可能还开着 `health-motion.exe`，
//! 新名字的进程启动时必须还能把它请走，否则又变成两个实例抢端口。
//! `IPC_QUIT` 与 `WM_CLOSE` 都是 Windows 标准消息/自定义消息，旧版本按自己的
//! 能力响应：有 IPC 通道的走前者，没有的走后者。非 Windows 平台退化为空实现。
//!
//! 主程序是 GUI 子系统（没有控制台），所以退不干净时**不能靠打印告警**——
//! 告警随返回值交给调用方，由它写进界面日志。

/// 旧实例退役的结果。
pub struct RetireOutcome {
    /// 已经优雅退出的旧实例 pid。
    pub retired: Vec<u32>,
    /// 没退干净的旧实例告警（写进界面日志）。
    pub warnings: Vec<String>,
}

impl RetireOutcome {
    /// 什么都没有发生（非 Windows 平台，或没有旧实例在跑）。
    pub fn empty() -> Self {
        RetireOutcome {
            retired: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::path::Path;

    use super::RetireOutcome;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
        PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowTextLengthW, GetWindowThreadProcessId,
        IsWindowVisible, PostMessageW, WM_CLOSE,
    };

    /// 当前名 + 更名前的旧名，两个都算「我们自己的实例」。
    const EXE_NAMES: [&str; 2] = ["vigorhub.exe", "health-motion.exe"];
    /// 单个旧实例的最长等待时间。宁可让新实例晚几秒起来，也不硬杀旧进程。
    const WAIT_MS: u32 = 8000;

    struct Scan {
        self_pid: u32,
        current: String,
        /// 可见主窗口：没有 IPC 通道的旧版本走 WM_CLOSE。
        hits: Vec<(HWND, u32)>,
        /// 隐藏 IPC 通道窗口：新版本走 IPC_QUIT（WM_CLOSE 现在只隐藏到托盘）。
        ipc_hits: Vec<(HWND, u32)>,
    }

    pub fn retire_legacy_instances() -> RetireOutcome {
        let Ok(current) = std::env::current_exe() else {
            return RetireOutcome::empty();
        };
        let mut scan = Scan {
            self_pid: unsafe { GetCurrentProcessId() },
            current: norm(&current.to_string_lossy()),
            hits: Vec::new(),
            ipc_hits: Vec::new(),
        };

        // EnumWindows 同步回调；指针只在本次调用期间有效，不跨线程。
        // 可见主窗口与隐藏 IPC 窗口都在这一步按进程归类（IPC 窗口不可见，
        // 下面按类名单独识别）。
        unsafe {
            EnumWindows(Some(collect), &mut scan as *mut Scan as isize);
        }
        if scan.hits.is_empty() && scan.ipc_hits.is_empty() {
            return RetireOutcome::empty();
        }

        let mut pids: Vec<u32> = Vec::new();
        // 新版本优先走 IPC_QUIT（与托盘「退出」同一链路）。同一 pid 有 IPC
        // 通道时绝不能再发 WM_CLOSE：新版本把它当成「隐藏到托盘」，退不掉。
        for (hwnd, pid) in &scan.ipc_hits {
            unsafe {
                PostMessageW(*hwnd, crate::ipc_host::IPC_QUIT_MESSAGE, 0, 0);
            }
            if !pids.contains(pid) {
                pids.push(*pid);
            }
        }
        // 没有 IPC 通道的更老版本：WM_CLOSE 是唯一能触发退出的标准消息。
        for (hwnd, pid) in &scan.hits {
            if scan.ipc_hits.iter().any(|(_, p)| p == pid) {
                continue;
            }
            unsafe {
                PostMessageW(*hwnd, WM_CLOSE, 0, 0);
            }
            if !pids.contains(pid) {
                pids.push(*pid);
            }
        }

        let mut retired = Vec::new();
        let mut warnings = Vec::new();
        for pid in pids {
            let handle: HANDLE = unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            };
            if handle.is_null() {
                // 进程在消息发出后已经退出（或已无权访问），视为收尾完成。
                retired.push(pid);
                continue;
            }
            let result = unsafe { WaitForSingleObject(handle, WAIT_MS) };
            unsafe {
                CloseHandle(handle);
            }
            if result == WAIT_OBJECT_0 {
                retired.push(pid);
            } else {
                warnings.push(format!(
                    "旧版本 pid {pid} 未能在 {WAIT_MS}ms 内优雅退出（wait={result}）；\
                     不强制结束，请从托盘手动退出。"
                ));
            }
        }
        RetireOutcome { retired, warnings }
    }

    /// EnumWindows 回调：只挑出「自家 exe 名、不同路径」的顶层窗口。
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> i32 {
        let scan = unsafe { &mut *(lparam as *mut Scan) };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if pid == 0 || pid == scan.self_pid {
            return 1;
        }
        // IPC 是隐藏窗口（无 WS_VISIBLE），必须先按类名认出来，否则会被下面
        // 的可见性过滤挡掉。新版本靠它走 IPC_QUIT 退出。
        if is_ipc_window(hwnd) {
            if !scan.ipc_hits.iter().any(|(_, p)| *p == pid) && is_legacy_pid(pid, scan) {
                scan.ipc_hits.push((hwnd, pid));
            }
            return 1;
        }
        // 只认可见、带标题的主窗口。GPUI 还有一个隐藏的平台消息窗口
        // （无 WS_VISIBLE、无标题），给它发 WM_CLOSE 不会走应用退出链路。
        if unsafe { IsWindowVisible(hwnd) } == 0
            || unsafe { GetWindowTextLengthW(hwnd) } == 0
        {
            return 1;
        }
        // 同一进程只保留一个窗口，避免重复投递 WM_CLOSE。
        if scan.hits.iter().any(|(_, p)| *p == pid) {
            return 1;
        }
        if is_legacy_pid(pid, scan) {
            scan.hits.push((hwnd, pid));
        }
        1 // TRUE：继续枚举
    }

    fn is_ipc_window(hwnd: HWND) -> bool {
        let mut buf = [0u16; 128];
        let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if n <= 0 {
            return false;
        }
        String::from_utf16_lossy(&buf[..n as usize]) == crate::ipc_host::IPC_WINDOW_CLASS
    }

    fn is_legacy_pid(pid: u32, scan: &Scan) -> bool {
        process_path(pid)
            .map(|path| is_legacy(&path, &scan.current))
            .unwrap_or(false)
    }

    /// 读进程 exe 的完整路径。查询失败（进程刚退出 / 权限不足）一律跳过，不猜测。
    fn process_path(pid: u32) -> Option<String> {
        let handle: HANDLE = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
        };
        unsafe {
            CloseHandle(handle);
        }
        if ok == 0 || len as usize > buf.len() {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }

    fn is_legacy(path: &str, current: &str) -> bool {
        let name = Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let ours = EXE_NAMES
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known));
        ours && norm(path) != current
    }

    /// Windows 路径大小写不敏感，且可能带 `\\?\` 前缀。
    fn norm(path: &str) -> String {
        let p = path.replace('/', "\\");
        p.strip_prefix("\\\\?\\")
            .unwrap_or(&p)
            .to_lowercase()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_other_paths_count_as_legacy() {
            let cur = norm(r"C:\workshop\vigorhub-0.1.6\vigorhub.exe");
            assert!(!is_legacy(r"C:\workshop\vigorhub-0.1.6\vigorhub.exe", &cur));
            assert!(is_legacy(r"C:\workshop\vigorhub-0.1.5\vigorhub.exe", &cur));
            assert!(is_legacy(r"C:\Users\user\Desktop\vigorhub\target\debug\vigorhub.exe", &cur));
            assert!(!is_legacy(r"C:\workshop\other\tool.exe", &cur));
        }

        #[test]
        fn pre_rename_exe_is_still_recognized_as_legacy() {
            let cur = norm(r"C:\Users\user\Desktop\vigorhub\target\debug\vigorhub.exe");
            assert!(is_legacy(r"C:\workshop\health-motion-0.1.5\health-motion.exe", &cur));
            assert!(is_legacy(r"C:\Users\user\Desktop\vigorhub\target\debug\health-motion.exe", &cur));
        }

        #[test]
        fn path_comparison_ignores_case_and_separators() {
            assert_eq!(
                norm(r"C:/Workshop/VigorHub-0.1.5/VigorHub.exe"),
                norm(r"c:\workshop\vigorhub-0.1.5\vigorhub.exe")
            );
            assert_eq!(
                norm(r"\\?\C:\workshop\vigorhub-0.1.5\vigorhub.exe"),
                norm(r"c:\workshop\vigorhub-0.1.5\vigorhub.exe")
            );
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::RetireOutcome;

    /// 非 Windows 平台没有版本化目录部署，无需握手。
    pub fn retire_legacy_instances() -> RetireOutcome {
        RetireOutcome::empty()
    }
}

pub use imp::retire_legacy_instances;
