//! ActivityWatch 使用数据接入（手机 AW；桌面侧已改由 aw-qtui 推送）。
//!
//! 数据来源与链路：
//! - **桌面**：aw-qtui 启动内嵌 vigorhub relay，读本机 aw-server 后把聚合结果
//!   `POST /api/health-motion/v1/push`（`Snapshot.aw` 字段）推过来，见
//!   `lan.rs::merge_snapshot`。本模块**不再直连本机 aw-server**，避免与推送
//!   重复统计同一段使用时长。
//! - **手机 ActivityWatch**：安卓端是 aw-server，监听手机自身的 5600
//!   （仅本机回环）。手机插着 USB / 开着无线调试时，用
//!   `adb forward tcp:3560x tcp:5600` 把端口转到本机再读同一个 REST API。
//!   没有 AW 的设备（查不到 `/api/0/info`）自动跳过。
//!
//! 聚合口径：只统计 `currentwindow` 桶的事件，用 `afkstatus` 桶把「人离开」
//! 的时段裁掉，剩下的才是有效使用时间；按本地日（东八区）× 来源 × 应用
//! 累计秒数写入 [`crate::model::AppUsage`]。每个桶维护一个事件 `id` 游标
//! （[`crate::model::AwCursor`]），重复拉取幂等，不会重复累计。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use crate::model::{AppModel, AppUsage, AwCursor};

/// 手机 AW 端口经 adb forward 落在本机的起始端口（35600、35601…）。
const PHONE_FORWARD_BASE_PORT: u16 = 35600;
/// 首次接入时最多回溯多少天的历史窗口事件（避免一次性吞掉整库历史）。
const FIRST_PULL_LOOKBACK_DAYS: i64 = 30;
/// 每个桶单次拉取的事件上限。
const EVENTS_LIMIT: usize = 5000;
/// 后台轮询间隔。
const POLL_INTERVAL_SECS: u64 = 300;

// ---- 跨线程事件总线（与 lan/tray 同构：后台线程 → 主线程更新模型）----

/// AW 拉取线程发给主线程的事件。
pub enum AwEvent {
    /// 一次拉取完成。`rows` 是增量聚合结果，`cursors` 是推进后的桶游标，
    /// `sources` 是本次真正贡献了数据的来源（desktop / adb 序列号）。
    UsageSynced {
        rows: Vec<AppUsage>,
        cursors: Vec<AwCursor>,
        sources: Vec<String>,
    },
    Log(String, String),
}

static AW_TX: Mutex<Option<async_channel::Sender<AwEvent>>> = Mutex::new(None);
/// 防止上一轮拉取还没结束时又起一轮（手动 + 定时可能并发）。
static PULLING: AtomicBool = AtomicBool::new(false);
/// 程序退出时置位，让轮询线程退出。
static POLL_STOP: AtomicBool = AtomicBool::new(false);

pub fn set_sender(tx: async_channel::Sender<AwEvent>) {
    *AW_TX.lock().unwrap() = Some(tx);
}

fn send_event(ev: AwEvent) {
    if let Some(tx) = AW_TX.lock().unwrap().as_ref() {
        let _ = tx.try_send(ev);
    }
}

/// 程序退出时调用：停轮询线程。
pub fn shutdown() {
    POLL_STOP.store(true, Ordering::SeqCst);
}

/// 启动后台轮询线程（幂等）。启动后立刻拉一次，之后每
/// [`POLL_INTERVAL_SECS`] 秒一次，直到 [`shutdown`]。
pub fn start_polling() {
    POLL_STOP.store(false, Ordering::SeqCst);
    thread::spawn(|| {
        while !POLL_STOP.load(Ordering::SeqCst) {
            pull_all();
            // 分片睡眠，退出不用等满一个周期
            for _ in 0..POLL_INTERVAL_SECS {
                if POLL_STOP.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_secs(1));
            }
        }
    });
}

