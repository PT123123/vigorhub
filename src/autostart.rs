//! 开机自启：把当前 exe 写入 Windows 注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
//!
//! 仅 Windows 平台有效；非 Windows 平台提供不报错的空实现，方便跨平台编译。
//!
//! 版本化部署（`C:\workshop\health-motion-<版本>\`）每次都会换 exe 路径。这里在
//! **程序启动时**自动把仍指向旧位置（旧版本目录、debug 开发目录）的 Run 条目
//! 重指到当前 exe，不需要部署脚本或任何外部命令参与。
//!
//! 首次运行**默认开启开机自启**（见 [`needs_default_enable`]）；用户之后在界面上
//! 显式开关过，就永久尊重该选择，不会在下次启动时悄悄改回去。

/// 启动时是否需要默认开启自启。
///
/// 只有「用户从未显式设置过」且「注册表里确实没有条目」时才自动开。
/// 已开启（路径由 `refresh_if_stale` 校正）、或用户手动关过，都不再动手。
pub fn needs_default_enable(configured: bool, currently_enabled: bool) -> bool {
    !configured && !currently_enabled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_enable_applies_only_on_fresh_start() {
        // 全新安装 / 升级自没有该标记的旧版本：默认开。
        assert!(needs_default_enable(false, false));
        // 已经开着：只做路径校正，不重复写。
        assert!(!needs_default_enable(false, true));
        // 用户显式关过：绝不擅自改回去。
        assert!(!needs_default_enable(true, false));
        assert!(!needs_default_enable(true, true));
    }
}

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;

    use anyhow::Result;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    const VALUE_NAME: &str = "health-motion";
    const RUN_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const EXE_NAME: &str = "health-motion.exe";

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

    /// 启动时自愈：已开启自启但指向的不是当前 exe 时，重指到当前 exe。
    ///
    /// 返回是否真的改写了注册表。满足以下全部条件才动：
    /// 1. 条目存在且非空；
    /// 2. 值指向 `health-motion.exe`（也就是我们自己的产物）；
    /// 3. 与当前 exe 路径不同。
    ///
    /// 不限目录：除了旧版本化部署目录，debug 开发跑一次默认开启后留下的
    /// `target\debug\health-motion.exe` 也属于「我们的陈旧条目」，不重指的话
    /// 开机会永远拉起旧构建。值名是我们的，指向别处只可能是历史版本残留。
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
        // 只动指向本程序 exe 的条目，其它程序的同名值一律不碰。
        if !normalized(&old).ends_with(EXE_NAME) {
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
