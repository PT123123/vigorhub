//! 开机自启：把当前 exe 写入 Windows 注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
//!
//! 仅 Windows 平台有效；非 Windows 平台提供不报错的空实现，方便跨平台编译。
//!
//! 版本化部署（`C:\workshop\health-motion-<版本>\`）每次都会换 exe 路径。这里在
//! **程序启动时**自动把仍指向旧版本目录的 Run 条目重指到当前 exe，不需要部署脚本
//! 或任何外部命令参与；也不会主动开启自启，更不会改动指向其它位置的自定义路径。

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;

    use anyhow::Result;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    const VALUE_NAME: &str = "health-motion";
    const RUN_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const EXE_NAME: &str = "health-motion.exe";
    const WORKSHOP: &str = r"C:\workshop";

    /// 当前可执行文件的绝对路径。
    pub fn exe_path() -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    /// 是否已开启开机自启（Run 键下存在本程序条目即视为开启）。
    pub fn is_enabled() -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        match hkcu.open_subkey(RUN_PATH) {
            Ok(run) => run.get_value::<String, _>(VALUE_NAME).map(|v| !v.is_empty()).unwrap_or(false),
            Err(_) => false,
        }
    }

    /// 开启开机自启：写入 Run 键，值为 exe 完整路径（带引号，避免路径含空格出错）。
    pub fn enable() -> Result<()> {
        let exe = exe_path().ok_or_else(|| anyhow::anyhow!("无法获取当前 exe 路径"))?;
        let path = format!("\"{}\"", exe.display());
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (run, _) = hkcu.create_subkey(RUN_PATH)?;
        run.set_value(VALUE_NAME, &path)?;
        Ok(())
    }

    /// 关闭开机自启：删除 Run 键下的条目（键不存在也不报错）。
    pub fn disable() -> Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(run) = hkcu.open_subkey_with_flags(RUN_PATH, KEY_SET_VALUE) {
            let _ = run.delete_value(VALUE_NAME);
        }
        Ok(())
    }

    /// 启动时自愈：已开启自启但指向**旧的版本化部署目录**时，重指到当前 exe。
    ///
    /// 返回是否真的改写了注册表。满足以下全部条件才动：
    /// 1. 条目存在且非空；
    /// 2. 值指向 `C:\workshop\` 下的 `health-motion.exe`（也就是我们自己的部署产物）；
    /// 3. 与当前 exe 路径不同。
    /// 手填的自定义路径、指向开发目录的路径一律不动，避免替用户改掉有意的配置。
    pub fn refresh_if_stale() -> Result<bool> {
        let current = exe_path().ok_or_else(|| anyhow::anyhow!("无法获取当前 exe 路径"))?;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let run = match hkcu.open_subkey_with_flags(RUN_PATH, KEY_READ | KEY_SET_VALUE) {
            Ok(k) => k,
            Err(_) => return Ok(false), // Run 键不存在 = 没开自启
        };
        let raw: String = match run.get_value(VALUE_NAME) {
            Ok(v) => v,
            Err(_) => return Ok(false), // 没开自启，绝不主动创建
        };

        let old = raw.trim().trim_matches('"').to_string();
        if old.is_empty() {
            return Ok(false);
        }
        let normalized = |s: &str| s.replace('/', "\\").to_lowercase();
        if normalized(&old) == normalized(&current.to_string_lossy()) {
            return Ok(false);
        }
        // 只认 workshop 下本程序的 exe，`C:\workshop\` 前缀 + 文件名双重判断。
        if !normalized(&old).starts_with(&normalized(&format!("{WORKSHOP}\\")))
            || !normalized(&old).ends_with(EXE_NAME)
        {
            return Ok(false);
        }

        let fresh = format!("\"{}\"", current.display());
        run.set_value(VALUE_NAME, &fresh)?;
        Ok(true)
    }
}

#[cfg(windows)]
pub use imp::*;

#[cfg(not(windows))]
pub fn exe_path() -> Option<std::path::PathBuf> {
    None
}
#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}
#[cfg(not(windows))]
pub fn enable() -> anyhow::Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn disable() -> anyhow::Result<()> {
    Ok(())
}
#[cfg(not(windows))]
pub fn refresh_if_stale() -> anyhow::Result<bool> {
    Ok(false)
}
