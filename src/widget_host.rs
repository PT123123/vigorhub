//! 主程序侧：拉起 / 回收独立的桌面组件进程（GlassDeck，`glassdeck.exe`）。
//!
//! 进程拆分（2026-12-06）：
//! - 桌面组件渲染在独立进程里跑，主程序只负责按 `widgets_enabled` 拉起/回收，
//!   两台程序的 CPU/GPU/内存占用在任务管理器里分得清；
//! - 数据通过 `state.json` 单向传递：主程序每次落盘后组件自己发现文件变化，
//!   组件**不反向调用**主程序的任何东西（除点标题时启动宿主 exe 外）。
//!
//! GlassDeck 是独立仓库（`..\glassdeck\`），从 0.1.30 起替代内嵌的
//! glassdeck.exe。框架与宿主解耦：拉起时用命令行传数据文件路径
//! （`--state`）与宿主 exe 路径（`--host`），数据契约是纯 JSON。
//!
//! 仅 Windows 真正拉起子进程；非 Windows 为空实现（同 autostart.rs）。

use std::sync::Mutex;

use crate::model::AppModel;

/// 已拉起的子进程句柄。主程序退出/关闭开关时优雅请退（超时兜底硬杀）。
static CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);

/// 小组件当前应有的显隐状态（托盘菜单翻转方向用）。
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// 小组件当前是否显示（镜像自 `AppModel.widgets_enabled` / 开关操作）。
pub fn is_enabled() -> bool {
    ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

fn set_enabled_flag(on: bool) {
    ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// GlassDeck exe 与主程序同目录（版本化部署 `C:\workshop\vigorhub-<版本>\` 里
/// 并排放置；开发时同在 `target\debug\`，glassdeck 单独构建后拷贝或软链）。
fn widget_exe_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = if cfg!(windows) {
        "glassdeck.exe"
    } else {
        "glassdeck"
    };
    let path = dir.join(name);
    path.exists().then_some(path)
}

/// 主程序启动时调用：按设置决定是否拉起小组件进程。
pub fn start_if_enabled(model: &AppModel) {
    set_enabled_flag(model.widgets_enabled);
    if model.widgets_enabled {
        start();
    }
}

/// 设置页 / 托盘开关：启动或停掉小组件进程。
pub fn set_enabled(on: bool) {
    set_enabled_flag(on);
    if on {
        start();
    } else {
        stop();
    }
}

/// 主程序退出时回收子进程。
pub fn shutdown() {
    stop();
}

fn start() {
    let mut child = CHILD.lock().unwrap();
    // 已有句柄且没退出就不重复启动
    if let Some(c) = child.as_mut() {
        if let Ok(None) = c.try_wait() {
            return;
        }
    }
    // 先请掉可能残留的旧小组件进程（主程序崩溃后遗留的），再拉起新的
    imp::kill_strays(std::time::Duration::from_millis(400));

    let Some(path) = widget_exe_path() else {
        eprintln!("widget host: glassdeck.exe not found next to the main exe");
        return;
    };
    let spawned = imp::spawn_widget(&path, crate::store::state_path());
    match spawned {
        Ok(c) => {
            *child = Some(c);
        }
        Err(e) => eprintln!("widget host: spawn failed: {e}"),
    }
}

fn stop() {
    if let Some(mut c) = CHILD.lock().unwrap().take() {
        // 优雅优先：先发 WM_CLOSE 让组件走自己的正常退出链路（窗口销毁、
        // DirectComposition 目标释放），超时兜底再硬杀——与 instance.rs 的
        // 「新版本请退旧版本」同一哲学：宁可慢一点，不轻易 TerminateProcess。
        imp::kill_strays(std::time::Duration::ZERO);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2500);
        loop {
            match c.try_wait() {
                Ok(Some(_)) => break, // 已干净退出
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                _ => {
                    // 超时（组件卡死）或 try_wait 出错：硬杀兜底
                    let _ = c.kill();
                    break;
                }
            }
        }
        let _ = c.wait();
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::process::Child;
    use std::time::Duration;

    /// CREATE_NO_WINDOW：组件是 GUI 子系统程序，这里再保险一次不闪控制台。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// 拉起 GlassDeck：传数据文件路径（`--state`）与宿主 exe（`--host`，
    /// 点卡片标题时启动/唤醒主程序）。框架与宿主是纯命令行 + JSON 契约。
    pub fn spawn_widget(path: &std::path::Path, state_path: std::path::PathBuf) -> std::io::Result<Child> {
        let host = std::env::current_exe().ok();
        std::process::Command::new(path)
            .arg("--state")
            .arg(&state_path)
            .arg("--host")
            .arg(host.as_deref().unwrap_or(std::path::Path::new("")))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
    }

    /// 给残留的组件窗口发 WM_CLOSE（它的 WndProc 收到后会干净退出）。
    pub fn kill_strays(wait: Duration) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, PostMessageW, WM_CLOSE,
        };

        let mut hits: Vec<isize> = Vec::new();
        unsafe extern "system" fn collect(
            hwnd: HWND,
            lparam: isize,
        ) -> i32 {
            let out = unsafe { &mut *(lparam as *mut Vec<isize>) };
            let mut buf = [0u16; 32];
            let n = unsafe {
                GetClassNameW(
                    hwnd,
                    buf.as_mut_ptr(),
                    buf.len() as i32,
                )
            };
            if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == "glassdeck_card" {
                out.push(hwnd as isize);
            }
            1
        }
        unsafe {
            EnumWindows(
                Some(collect),
                &mut hits as *mut Vec<isize> as isize,
            );
        }
        for h in hits {
            unsafe {
                PostMessageW(h as HWND, WM_CLOSE, 0, 0);
            }
        }
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::process::Child;

    pub fn spawn_widget(
        _path: &std::path::Path,
        _state_path: std::path::PathBuf,
    ) -> std::io::Result<Child> {
        Err(std::io::Error::other("widget process is Windows-only"))
    }

    pub fn kill_strays(_wait: std::time::Duration) {}
}
