//! Windows 防火墙放行：按**端口**建入站规则，而不是按 exe 路径。
//!
//! 版本化部署每次都会换目录（`C:\workshop\vigorhub-0.1.13\vigorhub.exe`），
//! 按程序路径的防火墙规则只对那一个 exe 生效，所以每换一版 Windows 都会再弹
//! 一次「是否允许访问」，允许时还会要管理员权限。
//!
//! 这里改成放行固定端口（TCP 首选端口 + 自动顺延范围、UDP 组播端口），
//! 规则与程序路径无关：加一次之后，以后换多少版本都不会再询问。
//! 首次添加需要管理员权限，由用户在「设置 → 防火墙放行」里点一下，
//! 用 `Start-Process -Verb RunAs` 拉起自身带 [`HELPER_FLAG`] 的特权实例，
//! 只跑 netsh 然后退出，不启动界面、不碰数据。

use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 特权子实例的启动参数；main 里最先判断，命中就只加规则然后退出。
pub const HELPER_FLAG: &str = "--install-firewall-rules";

const TCP_RULE: &str = "VigorHub LAN TCP";
const UDP_RULE: &str = "VigorHub LAN UDP";
/// 首选 18765 + `lan::PORT_FALLBACK_COUNT` 个顺延端口，避免端口被占用
/// 自动换端口后又弹一次。
const TCP_PORTS: &str = "18765-18780";
const UDP_PORT: &str = "53317";
/// 查询结果缓存 5 秒：设置页重绘时不至于每次都起两个 netsh 进程。
const CACHE_TTL: Duration = Duration::from_secs(5);

static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// 两条端口规则是否都已存在。非管理员也能查询，失败按「未放行」处理。
pub fn rules_ready() -> bool {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, ready)) = *cache {
        if at.elapsed() < CACHE_TTL {
            return ready;
        }
    }
    let ready = rule_exists(TCP_RULE) && rule_exists(UDP_RULE);
    *cache = Some((Instant::now(), ready));
    ready
}

fn rule_exists(name: &str) -> bool {
    crate::proc::no_window(Command::new("netsh"))
        .args([
            "advfirewall",
            "firewall",
            "show",
            "rule",
            &format!("name={name}"),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 弹一次 UAC，让特权实例去添加端口规则。用户取消时什么都不做。
pub fn request_elevated() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.display().to_string().replace('\'', "''");
    let ps = format!(
        "Start-Process -FilePath '{exe}' -ArgumentList '{HELPER_FLAG}' -Verb RunAs -WindowStyle Hidden"
    );
    crate::proc::no_window(Command::new("powershell"))
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

/// 特权实例的入口：加两条端口规则后退出。
pub fn run_helper() -> i32 {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if rules_ready() {
        return 0;
    }
    let mut ok = true;
    for (name, proto, ports) in [(TCP_RULE, "TCP", TCP_PORTS), (UDP_RULE, "UDP", UDP_PORT)] {
        let status = crate::proc::no_window(Command::new("netsh"))
            .args([
                "advfirewall",
                "firewall",
                "add",
                "rule",
                &format!("name={name}"),
                "dir=in",
                "action=allow",
                &format!("protocol={proto}"),
                &format!("localport={ports}"),
                "profile=any",
                "enable=yes",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !status.map(|s| s.success()).unwrap_or(false) {
            ok = false;
        }
    }
    if ok {
        0
    } else {
        1
    }
}
