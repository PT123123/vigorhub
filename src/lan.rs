//! 局域网同步模块（参考 LocalSend 的发现机制 + Quire 的伴随服务器模型）。
//!
//! 设计：桌面端同时扮演两个角色——
//! 1. **伴随服务器（Quire 式 hub）**：常驻监听本地 HTTP 端口，手机端手环 / gymbuddy
//!    应用发现桌面后，把数据快照 `POST /api/health-motion/v1/push` 推过来。
//! 2. **发现 + 拉取客户端（LocalSend 式 P2P）**：通过 UDP 组播 `224.0.0.167:53317`
//!    广播自身、并监听局域网内的手机宣告；用户在界面点「拉取」时，主动向手机暴露的
//!    `GET /api/health-motion/v1/snapshot` 拉取。
//!
//! 事件通过 `async-channel` 回传主线程（GPUI 的 `AsyncApp` 不跨线程），由 `apply_event`
//! 把收到的快照归并进 [`crate::model::AppModel`]。

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use async_channel::Sender;

use crate::model::AppModel;
use crate::sources::gymbuddy::GymbuddyData;
use crate::sources::shouhuan::ShouhuanData;

/// 桌面端默认监听端口（刻意避开 LocalSend 的 53317，避免冲突）。
pub const DEFAULT_HTTP_PORT: u16 = 18765;
/// LocalSend 兼容的组播地址与端口。
pub const MULTICAST_ADDR: &str = "224.0.0.167";
pub const MULTICAST_PORT: u16 = 53317;

/// 设备宣告（UDP 组播载荷）。`device_type` 用于区分桌面 / 手机。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DeviceInfo {
    pub alias: String,
    pub device_type: String, // "desktop" | "phone"
    pub port: u16,
    pub protocol: String, // "http"
    pub fingerprint: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Announce {
    #[serde(flatten)]
    pub info: DeviceInfo,
    pub announce: bool,
}

/// 手机端推送给桌面端的完整快照。两种数据源分别可选。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Snapshot {
    #[serde(default)]
    pub gym: Option<GymbuddyData>,
    #[serde(default)]
    pub band: Option<ShouhuanData>,
}

/// 主线程消费的事件。所有跨线程通信都收敛到这里。
pub enum LanEvent {
    ServerStarted(u16),
    Peer(crate::model::Peer),
    SnapshotReceived {
        snapshot: Snapshot,
        source: String,
    },
    Log(String, String), // (msg, level)
}

// ---- 跨线程事件总线（与系统托盘同构）----
static LAN_TX: Mutex<Option<Sender<LanEvent>>> = Mutex::new(None);
static SERVER_STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

pub fn set_sender(tx: Sender<LanEvent>) {
    *LAN_TX.lock().unwrap() = Some(tx);
}

fn send_event(ev: LanEvent) {
    if let Some(tx) = LAN_TX.lock().unwrap().as_ref() {
        let _ = tx.send_blocking(ev);
    }
}

// ============================ 桌面 HTTP 服务 ============================

