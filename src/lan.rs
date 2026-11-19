//! 局域网同步模块（参考 LocalSend 的发现机制 + Quire 的伴随服务器模型）。
//!
//! 设计：桌面端同时扮演两个角色——
//! 1. **伴随服务器（Quire 式 hub）**：常驻监听本地 HTTP 端口，手机端手环 / gymbuddy
//! **协议常量与品牌名无关**：下文的 `/api/health-motion/v1/*` URL、
//! `{"app":"health-motion"}` 和 `health-motion|` 指纹命名空间由手机端与 aw-qtui
//! 同样硬编码，是跨端契约。项目更名为 VigorHub 后刻意保持原值 —— 改 URL 会立刻
//! 断掉局域网同步，改指纹前缀会让历史数据被当成新数据重复合并。
//!
//!    应用发现桌面后，把数据快照 `POST /api/health-motion/v1/push` 推过来。
//! 2. **发现 + 拉取客户端（LocalSend 式 P2P）**：通过 UDP 组播 `224.0.0.167:53317`
//!    广播自身、并监听局域网内的手机宣告；用户在界面点「拉取」时，主动向手机暴露的
//!    `GET /api/health-motion/v1/snapshot` 拉取。
//!
//! 事件通过 `async-channel` 回传主线程（GPUI 的 `AsyncApp` 不跨线程），由 `apply_event`
//! 把收到的快照归并进 [`crate::model::AppModel`]。

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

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
/// 首选端口被占用时，最多向后顺延多少个端口再交给系统分配。
///
/// Windows 的动态端口范围可能被改成从 1024 起（本机就是），任何进程都可能把
/// 18765 当成出站连接的本地临时端口占住。程序无法阻止系统这样分配，唯一稳妥的
/// 做法是「换端口 + 把真实端口告诉对端」，而不是要求用户跑脚本去预留端口。
const PORT_FALLBACK_COUNT: u16 = 16;

/// 生成候选监听端口：首选端口起连续一段，跳过 0（0 是「系统分配」的哨兵）。
fn port_candidates(preferred: u16) -> Vec<u16> {
    let base = if preferred == 0 {
        DEFAULT_HTTP_PORT
    } else {
        preferred
    };
    // checked_add：靠近 65535 时不回绕到低端口（1024 以下是特权端口），
    // 候选自然变少，最后仍有「让系统分配」兜底。
    (0..PORT_FALLBACK_COUNT)
        .filter_map(|i| base.checked_add(i))
        .filter(|p| *p != 0)
        .collect()
}

/// 设备宣告（UDP 组播载荷）。`device_type` 区分「数据源」与「另一台 hub」：
/// `phone`（手环保姆）、`aw`（aw-qtui 的 ActivityWatch 伴随服务）都真的提供
/// `/snapshot`，会被发现并自动拉取；`desktop` 是另一台VigorHub hub，见
/// [`peer_from_announce`] 里为什么必须挡掉。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DeviceInfo {
    pub alias: String,
    pub device_type: String, // "desktop" | "phone" | "aw"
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

/// 手机端推送给桌面端的完整快照。三种数据源分别可选。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Snapshot {
    #[serde(default)]
    pub gym: Option<GymbuddyData>,
    #[serde(default)]
    pub band: Option<ShouhuanData>,
    /// ActivityWatch 屏幕使用数据（aw-qtui 推送，见 aw-qtui/src/vigorhubrelay.cpp）。
    /// Option + serde(default)：老版本推的快照没有该字段也能正常解析。
    #[serde(default)]
    pub aw: Option<AwData>,
}

/// aw-qtui 推送的 ActivityWatch 聚合结果。
/// `app_usage` 里每条是某天 × "desktop" 来源 × 某应用的**全量累计**有效秒数
/// （AFK 已裁剪），重复推送同键替换不累加；`cursors` 仅作进度展示，
/// 去重由「全量替换」语义保证，不依赖游标。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AwData {
    #[serde(default)]
    pub app_usage: Vec<crate::model::AppUsage>,
    #[serde(default)]
    pub cursors: Vec<crate::model::AwCursor>,
}

/// 主线程消费的事件。所有跨线程通信都收敛到这里。
pub enum LanEvent {
    /// 服务已真正监听成功，携带**实际**端口（可能与请求的首选端口不同）。
    ServerStarted(u16),
    ServerStopped,
    /// 所有候选端口都绑定失败。`apply_event` 负责把开关状态回退成「未启动」。
    ServerFailed(String),
    Peer(crate::model::Peer),
    SnapshotReceived {
        snapshot: Snapshot,
        source: String,
    },
    Log(String, String), // (msg, level)
}