/// 立即拉一次（顶栏 / 托盘「立即同步」也触发它）。已有拉取在进行中则跳过。
pub fn pull_now() {
    if PULLING.load(Ordering::SeqCst) {
        return;
    }
    thread::spawn(pull_all);
}

// ---- 端点发现 ----

/// 一个可读的 aw-server 端点。
#[derive(Clone, Debug)]
struct Endpoint {
    /// 聚合落盘时的来源标识："desktop" 或 adb 设备序列号。
    source: String,
    /// 形如 `http://127.0.0.1:5600`。
    base: String,
}

/// aw-server `/api/0/info` 的响应（只关心能不能连通）。
#[derive(Deserialize)]
struct ServerInfo {
    #[allow(dead_code)]
    hostname: Option<String>,
}

/// 枚举所有可读端点：手机 AW（adb forward 到本机回环）。桌面使用数据
/// 由 aw-qtui 推送（`Snapshot.aw`），不再从这里拉。
fn discover_endpoints() -> Vec<Endpoint> {
    phone_endpoints()
}

/// 对每台在线 adb 设备建 `tcp:3560x -> tcp:5600` 转发并探测 AW。
fn phone_endpoints() -> Vec<Endpoint> {
    let mut out = Vec::new();
    let adb = match crate::adb::Adb::new() {
        Ok(a) => a,
        Err(_) => return out, // 没有 adb 就没有手机端链路，桌面端不受影响
    };
    let devices = list_adb_devices(&adb.exe);
    for (i, serial) in devices.into_iter().enumerate() {
        let local_port = PHONE_FORWARD_BASE_PORT + i as u16;
        let fwd = std::process::Command::new(&adb.exe)
            .args(["-s", &serial, "forward", &format!("tcp:{local_port}"), "tcp:5600"])
            .output();
        if fwd.map(|o| o.status.success()).unwrap_or(false) {
            let base = format!("http://127.0.0.1:{local_port}");
            let alive = ureq::get(&format!("{base}/api/0/info"))
                .timeout(Duration::from_secs(3))
                .call()
                .ok()
                .and_then(|r| r.into_string().ok())
                .and_then(|s| serde_json::from_str::<ServerInfo>(&s).ok())
                .is_some();
            if alive {
                out.push(Endpoint { source: serial, base });
            }
        }
    }
    out
}

/// `adb devices` → 处于 `device` 状态的序列号列表。
fn list_adb_devices(exe: &std::path::Path) -> Vec<String> {
    let Ok(out) = std::process::Command::new(exe).args(["devices"]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip(1) // "List of devices attached"
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let serial = it.next()?;
            let state = it.next()?;
            (state == "device").then(|| serial.to_string())
        })
        .collect()
}

// ---- REST 数据结构与解析 ----

#[derive(Deserialize)]
struct Bucket {
    id: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct RawEvent {
    id: i64,
    timestamp: String,
    #[serde(default)]
    duration: f64,
    data: serde_json::Value,
}

impl RawEvent {
    fn app(&self) -> String {
        self.data
            .get("app")
            .and_then(|v| v.as_str())
            .unwrap_or("未知应用")
            .to_string()
    }

