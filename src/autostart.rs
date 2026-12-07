//! 开机自启：把当前 exe 写入 Windows 注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
//!
//! 仅 Windows 平台有效；非 Windows 平台提供不报错的空实现，方便跨平台编译。
//!
//! 版本化部署（`C:\workshop\vigorhub-<版本>\`）每次都会换 exe 路径。这里在
//! **程序启动时**自动把仍指向旧位置（旧版本目录、debug 开发目录）的 Run 条目
//! 重指到当前 exe，不需要部署脚本或任何外部命令参与。
//!
//! 项目从 `health-motion` 更名为 `vigorhub` 后，Run 值名也换了。旧值名
//! `health-motion` 若仍指向我们的 exe，启动时迁移成新值名并删掉旧值：
//! 否则「用户已开启自启」会被误判成关，还会残留一个开机拉起旧构建的条目。
//!
//! 首次运行**默认开启开机自启**（见 [`needs_default_enable`]）；用户之后在界面上
//! 显式开关过，就永久尊重该选择，不会在下次启动时悄悄改回去。
//!
//! 自启启动带 [`HEADLESS_ARG`]（`--autostart`）：主程序以“托盘后台”模式运行，
//! **不创建主窗口**（GPUI/wgpu 窗口占内存，用户不常开界面时没必要常驻），
//! 点托盘「显示」才按需建窗。手动双击启动仍直接打开界面。

/// 开机自启附加参数：后台模式，不建主窗口。
pub const HEADLESS_ARG: &str = "--autostart";

/// 从 Run 值里解析出 exe 路径（兼容带参数与不带参数的旧写法）。
fn value_path(value: &str) -> String {
    let trimmed = value.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").to_string()
    } else {
        trimmed.split_whitespace().next().unwrap_or("").to_string()
    }
}

/// 启动时是否需要默认开启自启。
///
/// 只有「用户从未显式设置过」且「注册表里确实没有条目」时才自动开。
/// 已开启（路径由 `refresh_if_stale` 校正）、或用户手动关过，都不再动手。
pub fn needs_default_enable(configured: bool, currently_enabled: bool) -> bool {
    !configured && !currently_enabled
}

