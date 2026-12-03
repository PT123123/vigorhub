//! ADB（仅 WiFi 无线）传输层。
//!
//! 手机需已开启「无线调试」并 `adb tcpip 5555`（首次仍需 USB 一次）。
//! 本机通过 `adb connect <ip>:5555` 连上后，用 `run-as <pkg> cat <path>`
//! 把两个 App 的私有数据文件取回（无需 root）。

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, Context, Result};

const DEFAULT_PORT: &str = "5555";

/// 设备内部数据根目录模板：`/data/data/<pkg>/...`
pub fn app_data_path(pkg: &str, rel: &str) -> String {
    format!("/data/data/{pkg}/{rel}")
}

pub struct Adb {
    pub exe: PathBuf,
}

impl Adb {
    /// 在常见位置 + PATH 里查找 adb 可执行文件。
    pub fn locate() -> Result<PathBuf> {
        // 1. PATH（Windows 上 PATH 用分号分隔）
        if let Some(p) = find_in_path("adb.exe").or_else(|| find_in_path("adb")) {
            return Ok(p);
        }
        // 2. 常见 Android SDK 路径（不写死用户名，改用当前用户的环境变量推断）
        let mut candidates: Vec<String> = Vec::new();
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(
                Path::new(&local)
                    .join("Android")
                    .join("Sdk")
                    .join("platform-tools")
                    .join("adb.exe")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        candidates.extend_from_slice(&[
            r"C:\Android\Sdk\platform-tools\adb.exe".to_string(),
            r"C:\Program Files\Android\Sdk\platform-tools\adb.exe".to_string(),
            r"C:\Program Files (x86)\Android\Sdk\platform-tools\adb.exe".to_string(),
        ]);
        for c in &candidates {
            if Path::new(c).is_file() {
                return Ok(PathBuf::from(c));
            }
        }
        Err(anyhow!(
            "找不到 adb.exe。请确认已安装 Android Platform-Tools，\n\
             或把其所在目录（如 ...\\platform-tools）加入系统 PATH。"
        ))
    }

    pub fn new() -> Result<Self> {
        Ok(Adb {
            exe: Self::locate()?,
        })
    }

    /// 设备序列号：若 ip 没带端口则补上 5555。
    fn serial(ip: &str) -> String {
        let ip = ip.trim();
        if ip.is_empty() {
            return ip.to_string();
        }
        if ip.contains(':') {
            ip.to_string()
        } else {
            format!("{ip}:{DEFAULT_PORT}")
        }
    }

    /// 通过 WiFi 连接手机，返回设备序列号。
    pub fn connect(&self, ip: &str) -> Result<String> {
        let serial = Self::serial(ip);
        if serial.is_empty() {
            return Err(anyhow!("手机 IP 为空"));
        }
        let out = crate::proc::no_window(Command::new(&self.exe))
            .args(["connect", &serial])
            .output()
            .context("无法执行 adb connect（是否未安装 adb？）")?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            return Err(anyhow!("adb connect {serial} 失败：{stdout}{stderr}"));
        }
        Ok(serial)
    }

    /// 查询设备状态：device / offline / unknown。
    pub fn state(&self, serial: &str) -> Result<String> {
        let out = crate::proc::no_window(Command::new(&self.exe))
            .args(["-s", serial, "get-state"])
            .output()
            .context("无法执行 adb get-state")?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let e = String::from_utf8_lossy(&out.stderr);
        if s.is_empty() && !e.is_empty() {
            return Err(anyhow!("adb get-state 失败：{e}"));
        }
        Ok(s)
    }

    /// 通过 `run-as <pkg> cat <path>` 取回文件内容（调试版应用可读自身私有数据）。
    /// 失败则尝试直接 `cat`（已 root 的设备）。
    pub fn pull_file(&self, serial: &str, pkg: &str, device_path: &str) -> Result<Vec<u8>> {
        // 尝试 1：run-as（最常见，无需 root）
        let out = crate::proc::no_window(Command::new(&self.exe))
            .args([
                "-s",
                serial,
                "exec-out",
                "run-as",
                pkg,
                "cat",
                device_path,
            ])
            .output()
            .context("无法执行 adb exec-out run-as")?;
        if out.status.success() && !out.stdout.is_empty() {
            return Ok(out.stdout);
        }
        // 尝试 2：直接 cat（root 设备 / 已授权）
        let out2 = crate::proc::no_window(Command::new(&self.exe))
            .args(["-s", serial, "exec-out", "cat", device_path])
            .output()
            .context("无法执行 adb exec-out cat")?;
        if out2.status.success() && !out2.stdout.is_empty() {
            return Ok(out2.stdout);
        }
        let e1 = String::from_utf8_lossy(&out.stderr);
        let e2 = String::from_utf8_lossy(&out2.stderr);
        Err(anyhow!(
            "拉取 {device_path}（包名 {pkg}）失败。可能是应用不是调试版、未连接，或路径不存在。\n\
             错误详情：{e1}{e2}"
        ))
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    for dir in path.split(';') {
        if dir.is_empty() {
            continue;
        }
        let p = Path::new(dir).join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}