// ---- 跨线程事件总线（与系统托盘同构）----
static LAN_TX: Mutex<Option<Sender<LanEvent>>> = Mutex::new(None);
/// 当前 HTTP 服务线程的「令牌」。每次 start 换一个新的，旧线程发现自己不再是
/// 当前令牌就立即释放端口退出——用于消除「快速停止→启动」时两个线程抢同一端口。
static SERVER_SLOT: Mutex<Option<Arc<ServerSlot>>> = Mutex::new(None);
/// HTTP 服务**实际**监听的端口，0 表示没在监听。
/// 组播宣告、`/info` 响应、UI 显示都读它，保证自动顺延后协议里给的是能连上的端口。
static ACTIVE_PORT: AtomicU16 = AtomicU16::new(0);
/// 发现线程的停止标志（程序退出时置位）。自动同步线程也用它退出。
static DISCOVERY_STOP: AtomicBool = AtomicBool::new(false);
/// 已发现设备的镜像。后台自动同步线程不能读 GPUI 主线程的 `Entity<AppModel>`，
/// 所以每条 Peer 事件在 `upsert_peer` 里同步写一份到这里。
static KNOWN_PEERS: Mutex<Vec<crate::model::Peer>> = Mutex::new(Vec::new());
/// 每个设备上次自动拉取的时刻：组播每 2 秒刷新一次，不能每次刷新都拉一遍快照。
static LAST_AUTO_PULL: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
/// 后台自动同步开关（界面可关，默认开）。
static AUTO_SYNC: AtomicBool = AtomicBool::new(true);
/// 设备超过这个秒数没再宣告就视为离线。
const PEER_ONLINE_SECS: i64 = 30;
/// 推状态报告时认为手机「还可能在线」的秒数（比在线判定宽松，见 [`phone_peers`]）。
const PHONE_REACHABLE_SECS: i64 = 300;
/// 同一台设备两次自动拉取的最小间隔。
const AUTO_PULL_INTERVAL_SECS: u64 = 60;

struct ServerSlot {
    stop: AtomicBool,
}

/// 该服务线程是否仍是「最新一次启动」的那个。
fn is_current(slot: &Arc<ServerSlot>) -> bool {
    SERVER_SLOT
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|cur| Arc::ptr_eq(cur, slot))
}

pub fn active_port() -> u16 {
    ACTIVE_PORT.load(Ordering::SeqCst)
}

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
///
/// 端口自适应全部在进程内完成：先试持久化/默认端口，被占用（WSAEADDRINUSE 10048）
/// 就顺延，整段都占满则让系统从空闲端口里挑一个。成功后把**实际端口**写进
/// `ACTIVE_PORT` 并通过事件回写模型，组播宣告和 `/info` 随之更新。
/// 不依赖 netsh、注册表预留端口或任何外部脚本。
pub fn start_server(preferred_port: u16) -> anyhow::Result<()> {
    {
        let g = SERVER_SLOT.lock().unwrap();
        if let Some(cur) = g.as_ref() {
            if !cur.stop.load(Ordering::SeqCst) && active_port() != 0 {
                // 已在运行
                return Ok(());
            }
        }
    }
    let slot = Arc::new(ServerSlot {
        stop: AtomicBool::new(false),
    });
    *SERVER_SLOT.lock().unwrap() = Some(slot.clone());
    thread::spawn(move || run_server(slot, preferred_port));
    Ok(())
}

/// 停止桌面伴随服务器，并释放端口记录。
pub fn stop_server() {
    if let Some(cur) = SERVER_SLOT.lock().unwrap().as_ref() {
        cur.stop.store(true, Ordering::SeqCst);
    }
    ACTIVE_PORT.store(0, Ordering::SeqCst);
    send_event(LanEvent::ServerStopped);
}

/// 程序退出时调用：同时停 HTTP 服务与组播发现线程，避免线程/端口残留。
pub fn shutdown() {
    DISCOVERY_STOP.store(true, Ordering::SeqCst);
    if let Some(cur) = SERVER_SLOT.lock().unwrap().as_ref() {
        cur.stop.store(true, Ordering::SeqCst);
    }
    ACTIVE_PORT.store(0, Ordering::SeqCst);
    // 清掉令牌：即使服务线程还没走到退出分支，也不再对外宣告任何端口。
    let _ = SERVER_SLOT.lock().unwrap().take();
}

/// 按候选端口依次尝试绑定，返回 (server, 实际端口, 是否发生了顺延, 首个错误)。
fn bind_http_server(preferred: u16) -> Result<(tiny_http::Server, u16, bool), String> {
    let mut first_error = String::new();
    let mut attempted = 0u16;
    for (i, p) in port_candidates(preferred).into_iter().enumerate() {
        attempted += 1;
        match tiny_http::Server::http(format!("0.0.0.0:{p}")) {
            Ok(s) => {
                let actual = s
                    .server_addr()
                    .to_ip()
                    .map(|a| a.port())
                    .unwrap_or(p);
                return Ok((s, actual, i != 0));
            }
            Err(e) => {
                if first_error.is_empty() {
                    first_error = e.to_string();
                }
            }
        }
    }
    // 整段都被占满：交给系统从空闲端口里选。系统分配的端口同样会随宣告发给手机。
    match tiny_http::Server::http("0.0.0.0:0") {
        Ok(s) => match s.server_addr().to_ip() {
            Some(a) => Ok((s, a.port(), true)),
            None => Err("系统分配的端口无法读取".into()),
        },
        Err(e) => Err(format!(
            "候选端口 {attempted} 个均被占用（首个错误：{first_error}），系统分配端口也失败：{e}"
        )),
    }
}

