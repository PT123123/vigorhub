//! 开机自启：把当前 exe 写入 Windows 注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
//!
//! 仅 Windows 平台有效；非 Windows 平台提供不报错的空实现，方便跨平台编译。

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;

    use anyhow::Result;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    use winreg::RegKey;

    const VALUE_NAME: &str = "health-motion";
    const RUN_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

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