    fn status(&self) -> String {
        self.data
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }
}

/// 解析 aw-server 的 ISO-8601 时间戳为 UTC 毫秒。
/// 兼容 `2026-11-07T14:07:53Z` / `...53.654000+00:00` / `...53.654000`。
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let y = num(0..4)?;
    let mo = num(5..7)?;
    let d = num(8..10)?;
    let h = num(11..13)?;
    let mi = num(14..16)?;
    let sec = num(17..19)?;
    let mut i = 19;
    let mut micros = 0i64;
    if b.get(19) == Some(&b'.') {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let frac = s.get(start..i)?;
        let frac = format!("{:0<6}", &frac[..frac.len().min(6)]);
        micros = frac.parse().ok()?;
    }
    // 时区：Z 或 +HH:MM / -HH:MM（缺省按 UTC）
    let mut offset_secs = 0i64;
    match b.get(i) {
        Some(&b'Z') | None => {}
        Some(&sign @ (b'+' | b'-')) => {
            let sign = if sign == b'+' { 1 } else { -1 };
            let off = s.get(i + 1..)?;
            let digits: String = off.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() < 2 {
                return None;
            }
            let oh: i64 = digits[..2].parse().ok()?;
            let om: i64 = if digits.len() >= 4 { digits[2..4].parse().ok()? } else { 0 };
            offset_secs = sign * (oh * 3600 + om * 60);
        }
        Some(_) => return None,
    }
    let day_ms = crate::model::ymd_to_epoch_day(y, mo, d) * 86_400_000;
    // micros 是 6 位小数的微秒值，换算成毫秒
    Some(day_ms + (h * 3600 + mi * 60 + sec) * 1000 + micros / 1_000 - offset_secs * 1_000)
}

/// (开始, 结束) 毫秒区间（AFK 时段）。
type Interval = (i64, i64);

/// 事件时长中被 AFK 覆盖的部分。先把 AFK 区间排序合并（aw-server 的记录
/// 理论上不重叠，但保险起见相邻/重叠都合并，避免同一段时间被扣两次），
/// 再逐段与事件区间求交。
fn afk_overlap(start: i64, end: i64, afk: &mut Vec<Interval>) -> i64 {
    afk.sort_unstable();
    let mut overlap = 0i64;
    let mut clip_from: Option<i64> = None; // 已被前一段覆盖到的起点
    for &(s, e) in afk.iter() {
        let (s, e) = match clip_from {
            Some(le) if s < le => (le, e.max(le)),
            _ => (s, e),
        };
        clip_from = Some(e);
        let lo = s.max(start);
        let hi = e.min(end);
        if hi > lo {
            overlap += hi - lo;
        }
    }
    overlap
}

/// 事件有效时长 = 总时长 − 被 AFK 覆盖的部分，最小为 0。
fn active_duration(ev_start: i64, dur_ms: i64, afk: &mut Vec<Interval>) -> i64 {
    if dur_ms <= 0 {
        return 0;
    }
    let end = ev_start + dur_ms;
    let covered = afk_overlap(ev_start, end, afk);
    (dur_ms - covered).max(0)
}

// ---- 拉取与聚合 ----

/// 拉所有端点 → 聚合 → 发事件。任何单点失败只记日志，不影响其他端点。
fn pull_all() {
    if PULLING.swap(true, Ordering::SeqCst) {
        return;
    }
    let result = std::panic::catch_unwind(|| pull_all_inner());
    PULLING.store(false, Ordering::SeqCst);
    if result.is_err() {
        send_event(AwEvent::Log("ActivityWatch 拉取线程异常退出".into(), "error".into()));
    }
}

fn pull_all_inner() {
    let mut all_rows: Vec<AppUsage> = Vec::new();
    let mut all_cursors: Vec<AwCursor> = Vec::new();
    let mut sources: Vec<String> = Vec::new();
    for ep in discover_endpoints() {
        match pull_endpoint(&ep) {
            Ok((rows, cursors)) => {
                if !rows.is_empty() {
                    sources.push(ep.source.clone());
                    all_rows.extend(rows);
                }
                all_cursors.extend(cursors);
            }
            Err(e) => send_event(AwEvent::Log(
                format!("ActivityWatch（{}）拉取失败：{e}", ep.source),
                "warn".into(),
            )),
        }
    }
    let n = all_rows.len();
    send_event(AwEvent::UsageSynced {
        rows: all_rows,
        cursors: all_cursors,
        sources,
    });
    if n > 0 {
        send_event(AwEvent::Log(format!("使用数据已更新（{n} 项聚合）"), "ok".into()));
    }
}