/// Run 值是否指向我们自己的产物。更名前后的两个 exe 名都算，这样旧值名 /
/// 旧 exe 的残留能被安全识别，同时绝不碰别的程序的同名值。
fn is_our_exe(value: &str) -> bool {
    let normalized = value_path(value).replace('/', "\\").to_lowercase();
    ["vigorhub.exe", "health-motion.exe"]
        .iter()
        .any(|name| normalized.ends_with(name))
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

    #[test]
    fn our_exe_values_cover_both_names() {
        assert!(is_our_exe(r"C:\workshop\vigorhub-0.1.6\vigorhub.exe"));
        assert!(is_our_exe(r"C:\workshop\health-motion-0.1.5\health-motion.exe"));
        assert!(is_our_exe(r#""C:\Users\user\Desktop\vigorhub\target\debug\vigorhub.exe""#));
        // 开机自启值带 --autostart 参数：路径解析要能穿透参数
        assert!(is_our_exe(r#""C:\workshop\vigorhub-0.1.6\vigorhub.exe" --autostart"#));
        assert!(!is_our_exe(r#""C:\other\tool.exe" --autostart"#));
        assert!(!is_our_exe(r"C:\other\tool.exe"));
        assert!(!is_our_exe(""));
    }

    #[test]
    fn value_path_strips_quotes_and_args() {
        assert_eq!(
            value_path(r#""C:\a b\vigorhub.exe" --autostart"#),
            r"C:\a b\vigorhub.exe"
        );
        assert_eq!(value_path(r"C:\clear\vigorhub.exe --autostart"), r"C:\clear\vigorhub.exe");
        assert_eq!(value_path(r#""C:\a\vigorhub.exe""#), r"C:\a\vigorhub.exe");
    }
}

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;

    use anyhow::Result;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
    use winreg::RegKey;

    const VALUE_NAME: &str = "vigorhub";
    const LEGACY_VALUE_NAME: &str = "health-motion";
    const RUN_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

    /// 当前可执行文件的绝对路径。
    pub fn exe_path() -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    /// 写进 Run 键的值：带引号的 exe 路径 + 后台模式参数。
    fn run_value(exe: &std::path::Path) -> String {
        format!("\"{}\" {}", exe.display(), super::HEADLESS_ARG)
    }

    /// 是否已开启开机自启（Run 键下存在本程序条目即视为开启）。
    pub fn is_enabled() -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        match hkcu.open_subkey(RUN_PATH) {
            Ok(run) => run.get_value::<String, _>(VALUE_NAME).map(|v| !v.is_empty()).unwrap_or(false),
            Err(_) => false,
        }
    }

    /// 开启开机自启：写入 Run 键（exe 路径 + 后台模式参数）。
    pub fn enable() -> Result<()> {
        let exe = exe_path().ok_or_else(|| anyhow::anyhow!("无法获取当前 exe 路径"))?;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (run, _) = hkcu.create_subkey(RUN_PATH)?;
        run.set_value(VALUE_NAME, &run_value(&exe))?;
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

    /// 更名迁移：旧值名指向我们的 exe 时，写成新值名并删掉旧值。
    ///
    /// 只有值确实指向 `vigorhub.exe` / `health-motion.exe` 才动；别人程序占用了
    /// 同名值一律不碰。新值名已存在时只删旧值，不覆盖用户当前设置。
    fn migrate_legacy_value() -> Result<bool> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let run = match hkcu.open_subkey_with_flags(RUN_PATH, KEY_READ | KEY_SET_VALUE) {
            Ok(k) => k,
            Err(_) => return Ok(false),
        };
        let legacy: String = match run.get_value(LEGACY_VALUE_NAME) {
            Ok(v) => v,
            Err(_) => return Ok(false), // 旧值名不存在 = 已迁移过 / 全新安装
        };
        if !super::is_our_exe(&legacy) {
            return Ok(false);
        }
        let has_new = run
            .get_value::<String, _>(VALUE_NAME)
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        if !has_new {
            let current = exe_path().ok_or_else(|| anyhow::anyhow!("无法获取当前 exe 路径"))?;
            run.set_value(VALUE_NAME, &run_value(&current))?;
        }
        let _ = run.delete_value(LEGACY_VALUE_NAME);
        Ok(true)
    }

    /// 启动时自愈：更名迁移 + 把指向旧位置的 Run 条目重指到当前 exe。
    ///
    /// 返回是否真的改写了注册表。重指需满足：条目存在且非空、值指向我们自己的
    /// exe、且与当前 exe 路径不同。不限目录：除了旧版本化部署目录，debug 开发
    /// 跑一次留下的 `target\debug\vigorhub.exe` 也属于「陈旧条目」，不重指的话
    /// 开机会永远拉起旧构建。
    pub fn refresh_if_stale() -> Result<bool> {
        let migrated = migrate_legacy_value()?;
        let current = exe_path().ok_or_else(|| anyhow::anyhow!("无法获取当前 exe 路径"))?;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let run = match hkcu.open_subkey_with_flags(RUN_PATH, KEY_READ | KEY_SET_VALUE) {
            Ok(k) => k,
            Err(_) => return Ok(migrated), // Run 键不存在 = 没开自启
        };
        let raw: String = match run.get_value(VALUE_NAME) {
            Ok(v) => v,
            Err(_) => return Ok(migrated), // 没开自启，绝不主动创建
        };

        let old = super::value_path(&raw);
        if old.is_empty() {
            return Ok(migrated);
        }
        let normalized = |s: &str| s.replace('/', "\\").to_lowercase();
        let same_exe = normalized(&old) == normalized(&current.to_string_lossy());
        // 路径已对但缺后台参数（老版本的 Run 值）：补上参数，让下次开机起
        // 不再弹出主窗口。
        let has_flag = raw.contains(super::HEADLESS_ARG);
        if same_exe && has_flag {
            return Ok(migrated);
        }
        // 只动指向本程序 exe 的条目，其它程序的同名值一律不碰。
        if !super::is_our_exe(&raw) {
            return Ok(migrated);
        }

        let fresh = run_value(&current);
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
