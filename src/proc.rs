//! 子进程启动的统一规矩：**不要在桌面上弹出控制台窗口**。
//!
//! 主程序是 GUI 子系统（见 `main.rs` 的 `#![windows_subsystem]`），自己没有控制台。
//! Windows 上从这种进程启动**控制台程序**（`netsh` / `powershell` / `adb`）时，
//! 系统会给子进程**新分配一个控制台**——桌面上就会闪出一个黑框 cmd 窗口。
//! 尤其 `adb` 每轮同步都要跑好几次，闪得最凶。
//!
//! 统一给子进程加 `CREATE_NO_WINDOW`：它不分配控制台窗口，但**不影响管道与重定向**，
//! stdout / stderr 照样能管道读回来（`Command::output()` 用的就是管道）。
//!
//! 只影响「有没有窗口」，不影响行为，所以统一套在 [`no_window`] 里，
//! 免得每个调用点各写一遍 `creation_flags` 而漏掉一个。

use std::process::Command;

/// Windows 的 `CREATE_NO_WINDOW`（0x08000000）：子进程不分配控制台窗口。
///
/// 与 `CREATE_NEW_CONSOLE` 互斥；这里从不和后者同时出现。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 启动子进程命令时套上「不开控制台窗口」的规矩。
///
/// ```ignore
/// let out = crate::proc::no_window(Command::new("netsh"))
///     .args(["advfirewall", "show", "all"])
///     .output()?;
/// ```
pub fn no_window(cmd: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = cmd;
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 子进程仍然能正常跑、stdout 仍然能读回来——加标志只关窗口，不改行为。
    #[test]
    fn no_window_keeps_output_readable() {
        let mut cmd = if cfg!(windows) {
            no_window(Command::new("cmd"))
        } else {
            no_window(Command::new("sh"))
        };
        if cfg!(windows) {
            cmd.args(["/C", "echo", "vigorhub-probe"]);
        } else {
            cmd.args(["-c", "echo vigorhub-probe"]);
        }
        let out = cmd.output().expect("子进程应能启动");
        assert!(out.status.success(), "子进程退出码应成功");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("vigorhub-probe"),
            "stdout 应照常读回，实际：{stdout:?}"
        );
    }
}