/// 拉单个端点：buckets → 每个 currentwindow 桶按游标增量聚合。
fn pull_endpoint(ep: &Endpoint) -> anyhow::Result<(Vec<AppUsage>, Vec<AwCursor>)> {
    let buckets = fetch_buckets(&ep.base)?;
    // AFK 区间（本端点内所有 afkstatus 桶，用于裁剪窗口事件）
    let mut afk: Vec<Interval> = Vec::new();
    for b in buckets.iter().filter(|b| b.kind == "afkstatus") {
        if let Ok(events) = fetch_events(&ep.base, &b.id, EVENTS_LIMIT) {
            for ev in events {
                if ev.status() == "afk" {
                    let start = parse_iso_ms(&ev.timestamp).unwrap_or(0);
                    let dur = (ev.duration * 1000.0) as i64;
                    if dur > 0 {
                        afk.push((start, start + dur));
                    }
                }
            }
        }
    }

    let lookback_ms = FIRST_PULL_LOOKBACK_DAYS * 86_400_000;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let mut rows: Vec<AppUsage> = Vec::new();
    let mut cursors: Vec<AwCursor> = Vec::new();
    for b in buckets.iter().filter(|b| b.kind == "currentwindow") {
        let events = fetch_events(&ep.base, &b.id, EVENTS_LIMIT)?;
        let last_id = events.iter().map(|e| e.id).max().unwrap_or(0);
        let cursor = CURSOR_HINT
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.bucket == bucket_key(&ep.source, &b.id))
            .map(|c| c.last_id)
            .unwrap_or(0);
        // 聚合时按 (本地日, app) 分桶；跨天的事件按其开始时间所在那天计
        let mut acc: HashMap<(i64, String), i64> = HashMap::new();
        for ev in &events {
            let Some(start) = parse_iso_ms(&ev.timestamp) else {
                continue;
            };
            // 游标增量：老事件直接跳过（游标来自上次持久化的 state）
            if ev.id <= cursor {
                continue;
            }
            // 首次接入只回溯最近 30 天，历史太老的直接忽略（游标仍推进到最后）
            if cursor == 0 && now_ms - start > lookback_ms {
                continue;
            }
            let app = ev.app();
            let dur_ms = (ev.duration * 1000.0) as i64;
            let active_ms = active_duration(start, dur_ms, &mut afk);
            if active_ms <= 0 {
                continue;
            }
            let day = crate::model::millis_to_local_epoch_day(start);
            *acc.entry((day, app)).or_insert(0) += active_ms;
        }
        for ((day, app), ms) in acc {
            rows.push(AppUsage {
                day,
                source: ep.source.clone(),
                app,
                active_sec: ms / 1000,
            });
        }
        cursors.push(AwCursor {
            bucket: bucket_key(&ep.source, &b.id),
            last_id,
        });
    }
    Ok((rows, cursors))
}

/// 游标提示表：pull 前由主线程 `sync_cursors` 灌入最新持久化游标
/// （后台线程读不到 GPUI 模型）。
static CURSOR_HINT: Mutex<Vec<AwCursor>> = Mutex::new(Vec::new());

/// 拉取前调用：把当前已持久化的游标交给线程（后台线程读不到 GPUI 模型）。
pub fn sync_cursors(cursors: &[AwCursor]) {
    let mut m = CURSOR_HINT.lock().unwrap();
    m.clear();
    m.extend_from_slice(cursors);
}

/// 游标键要带上来源：桌面和手机可能有同名桶（都是 aw-watcher-window_*）。
fn bucket_key(source: &str, bucket: &str) -> String {
    format!("{source}|{bucket}")
}

fn fetch_buckets(base: &str) -> anyhow::Result<Vec<Bucket>> {
    let resp = ureq::get(&format!("{base}/api/0/buckets/"))
        .timeout(Duration::from_secs(5))
        .call()?;
    let body = resp.into_string()?;
    let map: HashMap<String, Bucket> = serde_json::from_str(&body)?;
    Ok(map.into_values().collect())
}

