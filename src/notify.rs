//! Windows 桌面通知：用系统 toast 弹一条「最近状态」提醒。
//!
//! **为什么不用第三方 crate**：`notify-rust` 之类的库在 Windows 上走 WinRT toast，
//! 而 WinRT toast 要求调用方在系统里注册一个 AppUserModelID；我们这是个
//! 绿色单文件 exe，没有 Start 菜单快捷方式、也没有 MSIX 清单，注册 AUMID 要额外
//! 写注册表，代价大且脆。
//!
//! 这里改用系统自带、且**已注册 AUMID** 的 `Microsoft.Windows.PowerShell`：
//! 用 `powershell.exe -EncodedCommand` 跑一段只做「弹 toast」的脚本，
//! 成功即退出，失败退回到气泡提示（NotifyIcon），再失败就只写日志。
//! 全部走 `-EncodedCommand`（UTF-16LE base64），命令行里不出现明文，
//! 标题正文里的引号 / 尖括号也不会被 shell 解析出问题。
//!
//! 调用方（[`crate::report_push`]）只在后台线程里调 [`show`]，不阻塞主线程。
//!
//! 主程序是 GUI 子系统（没有控制台），所以子进程一律带 `CREATE_NO_WINDOW`
//! 启动——否则 `powershell.exe` 会自己开一个黑框窗口闪一下。

use std::process::Command;

/// toast 失败时的兜底：把这次通知的内容落到日志里。
/// 返回 Err 的原文会进同步日志，用户在界面「同步日志」里能看到。
pub type NotifyResult = Result<(), String>;

/// 弹一条系统通知（不等结果）。内部起后台线程，绝不阻塞调用方。
///
/// 失败时调用 `on_error` 把原因交回调用方（通常是主线程的模型日志）——
/// 本程序没有控制台可打印，告警必须走界面日志才看得见。
pub fn show(title: &str, body: &str, on_error: impl FnOnce(String) + Send + 'static) {
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        if let Err(e) = show_blocking(&title, &body) {
            on_error(format!("桌面通知失败：{e}"));
        }
    });
}

/// 同步弹一条系统通知，返回失败原因（成功返回 Ok）。
pub fn show_blocking(title: &str, body: &str) -> NotifyResult {
    #[cfg(target_os = "windows")]
    {
        let script = build_script(title, body);
        let encoded = utf16le_base64(&script);
        let mut cmd = crate::proc::no_window(Command::new(powershell_path()));
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &encoded,
        ]);
        let out = cmd.output().map_err(|e| format!("调用 PowerShell 失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.success() && stdout.contains("VIGORHUB_NOTIFY_OK") {
            return Ok(());
        }
        Err(format!(
            "toast 未成功（退出码 {:?}）：{}{}",
            out.status.code(),
            stdout,
            if stderr.is_empty() {
                String::new()
            } else {
                format!("；错误：{stderr}")
            }
        ))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (title, body);
        Err("当前系统不是 Windows，没有桌面通知".to_string())
    }
}

/// 优先用系统自带的 Windows PowerShell（路径写死最稳，不依赖 PATH）。
#[cfg(target_os = "windows")]
fn powershell_path() -> String {
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let p = format!("{sys}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    if std::path::Path::new(&p).exists() {
        p
    } else {
        "powershell.exe".to_string()
    }
}

/// 生成那段只干一件事的 PowerShell 脚本。
///
/// 正文通过 base64 传进去（UTF-8），标题正文里的 `&` `<` `>` 在 XML 里必须转义；
/// 这里让脚本自己转义，省得在 Rust 侧再写一遍 XML 转义却漏掉。
#[cfg(target_os = "windows")]
fn build_script(title: &str, body: &str) -> String {
    let t = base64_encode(title.as_bytes());
    let b = base64_encode(body.as_bytes());
    format!(
        r#"
$ErrorActionPreference = 'Stop'
$title = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{t}'))
$body  = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{b}'))
function Esc([string]$s) {{
  if ($null -eq $s) {{ return '' }}
  $s.Replace('&','&amp;').Replace('<','&lt;').Replace('>','&gt;').Replace('"','&quot;').Replace("'","&apos;")
}}
$xml = '<?xml version="1.0" encoding="utf-8"?><toast><visual><binding template="ToastGeneric"><text>' + (Esc $title) + '</text><text>' + (Esc $body) + '</text></binding></visual></toast>'
try {{
  [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime] | Out-Null
  [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom, ContentType=WindowsRuntime] | Out-Null
  $doc = New-Object Windows.Data.Xml.Dom.XmlDocument
  $doc.LoadXml($xml)
  $toast = New-Object Windows.UI.Notifications.ToastNotification $doc
  $notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Microsoft.Windows.PowerShell')
  $notifier.Show($toast)
  Write-Output 'VIGORHUB_NOTIFY_OK'
}} catch {{
  # toast 不可用（极老系统 / 策略禁用）时退回到系统气泡提示
  Add-Type -AssemblyName System.Windows.Forms
  Add-Type -AssemblyName System.Drawing
  $ni = New-Object System.Windows.Forms.NotifyIcon
  $ni.Icon = [System.Drawing.SystemIcons]::Information
  $ni.BalloonTipTitle = $title
  $ni.BalloonTipText = $body
  $ni.Visible = $true
  $ni.ShowBalloonTip(8000)
  Write-Output 'VIGORHUB_NOTIFY_OK'
  Start-Sleep -Seconds 6
  $ni.Dispose()
}}
"#
    )
}

/// 标准 base64（无换行）。
fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// PowerShell 的 `-EncodedCommand` 要求脚本是 **UTF-16LE** 的 base64。
fn utf16le_base64(s: &str) -> String {
    let bytes: Vec<u8> = s
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    base64_encode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn utf16le_base64_encodes_script_as_utf16() {
        // "A" 在 UTF-16LE 下是 41 00，base64 应为 QQA=
        assert_eq!(utf16le_base64("A"), "QQA=");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn script_carries_title_and_body_and_escapes_xml() {
        let s = build_script("标题", "正文 <b>&\"x\"</b>");
        // 标题正文以 base64 形式进脚本，脚本自己转义 XML。
        assert!(s.contains(&base64_encode("标题".as_bytes())));
        assert!(s.contains(&base64_encode("正文 <b>&\"x\"</b>".as_bytes())));
        assert!(s.contains("Esc"));
        assert!(s.contains("VIGORHUB_NOTIFY_OK"));
    }

    /// 真机跑一次 toast（会在桌面上真的弹一条通知）。
    ///
    /// 默认 `#[ignore]`：跑测试时不该莫名其妙弹通知给人看。
    /// 想验证时显式跑：`cargo test real_toast -- --ignored --nocapture`。
    #[test]
    #[ignore]
    fn real_toast_on_this_machine() {
        let r = show_blocking("VigorHub 状态报告", "这是一条通知链路测试：睡眠 6.8 小时/晚 · 训练 4 天 32 组");
        println!("toast 结果：{r:?}");
        assert!(r.is_ok(), "本机应能弹出系统通知：{r:?}");
    }
}
