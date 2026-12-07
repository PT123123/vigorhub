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
//! 2. 向这些窗口 `PostMessageW(WM_CLOSE)`，让它们走 GPUI 的正常关闭链路
//!    （窗口销毁 → `on_app_quit` → `lan/aw::shutdown` → 注销托盘），
//!    而不是 `TerminateProcess` 硬杀，后台线程与状态文件都能干净收尾；
//! 3. 最多等 8 秒确认进程真的退出，超时只警告，绝不硬杀。
//!
//! 保留旧 exe 名是为了这次更名本身：桌面此刻可能还开着 `health-motion.exe`，
//! 新名字的进程启动时必须还能把它请走，否则又变成两个实例抢端口。
//! 只依赖 Windows 标准消息，所以**旧版本（没有本模块）同样能响应**：WM_CLOSE 对
//! 任何 GPUI 窗口都有效。非 Windows 平台退化为空实现。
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
        EnumWindows, FindWindowW, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
        PostMessageW, WM_CLOSE,
    };

    /// 当前名 + 更名前的旧名，两个都算「我们自己的实例」。
    const EXE_NAMES: [&str; 2] = ["vigorhub.exe", "health-motion.exe"];
    /// 单个旧实例的最长等待时间。宁可让新实例晚几秒起来，也不硬杀旧进程。
    const WAIT_MS: u32 = 8000;

    struct Scan {
        self_pid: u32,
        current: String,
        /// 可见主窗口：发 WM_CLOSE（旧版本链路）。
        hits: Vec<(HWND, u32)>,
        /// 托盘后台模式实例的 IPC 隐藏窗口：发 IPC_QUIT（新版本链路）。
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
        unsafe {
            EnumWindows(Some(collect), &mut scan as *mut Scan as isize);
        }
        // 托盘后台模式的旧实例没有可见主窗口（WM_CLOSE 打不到它），
        // 通过隐藏 IPC 窗口投递 IPC_QUIT 走正常退出链路。
        unsafe {
            let class: Vec<u16> = crate::ipc_host::IPC_WINDOW_CLASS
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let ipc = FindWindowW(class.as_ptr(), std::ptr::null());
            if !ipc.is_null() {
                let mut pid = 0u32;
                GetWindowThreadProcessId(ipc, &mut pid);
                if pid != 0
                    && pid != scan.self_pid
                    && !scan.hits.iter().any(|(_, p)| *p == pid)
                {
                    if let Some(path) = process_path(pid) {
                        if is_legacy(&path, &scan.current) {
                            scan.ipc_hits.push((ipc, pid));
                        }
                    }
                }
            }
        }
        if scan.hits.is_empty() && scan.ipc_hits.is_empty() {
            return RetireOutcome::empty();
        }

        let mut pids: Vec<u32> = Vec::new();
        for (hwnd, pid) in &scan.hits {
            unsafe {
                PostMessageW(*hwnd, WM_CLOSE, 0, 0);
            }
            if !pids.contains(pid) {
                pids.push(*pid);
            }
        }
        for (hwnd, pid) in &scan.ipc_hits {
            unsafe {
                PostMessageW(*hwnd, crate::ipc_host::IPC_QUIT_MESSAGE, 0, 0);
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
        if let Some(path) = process_path(pid) {
            if is_legacy(&path, &scan.current) {
                scan.hits.push((hwnd, pid));
            }
        }
        1 // TRUE：继续枚举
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