fn fetch_events(base: &str, bucket: &str, limit: usize) -> anyhow::Result<Vec<RawEvent>> {
    let url = format!("{base}/api/0/buckets/{bucket}/events?limit={limit}");
    let resp = ureq::get(&url).timeout(Duration::from_secs(15)).call()?;
    let body = resp.into_string()?;
    Ok(serde_json::from_str(&body)?)
}

// ---- 主线程侧：事件 → 模型 ----

/// 主线程消费 [`AwEvent`] 并更新模型（与 `lan::apply_event` 同构）。
pub fn apply_event(m: &mut AppModel, ev: AwEvent) {
    match ev {
        AwEvent::UsageSynced { rows, cursors, sources } => {
            if !sources.is_empty() {
                m.log(
                    "ok",
                    format!(
                        "ActivityWatch 使用数据已同步：{}（{}）",
                        sources.join("、"),
                        AppUsage::duration_label(rows.iter().map(|r| r.active_sec).sum())
                    ),
                );
            }
            m.merge_usage(rows, cursors);
        }
        AwEvent::Log(msg, level) => m.log(&level, msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_iso_handles_z_fraction_and_offset() {
        // 纯 Z
        assert_eq!(
            parse_iso_ms("2026-11-07T14:07:53Z"),
            Some(crate::model::ymd_to_epoch_day(2026, 11, 7) * 86_400_000 + 14 * 3_600_000 + 7 * 60_000 + 53_000)
        );
        // 小数秒（6 位微秒）
        let base = parse_iso_ms("2026-11-07T14:07:53Z").unwrap();
        assert_eq!(parse_iso_ms("2026-11-07T14:07:53.654000Z"), Some(base + 654));
        // +00:00 与 Z 等价
        assert_eq!(
            parse_iso_ms("2026-11-07T14:07:53.654000+00:00"),
            Some(base + 654)
        );
        // 东八区偏移：14:07:53+08:00 = 06:07:53Z
        assert_eq!(
            parse_iso_ms("2026-11-07T14:07:53+08:00"),
            Some(base - 8 * 3_600_000)
        );
        // 非法输入
        assert_eq!(parse_iso_ms("not-a-time"), None);
        assert_eq!(parse_iso_ms("2026-11-07"), None);
    }

    #[test]
    fn afk_overlap_merges_and_clips() {
        // 两个相邻 AFK 区间 0-100、100-200 应合并成 0-200，事件 0-300 只扣 200
        let mut afk = vec![(0, 100), (100, 200)];
        assert_eq!(active_duration(0, 300, &mut afk), 100);
        // 事件完全在 AFK 内 → 0
        let mut afk = vec![(1000, 2000)];
        assert_eq!(active_duration(1100, 500, &mut afk), 0);
        // 无 AFK → 原时长
        let mut afk = vec![];
        assert_eq!(active_duration(10, 90, &mut afk), 90);
        // AFK 乱序且重叠：0-150 与 100-200 合并成 0-200，事件 50-250 被盖住 50-200
        let mut afk = vec![(100, 200), (0, 150)];
        assert_eq!(active_duration(50, 200, &mut afk), 50);
        // 部分 overlap
        let mut afk = vec![(0, 60)];
        assert_eq!(active_duration(30, 60, &mut afk), 30);
    }

    #[test]
    fn bucket_key_distinguishes_sources() {
        let a = bucket_key("desktop", "aw-watcher-window_PC");
        let b = bucket_key("serial1", "aw-watcher-window_PC");
        assert_ne!(a, b);
    }

    #[test]
    fn adb_device_listing_parses_state_column() {
        // list_adb_devices 依赖真实 adb；这里只测解析逻辑等价物
        let sample = "List of devices attached\n***REMOVED***\tdevice\n1.2.3.4:5555\toffline\n\n";
        let got: Vec<String> = sample
            .lines()
            .skip(1)
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let serial = it.next()?;
                let state = it.next()?;
                (state == "device").then(|| serial.to_string())
            })
            .collect();
        assert_eq!(got, vec!["***REMOVED***".to_string()]);
    }
}