fn run_server(slot: Arc<ServerSlot>, preferred_port: u16) {
    let (server, port, switched) = match bind_http_server(preferred_port) {
        Ok(v) => v,
        Err(msg) => {
            if is_current(&slot) {
                ACTIVE_PORT.store(0, Ordering::SeqCst);
                send_event(LanEvent::ServerFailed(msg));
            }
            return;
        }
    };
    // 绑定期间用户可能又点了一次「停止 / 启动」：不是当前令牌就立刻 drop server 释放端口。
    if !is_current(&slot) {
        return;
    }
    ACTIVE_PORT.store(port, Ordering::SeqCst);
    if switched {
        send_event(LanEvent::Log(
            format!("首选端口 :{preferred_port} 被占用，已自动改用 :{port}（组播宣告会同步更新）"),
            "warn".into(),
        ));
    }
    send_event(LanEvent::ServerStarted(port));
    send_event(LanEvent::Log(format!("局域网服务已启动，监听 :{port}"), "ok".into()));

    while !slot.stop.load(Ordering::SeqCst) && is_current(&slot) {
        match server.recv_timeout(Duration::from_millis(250)) {
            Ok(Some(req)) => handle_request(req),
            Ok(None) => {}
            Err(_) => {}
        }
    }
    // 只有仍是当前令牌时才清端口，别把新线程刚写进去的端口抹掉。
    if is_current(&slot) {
        ACTIVE_PORT.store(0, Ordering::SeqCst);
    }
    send_event(LanEvent::Log("局域网服务已停止".into(), "info".into()));
}

/// 推送来源标签必须带对端 IP：本机 aw-qtui relay 也从 127.0.0.1 推同一个端点，
/// 只写 "push" 时日志里两者无法区分，排查「到底哪台设备上传了」只能靠猜。
fn push_source(remote: Option<&SocketAddr>) -> String {
    match remote {
        Some(addr) => format!("push:{}", addr.ip()),
        None => "push".into(),
    }
}