/// 启动桌面伴随服务器（幂等：已在运行则忽略）。
pub fn start_server(port: u16) -> anyhow::Result<()> {
    {
        let g = SERVER_STOP.lock().unwrap();
        if let Some(f) = g.as_ref() {
            if !f.load(Ordering::SeqCst) {
                // 已在运行
                return Ok(());
            }
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    *SERVER_STOP.lock().unwrap() = Some(stop.clone());
    thread::spawn(move || run_server(stop, port));
    Ok(())
}

/// 停止桌面伴随服务器。
pub fn stop_server() {
    if let Some(f) = SERVER_STOP.lock().unwrap().as_ref() {
        f.store(true, Ordering::SeqCst);
    }
}

fn run_server(stop: Arc<AtomicBool>, port: u16) {
    let server = match tiny_http::Server::http(format!("0.0.0.0:{port}")) {
        Ok(s) => s,
        Err(e) => {
            send_event(LanEvent::Log(format!("局域网服务启动失败：{e}"), "error".into()));
            return;
        }
    };
    send_event(LanEvent::ServerStarted(port));
    send_event(LanEvent::Log(format!("局域网服务已启动，监听 :{port}"), "ok".into()));

    while !stop.load(Ordering::SeqCst) {
        match server.recv_timeout(Duration::from_millis(1000)) {
            Ok(Some(req)) => handle_request(req, port),
            Ok(None) => {}
            Err(_) => {}
        }
    }
    send_event(LanEvent::Log("局域网服务已停止".into(), "info".into()));
}

fn handle_request(mut req: tiny_http::Request, port: u16) {
    let method = req.method().clone();
    let url = req.url().to_string();
    match (method, url.as_str()) {
        (tiny_http::Method::Get, "/api/health-motion/v1/info") => {
            let body = serde_json::to_string(&our_info("健康运动", port)).unwrap_or_default();
            let _ = req.respond(json_response(body));
        }
        (tiny_http::Method::Post, "/api/health-motion/v1/push") => {
            let mut buf = String::new();
            let _ = req.as_reader().read_to_string(&mut buf);
            match serde_json::from_str::<Snapshot>(&buf) {
                Ok(snap) => {
                    send_event(LanEvent::SnapshotReceived {
                        snapshot: snap,
                        source: "push".into(),
                    });
                    let _ = req.respond(json_response(r#"{"ok":true}"#.into()));
                }
                Err(e) => {
                    send_event(LanEvent::Log(format!("推送数据解析失败：{e}"), "error".into()));
                    let _ = req.respond(json_response_with_status(
                        400,
                        format!(r#"{{"ok":false,"error":"{e}"}}"#),
                    ));
                }
            }
        }
        (tiny_http::Method::Get, "/api/health-motion/v1/snapshot") => {
            // 桌面端不对外提供快照拉取（手机端负责推送）；保留端点便于对称与排错。
            let _ = req.respond(json_response_with_status(
                404,
                r#"{"ok":false,"error":"snapshot not provided by desktop"}"#.into(),
            ));
        }
        _ => {
            let _ = req.respond(json_response(r#"{"app":"health-motion"}"#.into()));
        }
    }
}

fn json_response(body: String) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    response_with_status(200, body)
}

fn json_response_with_status(code: u16, body: String) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    response_with_status(code, body)
}

fn response_with_status(code: u16, body: String) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let header = tiny_http::Header::from_bytes(
        &b"Content-Type"[..],
        &b"application/json; charset=utf-8"[..],
    )
    .unwrap();
    tiny_http::Response::from_string(body)
        .with_status_code(code)
        .with_header(header)
}

// ============================ 发现（UDP 组播） ============================

/// 启动发现线程（可重复调用；线程常驻，进程退出即清理）。
pub fn start_discovery(alias: String, port: u16) {
    thread::spawn(move || run_discovery(alias, port));
}

/// 绑定组播接收端口，并显式开启地址复用。
///
/// Rust std 的 `UdpSocket::bind` 在 Windows 上不设置 `SO_REUSEADDR`：只要本机有
/// LocalSend 之类的程序常驻 53317，就会直接报 WSAEADDRINUSE(10048)，组播接收
/// 整个失效（只剩广播，桌面端永远发现不了手机）。用 socket2 开启复用后可与
/// 同样开启复用的进程共存——LocalSend 自己也是这么做的。
fn bind_multicast_socket() -> std::io::Result<UdpSocket> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    let addr: SocketAddr = format!("0.0.0.0:{MULTICAST_PORT}").parse().unwrap();
    socket.bind(&socket2::SockAddr::from(addr))?;
    // Windows 对组播有独立的路由选择：即使默认路由走 WiFi，组播仍可能从
    // WSL / 虚拟网卡发出（本机实测 224.0.0.167 选中 172.25.144.1，手机在
    // ***REMOVED*** 根本收不到）。把发送出口显式钉到默认路由网卡。
    if let Ok(local) = outbound_local_ip() {
        let _ = socket.set_multicast_if_v4(&local);
    }
    Ok(socket.into())
}

fn run_discovery(alias: String, port: u16) {
    // 优先绑定组播端口 53317（同时收发）；失败则退化为仅发送（仍可广播自身，
    // 但收不到手机的组播宣告——此时依赖手机单播回包，若也收不到就只能手动填 IP 拉取）。
    let (send_sock, recv_sock) = match bind_multicast_socket() {
        Ok(s) => {
            if let Ok(local) = outbound_local_ip() {
                let _ = s.join_multicast_v4(
                    &MULTICAST_ADDR.parse::<Ipv4Addr>().unwrap(),
                    &local,
                );
            }
            match s.try_clone() {
                Ok(c) => (c, Some(s)),
                Err(_) => (s, None),
            }
        }
        Err(e) => {
            send_event(LanEvent::Log(
                format!("无法绑定组播端口 53317（{e}），仅广播自身，无法自动发现手机"),
                "warn".into(),
            ));
            match UdpSocket::bind("0.0.0.0:0") {
                Ok(s) => (s, None),
                Err(_) => return,
            }
        }
    };

    let group: SocketAddr = format!("{MULTICAST_ADDR}:{MULTICAST_PORT}").parse().unwrap();
    loop {
        let announce = Announce {
            info: our_info(&alias, port),
            announce: true,
        };
        if let Ok(body) = serde_json::to_vec(&announce) {
            let _ = send_sock.send_to(&body, group);
        }
        if let Some(sock) = recv_sock.as_ref() {
            sock.set_read_timeout(Some(Duration::from_millis(2000))).ok();
            let mut buf = [0u8; 4096];
            loop {
                match sock.recv_from(&mut buf) {
                    Ok((n, src)) => {
                        if let Ok(text) = std::str::from_utf8(&buf[..n]) {
                            if let Ok(a) = serde_json::from_str::<Announce>(text) {
                                // 忽略自身与其它桌面
                                if a.info.device_type == "desktop"
                                    || a.info.fingerprint == our_fingerprint()
                                {
                                    continue;
                                }
                                let peer = crate::model::Peer {
                                    alias: a.info.alias.clone(),
                                    fingerprint: a.info.fingerprint.clone(),
                                    device_type: a.info.device_type.clone(),
                                    ip: src.ip().to_string(),
                                    port: a.info.port,
                                    last_seen: now_secs(),
                                };
                                send_event(LanEvent::Peer(peer));
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
        } else {
            thread::sleep(Duration::from_millis(2000));
        }
    }
}

/// 用「连 8.8.8.8」的技巧拿到本机出站 IPv4，作为组播加入的接口地址。
fn outbound_local_ip() -> std::io::Result<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.connect("8.8.8.8:80")?;
    match s.local_addr()? {
        SocketAddr::V4(a) => Ok(*a.ip()),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::Other,
            "no ipv4 address",
        )),
    }
}

// ============================ 拉取客户端 ============================

/// 向某个手机端 `GET /api/health-motion/v1/snapshot` 拉取并合并（后台线程，结果经事件回传）。
pub fn request_pull(ip: String, port: u16) {
    thread::spawn(move || {
        let url = format!("http://{ip}:{port}/api/health-motion/v1/snapshot");
        match ureq::get(&url).timeout(Duration::from_secs(5)).call() {
            Ok(resp) => match resp.into_string() {
                Ok(body) => match serde_json::from_str::<Snapshot>(&body) {
                    Ok(snap) => send_event(LanEvent::SnapshotReceived {
                        snapshot: snap,
                        source: format!("pull:{ip}"),
                    }),
                    Err(e) => send_event(LanEvent::Log(
                        format!("拉取快照解析失败：{e}"),
                        "error".into(),
                    )),
                },
                Err(e) => send_event(LanEvent::Log(
                    format!("读取响应失败：{e}"),
                    "error".into(),
                )),
            },
            Err(e) => send_event(LanEvent::Log(
                format!("拉取 {ip}:{port} 失败：{e}"),
                "error".into(),
            )),
        }
    });
}

// ============================ 协议辅助 ============================

fn our_info(alias: &str, port: u16) -> DeviceInfo {
    DeviceInfo {
        alias: alias.to_string(),
        device_type: "desktop".into(),
        port,
        protocol: "http".into(),
        fingerprint: our_fingerprint(),
    }
}

/// 进程内稳定指纹（每次启动随机生成即可，仅用于发现去重 / 自识别）。
/// 本机指纹：进程内、跨重启都稳定。
///
/// 早期实现用 `SystemTime::now().as_nanos()`，导致每次 `/info` 响应和每条组播宣告
/// 都是不同的值——手机端会不断把同一台电脑当成新设备重复添加，桌面端也永远
/// 认不出「这是自己发的宣告」。这里改成按主机名 + 用户名派生（FNV-1a 64），
/// 同一台电脑同一个用户始终得到同一个指纹。
fn our_fingerprint() -> String {
    static FP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FP.get_or_init(|| {
        let seed = format!(
            "health-motion|{}|{}",
            std::env::var("COMPUTERNAME").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default(),
        );
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in seed.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        format!("{h:032x}")
    })
    .clone()
}

fn now_secs() -> i64 {
    use std::time::SystemTime;
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ============================ 主线程归并 ============================

/// 把一条 LAN 事件归并进模型（在主线程调用）。
pub fn apply_event(model: &mut AppModel, ev: LanEvent) {
    match ev {
        LanEvent::ServerStarted(p) => {
            model.lan_enabled = true;
            model.lan_port = p;
            model.log("ok", format!("局域网服务已启动 :{p}"));
        }
        LanEvent::Peer(peer) => upsert_peer(model, peer),
        LanEvent::SnapshotReceived { snapshot, source } => {
            merge_snapshot(model, &snapshot);
            model.log("ok", format!("已合并来自 {source} 的数据"));
        }
        LanEvent::Log(msg, level) => model.log(&level, msg),
    }
}

fn upsert_peer(model: &mut AppModel, peer: crate::model::Peer) {
    if let Some(p) = model
        .peers
        .iter_mut()
        .find(|p| p.fingerprint == peer.fingerprint)
    {
        p.last_seen = peer.last_seen;
        p.ip = peer.ip;
        p.port = peer.port;
        p.alias = peer.alias;
        p.device_type = peer.device_type;
    } else {
        model.peers.push(peer);
    }
}

fn merge_snapshot(model: &mut AppModel, snap: &Snapshot) {
    if let Some(g) = &snap.gym {
        model.merge_gymbuddy(
            g.records.clone(),
            g.notes.clone(),
            g.hiit_sessions.clone(),
            g.stair_sessions.clone(),
        );
    }
    if let Some(b) = &snap.band {
        model.merge_shouhuan(
            b.sleeps.clone(),
            b.hr_samples.clone(),
            b.measures.clone(),
            b.device_name.clone(),
            b.device_mac.clone(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HrSample, Measure, SleepNight};

    #[test]
    fn snapshot_roundtrip() {
        let snap = Snapshot {
            gym: Some(GymbuddyData {
                records: vec![crate::model::GymRecord {
                    id: "r1".into(),
                    date: "2024-01-01".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            band: Some(ShouhuanData {
                sleeps: vec![SleepNight {
                    epoch_day: 1,
                    total_minutes: 480,
                    ..Default::default()
                }],
                hr_samples: vec![HrSample {
                    at_millis: 1,
                    bpm: 70,
                }],
                measures: vec![Measure {
                    bpm: 80,
                    finished_at_millis: 1,
                    duration_sec: 30,
                    source: Some("phone_ppg".into()),
                    quality: Some(88),
                }],
                device_name: Some("Mi Band".into()),
                device_mac: Some("AA:BB".into()),
            }),
        };
        let json = serde_json::to_string(&snap).unwrap();
        let back: Snapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back.gym.unwrap().records.len(), 1);
        let band = back.band.unwrap();
        assert_eq!(band.sleeps.len(), 1);
        assert_eq!(band.hr_samples.len(), 1);
        assert_eq!(band.measures.len(), 1);
        assert_eq!(band.device_name.as_deref(), Some("Mi Band"));
        // 来源与信号质量必须能穿过 LAN 快照的 JSON 往返
        assert_eq!(band.measures[0].source_id(), "phone_ppg");
        assert_eq!(band.measures[0].source_label(), "手机闪光灯");
        assert_eq!(band.measures[0].quality, Some(88));
    }

    #[test]
    fn snapshot_accepts_legacy_measures_without_source() {
        // 旧版手机端推来的 measures 没有 source / quality：Option + serde(default)
        // 必须让它照常解析，而不是整段 400 失败、把这一批历史全丢掉
        let raw = r#"{"band":{"sleeps":[],"hr_samples":[],"measures":[{"bpm":72,"finished_at_millis":1,"duration_sec":20}]}}"#;
        let snap: Snapshot = serde_json::from_str(raw).unwrap();
        let band = snap.band.unwrap();
        assert_eq!(band.measures.len(), 1);
        assert_eq!(band.measures[0].source_id(), "band");
        assert_eq!(band.measures[0].quality, None);
    }

    #[test]
    fn announce_parse_ignores_self_type() {
        let a = Announce {
            info: DeviceInfo {
                alias: "phone".into(),
                device_type: "phone".into(),
                port: 9,
                protocol: "http".into(),
                fingerprint: "abc".into(),
            },
            announce: true,
        };
        let json = serde_json::to_string(&a).unwrap();
        let back: Announce = serde_json::from_str(&json).unwrap();
        assert_eq!(back.info.device_type, "phone");
        assert!(back.info.device_type != "desktop");
    }
}