fn handle_request(mut req: tiny_http::Request) {
    let method = req.method().clone();
    let url = req.url().to_string();
    match (method, url.as_str()) {
        (tiny_http::Method::Get, "/api/health-motion/v1/info") => {
            let body = serde_json::to_string(&our_info("VigorHub", active_port())).unwrap_or_default();
            let _ = req.respond(json_response(body));
        }
        (tiny_http::Method::Post, "/api/health-motion/v1/push") => {
            let source = push_source(req.remote_addr());
            let mut buf = String::new();
            let _ = req.as_reader().read_to_string(&mut buf);
            match serde_json::from_str::<Snapshot>(&buf) {
                Ok(snap) => {
                    send_event(LanEvent::SnapshotReceived {
                        snapshot: snap,
                        source,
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
        (tiny_http::Method::Get, "/api/health-motion/v1/report") => {
            // 最近一份状态报告：手机端在错过推送时可以主动来取。
            // 路径与协议前缀跟 /info /snapshot /push 同一套，是跨端契约。
            match crate::report::last_report() {
                Some(r) => {
                    let body = serde_json::to_string(&r).unwrap_or_default();
                    let _ = req.respond(json_response(body));
                }
                None => {
                    let _ = req.respond(json_response_with_status(
                        404,
                        r#"{"ok":false,"error":"no report yet"}"#.into(),
                    ));
                }
            }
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

/// 启动发现线程（可重复调用；`shutdown()` 会置停止标志）。
///
/// 不接收端口参数：宣告里用的始终是 `ACTIVE_PORT`，也就是 HTTP 服务真正监听的端口。
/// 早期版本把固定的 `DEFAULT_HTTP_PORT` 传进来，端口一旦自动顺延，宣告仍然广播旧端口，
/// 手机端会连到别的服务上去。服务未启动时只接收、不宣告（宣告一个没人听的端口没意义）。
pub fn start_discovery(alias: String) {
    DISCOVERY_STOP.store(false, Ordering::SeqCst);
    thread::spawn(move || run_discovery(alias));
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

fn run_discovery(alias: String) {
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
    while !DISCOVERY_STOP.load(Ordering::SeqCst) {
        // 只广播「当前真正在监听」的端口；服务没启动时不宣告，避免手机推给空端口。
        let port = active_port();
        if port != 0 {
            let announce = Announce {
                info: our_info(&alias, port),
                announce: true,
            };
            if let Ok(body) = serde_json::to_vec(&announce) {
                let _ = send_sock.send_to(&body, group);
            }
        }
        if let Some(sock) = recv_sock.as_ref() {
            sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
            let mut buf = [0u8; 4096];
            // 每轮收满 2 秒再重新宣告（保持原有节奏）；短超时 + 时间截止是为了
            // 让 shutdown() 最多等 500ms 就能让线程退出，而不是卡在 2 秒长超时里。
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline
                && !DISCOVERY_STOP.load(Ordering::SeqCst)
            {
                match sock.recv_from(&mut buf) {
                    Ok((n, src)) => {
                        if let Ok(text) = std::str::from_utf8(&buf[..n]) {
                            if let Some(peer) = peer_from_announce(text, &src.ip().to_string()) {
                                send_event(LanEvent::Peer(peer));
                            }
                        }
                    }
                    // 读超时：不跳出，继续等到 deadline，维持 2 秒一轮的宣告节奏。
                    Err(_) => {}
                }
            }
        } else {
            // 没绑上 53317 时同样用短睡切片，保证 shutdown() 能及时结束线程。
            for _ in 0..4 {
                if DISCOVERY_STOP.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

/// 从一条组播宣告解出「可拉取的对端」；`None` = 这条宣告应当忽略。
///
/// 只挡两类，其余一律当成数据源收下：
///  - `device_type == "desktop"`：另一台VigorHub hub。它的 `/snapshot` 明确回
///    `{"ok":false,"error":"snapshot not provided by desktop"}`（见 [`handle_request`]），
///    互拉只会每 60 秒刷一条失败日志，所以在发现阶段就挡掉。
///  - 指纹等于自己：本机宣告经组播环回又被自己收到。
///
/// `aw`（aw-qtui）不在排除之列——它和手机一样真的提供 `/snapshot`。注意它常常
/// 就跑在**本机**：那时源 IP 也是 127.0.0.1，唯一能把它和 hub 自己分开的是指纹，
/// 所以两边的指纹派生命名空间必须不同（hub 用 `health-motion|`，aw-qtui 用
/// `aw-qtui|`）。这条契约由 `aw_fingerprint_namespace_differs_from_hub` 钉住。
fn peer_from_announce(text: &str, src_ip: &str) -> Option<crate::model::Peer> {
    let a: Announce = serde_json::from_str(text).ok()?;
    if a.info.device_type == "desktop" || a.info.fingerprint == our_fingerprint() {
        return None;
    }
    Some(crate::model::Peer {
        alias: a.info.alias,
        fingerprint: a.info.fingerprint,
        device_type: a.info.device_type,
        ip: src_ip.to_string(),
        port: a.info.port,
        last_seen: now_secs(),
    })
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
        pull_once(&ip, port, false);
    });
}

/// 对当前**所有在线设备**拉取一次（顶栏「立即同步」与托盘菜单共用）。
/// 返回本次发起的目标列表；空表示还没发现设备，UI 只需提示「正在自动搜索」。
pub fn request_pull_all() -> Vec<(String, u16)> {
    let peers = online_peers();
    for (ip, port) in &peers {
        let (ip, port) = (ip.clone(), *port);
        thread::spawn(move || pull_once(&ip, port, false));
    }
    peers
}

/// 真正的一次 HTTP 拉取。`quiet = true` 时失败不写日志：后台自动同步会周期性
/// 探测，手机没开 LAN 服务时不能把日志刷屏；成功都通过 SnapshotReceived 归并。
fn pull_once(ip: &str, port: u16, quiet: bool) -> bool {
    let url = format!("http://{ip}:{port}/api/health-motion/v1/snapshot");
    let result = ureq::get(&url)
        .timeout(Duration::from_secs(5))
        .call()
        .map_err(|e| e.to_string())
        .and_then(|resp| resp.into_string().map_err(|e| e.to_string()))
        .and_then(|body| serde_json::from_str::<Snapshot>(&body).map_err(|e| e.to_string()));
    match result {
        Ok(snap) => {
            send_event(LanEvent::SnapshotReceived {
                snapshot: snap,
                source: format!("pull:{ip}"),
            });
            true
        }
        Err(e) => {
            if !quiet {
                send_event(LanEvent::Log(
                    format!("拉取 {ip}:{port} 失败：{e}"),
                    "error".into(),
                ));
            }
            false
        }
    }
}

/// 最近 [`PEER_ONLINE_SECS`] 秒内宣告过、且地址有效的设备。
pub fn online_peers() -> Vec<(String, u16)> {
    let now = now_secs();
    KNOWN_PEERS
        .lock()
        .unwrap()
        .iter()
        .filter(|p| now - p.last_seen <= PEER_ONLINE_SECS)
        .filter(|p| p.port != 0 && !p.ip.is_empty())
        .map(|p| (p.ip.clone(), p.port))
        .collect()
}

/// 推状态报告时的目标：最近 [`PHONE_REACHABLE_SECS`] 秒内宣告过的手机。
///
/// 比自动拉快照的 30 秒宽松：报告是低频事件，手机可能刚被系统冻结导致组播
/// 宣告断了，但伴随服务本身还活着，先按旧地址试一次；投不到就下轮再试。
pub fn phone_peers() -> Vec<crate::model::Peer> {
    let now = now_secs();
    KNOWN_PEERS
        .lock()
        .unwrap()
        .iter()
        .filter(|p| p.device_type == "phone")
        .filter(|p| now - p.last_seen <= PHONE_REACHABLE_SECS)
        .filter(|p| p.port != 0 && !p.ip.is_empty())
        .cloned()
        .collect()
}

/// 距上次拉取是否已满一个间隔。抽成纯函数便于单测。
fn pull_is_due(last: &[(String, Instant)], fingerprint: &str) -> bool {
    last.iter()
        .find(|(fp, _)| fp == fingerprint)
        .map(|(_, at)| at.elapsed().as_secs() >= AUTO_PULL_INTERVAL_SECS)
        .unwrap_or(true)
}

fn touch_pull(last: &mut Vec<(String, Instant)>, fingerprint: &str) {
    if let Some((_, at)) = last.iter_mut().find(|(fp, _)| fp == fingerprint) {
        *at = Instant::now();
    } else {
        last.push((fingerprint.to_string(), Instant::now()));
    }
}

pub fn auto_sync() -> bool {
    AUTO_SYNC.load(Ordering::SeqCst)
}

pub fn set_auto_sync(on: bool) {
    AUTO_SYNC.store(on, Ordering::SeqCst);
}

/// 后台自动同步：手机组播一上线就自动定期拉快照。
///
/// 这是「不用填 IP」的关键一环——发现是 UDP 组播自动完成的，这里把「发现」直接
/// 接到「拉数据」，用户既不用手填地址，也不用记得点同步按钮。失败静默、每设备
/// 限频，手机没开 LAN 服务时不会刷屏也不会打爆网络。
pub fn start_auto_sync() {
    thread::spawn(|| {
        while !DISCOVERY_STOP.load(Ordering::SeqCst) {
            if auto_sync() {
                let now = now_secs();
                // 用显式循环而不是 filter+map 的迭代器链：前者要在闭包里同时
                // 读、写 LAST_AUTO_PULL，借用检查器不允许。
                let mut due: Vec<(String, u16)> = Vec::new();
                {
                    let peers = KNOWN_PEERS.lock().unwrap();
                    let mut last = LAST_AUTO_PULL.lock().unwrap();
                    for p in peers.iter() {
                        if now - p.last_seen > PEER_ONLINE_SECS
                            || p.port == 0
                            || p.ip.is_empty()
                            || !pull_is_due(&last, &p.fingerprint)
                        {
                            continue;
                        }
                        touch_pull(&mut last, &p.fingerprint);
                        due.push((p.ip.clone(), p.port));
                    }
                }
                for (ip, port) in due {
                    pull_once(&ip, port, true);
                }
            }
            // 3 秒一轮，用短睡切片保证 shutdown() 能及时让线程退出。
            for _ in 0..6 {
                if DISCOVERY_STOP.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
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
            // 落盘实际端口：下次启动就以它为首选，避免每次都从被占用的默认端口重试一遍。
            model.lan_port = p;
            model.log("ok", format!("局域网服务已启动 :{p}"));
        }
        LanEvent::ServerStopped => {
            model.lan_enabled = false;
        }
        LanEvent::ServerFailed(msg) => {
            model.lan_enabled = false;
            model.log("error", format!("局域网服务启动失败：{msg}"));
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
    // 同步给后台自动同步线程（它读不到 GPUI 主线程的 Entity<AppModel>）。
    {
        let mut known = KNOWN_PEERS.lock().unwrap();
        if let Some(k) = known
            .iter_mut()
            .find(|k| k.fingerprint == peer.fingerprint)
        {
            *k = peer.clone();
        } else {
            known.push(peer.clone());
        }
    }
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
    if let Some(aw) = &snap.aw {
        // 全量替换合并：重复推送同键不累加（幂等），游标仅作进度记录。
        model.merge_usage_full(aw.app_usage.clone());
        model.merge_usage(vec![], aw.cursors.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HrSample, Measure, SleepNight};

    /// `LAN_TX` 是进程级全局。真起 HTTP 服务、要收事件的两个测试必须串行：
    /// 并行时后一个 set_sender 会把前一个的通道换掉，前一个 try_recv 拿到 Closed。
    static SENDER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn snapshot_roundtrip() {
        let snap = Snapshot {
            aw: None,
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
    fn aw_snapshot_roundtrip_and_legacy_parse() {
        let snap = Snapshot {
            aw: Some(AwData {
                app_usage: vec![crate::model::AppUsage {
                    day: 20764,
                    source: "desktop".into(),
                    app: "msedge".into(),
                    active_sec: 3600,
                }],
                cursors: vec![crate::model::AwCursor {
                    bucket: "desktop|aw-watcher-window_PC".into(),
                    last_id: 42,
                }],
            }),
            ..Default::default()
        };
        let json = serde_json::to_string(&snap).unwrap();
        // 字段名必须严格 snake_case，aw-qtui 端按这个名字拼 JSON
        assert!(json.contains(r#""app_usage""#));
        assert!(json.contains(r#""active_sec""#));
        assert!(json.contains(r#""last_id""#));
        let back: Snapshot = serde_json::from_str(&json).unwrap();
        let aw = back.aw.unwrap();
        assert_eq!(aw.app_usage[0].app, "msedge");
        assert_eq!(aw.app_usage[0].active_sec, 3600);
        assert_eq!(aw.cursors[0].last_id, 42);
        // 老版本快照没有 aw 字段：serde(default) 必须让它解析为 None
        let legacy: Snapshot =
            serde_json::from_str(r#"{"gym":null,"band":null}"#).unwrap();
        assert!(legacy.aw.is_none());
    }

    #[test]
    fn aw_push_merge_is_idempotent_and_calibrates() {
        use crate::model::AppUsage;
        let t = crate::model::today_epoch_day();
        let mk = |sec: i64| AwData {
            app_usage: vec![
                AppUsage { day: t, source: "desktop".into(), app: "msedge".into(), active_sec: sec },
                AppUsage { day: t, source: "desktop".into(), app: "ZCode".into(), active_sec: 100 },
            ],
            cursors: vec![crate::model::AwCursor {
                bucket: "desktop|aw-watcher-window_PC".into(),
                last_id: 7,
            }],
        };
        let mut m = AppModel::new();
        // 模拟旧的直连拉取残留：同一天同一应用已有部分聚合
        m.merge_usage(
            vec![AppUsage { day: t, source: "desktop".into(), app: "msedge".into(), active_sec: 55 }],
            vec![],
        );
        merge_snapshot(&mut m, &Snapshot { aw: Some(mk(300)), ..Default::default() });
        assert_eq!(m.usage_seconds_on_day(t), 300 + 100);
        // 重复推送同样的全量：同键替换，总量不翻倍（幂等）
        merge_snapshot(&mut m, &Snapshot { aw: Some(mk(300)), ..Default::default() });
        assert_eq!(m.usage_seconds_on_day(t), 300 + 100);
        // 推送方总量变小（例如 AFK 回溯重算）也能校准回去
        merge_snapshot(&mut m, &Snapshot { aw: Some(mk(280)), ..Default::default() });
        assert_eq!(m.usage_seconds_on_day(t), 280 + 100);
        // 游标被记录且不会倒退
        assert_eq!(m.aw_cursors[0].last_id, 7);
    }

    #[test]
    fn port_candidates_start_at_preferred_and_avoid_zero() {
        let c = port_candidates(DEFAULT_HTTP_PORT);
        assert_eq!(c.len(), PORT_FALLBACK_COUNT as usize);
        assert_eq!(c[0], DEFAULT_HTTP_PORT);
        assert!(c.iter().all(|p| *p != 0));
        assert!(c.windows(2).all(|w| w[1] == w[0] + 1));
        // 0 是「系统分配」哨兵，不能当候选；碰到就回落到默认端口。
        assert_eq!(port_candidates(0)[0], DEFAULT_HTTP_PORT);
    }

    #[test]
    fn port_candidates_near_u16_max_do_not_wrap_to_privileged_ports() {
        let c = port_candidates(65534);
        assert_eq!(c, vec![65534, 65535]);
        assert!(c.iter().all(|p| *p >= 1024));
    }

    #[test]
    fn bind_http_server_skips_an_occupied_port() {
        // 占住一个真实端口，模拟「Edge 把 18765 当临时端口」的场景。
        let blocker = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let occupied = blocker.local_addr().unwrap().port();
        let (server, actual, switched) = bind_http_server(occupied).unwrap();
        assert!(switched, "首选端口被占用时必须发生顺延");
        assert_ne!(actual, occupied, "绝不能把服务绑到已被占用的端口上");
        assert_eq!(server.server_addr().to_ip().unwrap().port(), actual);
        let _ = std::net::TcpStream::connect(("127.0.0.1", actual));
        drop(server);
        drop(blocker);
    }

    #[test]
    fn server_started_event_persists_actual_port() {
        let mut m = AppModel::new();
        let actual = DEFAULT_HTTP_PORT + 3;
        apply_event(&mut m, LanEvent::ServerStarted(actual));
        assert!(m.lan_enabled);
        assert_eq!(m.lan_port, actual, "模型里必须记住实际端口，而不是默认端口");
    }

    #[test]
    fn server_failed_event_rolls_back_switch_state() {
        let mut m = AppModel::new();
        m.lan_enabled = true;
        apply_event(&mut m, LanEvent::ServerFailed("端口全被占用".into()));
        assert!(!m.lan_enabled, "启动失败后开关不能停在「已开启」");
        assert!(m.log.iter().any(|e| e.level == "error"));
    }

    #[test]
    fn shutdown_clears_port_and_stop_flags() {
        ACTIVE_PORT.store(18765, Ordering::SeqCst);
        let slot = Arc::new(ServerSlot {
            stop: AtomicBool::new(false),
        });
        *SERVER_SLOT.lock().unwrap() = Some(slot.clone());
        DISCOVERY_STOP.store(false, Ordering::SeqCst);

        shutdown();

        assert_eq!(active_port(), 0, "退出后不应再对外宣告端口");
        assert!(slot.stop.load(Ordering::SeqCst), "HTTP 线程应收到停止信号");
        assert!(DISCOVERY_STOP.load(Ordering::SeqCst), "发现线程应收到停止信号");
        assert!(SERVER_SLOT.lock().unwrap().is_none(), "应清掉服务令牌");

        // 复位全局状态，避免影响同进程内其它测试。
        DISCOVERY_STOP.store(false, Ordering::SeqCst);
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

    #[test]
    fn auto_sync_toggle_roundtrip() {
        let before = auto_sync();
        set_auto_sync(false);
        assert!(!auto_sync());
        set_auto_sync(true);
        assert!(auto_sync());
        set_auto_sync(before);
    }

    #[test]
    fn discovered_peer_feeds_online_mirror_and_expires() {
        use crate::model::Peer;
        let mk = |last_seen: i64| Peer {
            alias: "测试机".into(),
            fingerprint: "fp-auto-test".into(),
            device_type: "phone".into(),
            ip: "127.0.0.1".into(),
            port: 18766,
            last_seen,
        };
        let mut m = AppModel::new();
        apply_event(&mut m, LanEvent::Peer(mk(now_secs())));
        assert_eq!(m.peers.len(), 1);
        assert!(online_peers()
            .iter()
            .any(|(ip, port)| ip == "127.0.0.1" && *port == 18766));

        // 组播停止超过在线窗口后，后台不再对它自动拉取。
        apply_event(
            &mut m,
            LanEvent::Peer(mk(now_secs() - PEER_ONLINE_SECS - 5)),
        );
        assert!(!online_peers().iter().any(|(ip, _)| ip == "127.0.0.1"));

        KNOWN_PEERS
            .lock()
            .unwrap()
            .retain(|p| p.fingerprint != "fp-auto-test");
    }

    #[test]
    fn auto_pull_is_rate_limited_per_device() {
        let mut last: Vec<(String, Instant)> = Vec::new();
        assert!(pull_is_due(&last, "fp-a"), "新设备应立刻拉一次");
        touch_pull(&mut last, "fp-a");
        assert!(!pull_is_due(&last, "fp-a"), "刚拉过不能立刻重复拉");
        assert!(pull_is_due(&last, "fp-b"), "另一台设备互不影响");
        touch_pull(&mut last, "fp-b");

        if let Some((_, at)) = last.iter_mut().find(|(fp, _)| fp == "fp-a") {
            *at = Instant::now() - Duration::from_secs(AUTO_PULL_INTERVAL_SECS + 1);
        }
        assert!(pull_is_due(&last, "fp-a"), "超过间隔后应再拉一次");
        assert_eq!(last.len(), 2, "同一设备不能产生重复记录");
    }

    #[test]
    fn push_source_labels_peer_ip() {
        let phone: SocketAddr = "198.51.100.58:54321".parse().unwrap();
        assert_eq!(push_source(Some(&phone)), "push:198.51.100.58");
        // 本机 aw-qtui relay 走同一个端点，必须能和手机推送区分开。
        let relay: SocketAddr = "127.0.0.1:4455".parse().unwrap();
        assert_eq!(push_source(Some(&relay)), "push:127.0.0.1");
        assert_eq!(push_source(None), "push");
    }

    #[test]
    fn push_event_carries_peer_ip() {
        use std::io::Write;

        let _guard = SENDER_LOCK.lock().unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let (tx, rx) = async_channel::unbounded::<LanEvent>();
        set_sender(tx);

        let body = r#"{"gym":{"records":[],"notes":[],"hiit_sessions":[],"stair_sessions":[]}}"#;
        let request = format!(
            "POST /api/health-motion/v1/push HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let client = thread::spawn(move || {
            let mut sock = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            sock.write_all(request.as_bytes()).unwrap();
            sock.flush().unwrap();
        });

        let incoming = server
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .expect("应收到推送请求");
        handle_request(incoming);
        client.join().unwrap();

        // send_event 是同步投递，handle_request 返回时事件已在通道里。
        match rx.try_recv().expect("应产生 SnapshotReceived 事件") {
            LanEvent::SnapshotReceived { source, .. } => assert_eq!(
                source, "push:127.0.0.1",
                "推送事件必须带对端 IP，否则日志里分不清手机上传与本机 relay 上传"
            ),
            _ => panic!("应产生 SnapshotReceived 事件"),
        }
        *LAN_TX.lock().unwrap() = None;
    }

    /// 造一条组播宣告报文。fingerprint 显式给，避免撞上本测试进程自己的指纹。
    fn announce_json(device_type: &str, fingerprint: &str, port: u16) -> String {
        serde_json::to_string(&Announce {
            info: DeviceInfo {
                alias: "测试对端".into(),
                device_type: device_type.into(),
                port,
                protocol: "http".into(),
                fingerprint: fingerprint.into(),
            },
            announce: true,
        })
        .unwrap()
    }

    #[test]
    fn aw_announce_is_discovered_as_pullable_peer() {
        // aw-qtui 的伴随服务是数据源，必须能被发现并进入自动拉取队列。
        let p = peer_from_announce(&announce_json("aw", "fp-aw-test", 45123), "127.0.0.1")
            .expect("aw 宣告应当被接受");
        assert_eq!(p.device_type, "aw");
        assert_eq!(p.port, 45123);
        // 本机 AW 伴随服务的源 IP 就是回环，不能因为「看起来像自己」被丢掉。
        assert_eq!(p.ip, "127.0.0.1");
        assert_eq!(p.fingerprint, "fp-aw-test");
    }

    #[test]
    fn phone_announce_is_still_discovered() {
        let p = peer_from_announce(&announce_json("phone", "fp-phone-test", 36831), "198.51.100.48")
            .expect("手机宣告应当被接受");
        assert_eq!(p.device_type, "phone");
        assert_eq!(p.ip, "198.51.100.48");
    }

    #[test]
    fn desktop_announce_is_ignored_because_it_serves_no_snapshot() {
        // 另一台 hub 的 /snapshot 回 ok:false，收下来只会每 60 秒刷一条拉取失败。
        assert!(
            peer_from_announce(&announce_json("desktop", "fp-other-hub", 18765), "198.51.100.9")
                .is_none(),
            "其它VigorHub hub 不该进入可拉取列表"
        );
    }

    #[test]
    fn own_fingerprint_announce_is_ignored() {
        assert!(
            peer_from_announce(
                &announce_json("aw", &our_fingerprint(), 45123),
                "127.0.0.1"
            )
            .is_none(),
            "指纹等于自己的宣告是组播环回，必须忽略"
        );
    }

    #[test]
    fn malformed_announce_is_ignored() {
        assert!(peer_from_announce("not json", "127.0.0.1").is_none());
        assert!(peer_from_announce("", "127.0.0.1").is_none());
    }

    /// 跨仓库契约：aw-qtui 与 hub 常常跑在**同一台机器同一个用户**下，
    /// 两边指纹若用同一套派生就会相等，hub 会把本机 AW 伴随服务当成自己丢掉，
    /// 「本机 ActivityWatch 数据同步过去」这条路直接断在发现阶段。
    /// 这里钉住 hub 这一半：命名空间前缀必须是 health-motion|，且换成 aw-qtui|
    /// 必须得到不同的值。aw-qtui 那一半由它的 tools/vigorhubpeer_selftest.cpp 钉。
    #[test]
    fn aw_fingerprint_namespace_differs_from_hub() {
        fn fnv(seed: &str) -> String {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in seed.as_bytes() {
                h ^= *b as u64;
                h = h.wrapping_mul(0x100_0000_01b3);
            }
            format!("{h:032x}")
        }
        let host = std::env::var("COMPUTERNAME").unwrap_or_default();
        let user = std::env::var("USERNAME").unwrap_or_default();
        let hub_seed = format!("health-motion|{host}|{user}");
        let aw_seed = format!("aw-qtui|{host}|{user}");
        assert_eq!(our_fingerprint(), fnv(&hub_seed), "hub 指纹派生口径变了");
        assert_ne!(
            fnv(&aw_seed),
            our_fingerprint(),
            "同机同用户下 aw-qtui 指纹必须不等于 hub 指纹，否则本机 AW 永远发现不了"
        );
    }

    /// 真起一个 HTTP 服务冒充 AW 伴随服务，走真正的 [`pull_once`] 把数据拉回来。
    /// 这条覆盖的是用户要的那条路：桌面端**主动拉**本机/局域网 ActivityWatch 数据。
    #[test]
    fn pull_once_ingests_aw_snapshot_from_companion() {
        let _guard = SENDER_LOCK.lock().unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let day = crate::model::today_epoch_day();
        let body = format!(
            r#"{{"aw":{{"app_usage":[{{"day":{day},"source":"desktop","app":"msedge","active_sec":3600}}],"cursors":[{{"bucket":"aw-watcher-window_host","last_id":42}}]}}}}"#
        );
        let responder = thread::spawn(move || {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("应收到 snapshot 拉取请求");
            assert_eq!(req.url(), "/api/health-motion/v1/snapshot");
            let resp = tiny_http::Response::from_string(body)
                .with_header("Content-Type: application/json".parse::<tiny_http::Header>().unwrap());
            req.respond(resp).unwrap();
        });

        let (tx, rx) = async_channel::unbounded::<LanEvent>();
        set_sender(tx);
        assert!(pull_once("127.0.0.1", port, false), "拉取应当成功");
        responder.join().unwrap();

        let ev = rx.try_recv().expect("应产生 SnapshotReceived 事件");
        match &ev {
            LanEvent::SnapshotReceived { source, .. } => {
                assert_eq!(source, "pull:127.0.0.1", "拉取事件要带来源 IP")
            }
            _ => panic!("应产生 SnapshotReceived 事件"),
        }
        let mut m = AppModel::new();
        apply_event(&mut m, ev);
        assert_eq!(m.usage.len(), 1, "AW 使用聚合应当落进模型");
        assert_eq!(m.usage[0].app, "msedge");
        assert_eq!(m.usage[0].active_sec, 3600);
        assert_eq!(m.usage_seconds_on_day(day), 3600);
        assert_eq!(m.aw_cursors.len(), 1);
        *LAN_TX.lock().unwrap() = None;
    }
}
