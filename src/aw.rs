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

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use crate::model::{AppModel, AppUsage, AwCursor, ScreenDay};

/// 手机 AW 端口经 adb forward 落在本机的起始端口（35600、35601…）。
const PHONE_FORWARD_BASE_PORT: u16 = 35600;
/// 首次接入时最多回溯多少天的历史窗口事件（避免一次性吞掉整库历史）。
const FIRST_PULL_LOOKBACK_DAYS: i64 = 30;
/// 单页事件条数。aw-server 的 `limit` 只截最新的一页，**不是**窗口总量：
/// 手机桶实测 50688 条、近 30 天 11147 条，一页 5000 根本装不下，必须往回翻页。
const EVENTS_PAGE_SIZE: usize = 5000;
/// 单个桶一轮最多翻多少页（5000 × 40 = 20 万条）。纯粹是防病态桶的死循环阀门，
/// 正常 30 天窗口两三页就到底；真撞上限会出一条 warn，不静默丢。
const MAX_EVENT_PAGES: usize = 40;
/// 后台轮询间隔。
const POLL_INTERVAL_SECS: u64 = 300;

/// 手机端没有 `afkstatus` 桶，只能用 `currentwindow` 事件之间的空档推算睡眠。
/// 每次轮询都单独回看这么多小时，才能覆盖「昨晚最后一次用手机 → 今早第一次用手机」。
const PHONE_IDLE_LOOKBACK_HOURS: i64 = 36;
/// 夜间空档最短 / 最长时长（3–16 小时），与电脑 AFK 的过滤口径一致。
const PHONE_IDLE_MIN_MS: i64 = 3 * 3_600_000;
const PHONE_IDLE_MAX_MS: i64 = 16 * 3_600_000;
/// 两段手机活动间隔不超过 2 分钟就合并：应用切换、亮屏瞬间留下的缝不算「没用手机」。
const PHONE_ACTIVITY_MERGE_GAP_MS: i64 = 2 * 60_000;

// ---- 跨线程事件总线（与 lan/tray 同构：后台线程 → 主线程更新模型）----

/// AW 拉取线程发给主线程的事件。
pub enum AwEvent {
    /// 一次拉取完成。`rows` 是增量聚合结果，`cursors` 是推进后的桶游标，
    /// `sources` 是本次真正贡献了数据的来源（desktop / adb 序列号）。
    UsageSynced {
        rows: Vec<AppUsage>,
        cursors: Vec<AwCursor>,
        /// 每天屏幕活动的起止时间，用来推算真实的入睡 / 醒来时刻。
        screen_days: Vec<ScreenDay>,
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
    /// 是否把窗口事件累加进使用时长。桌面端点只取屏幕起止：
    /// 使用时长由 aw-qtui 全量推送，若这里再累加会重复计算。
    usage: bool,
}

/// aw-server `/api/0/info` 的响应（只关心能不能连通）。
#[derive(Deserialize)]
struct ServerInfo {
    #[allow(dead_code)]
    hostname: Option<String>,
}

/// 枚举所有可读端点：手机 AW（adb forward 到本机回环）+ 本机桌面 AW。
/// 桌面使用数据由 aw-qtui 全量推送，这里只从本机 aw-server 读原始事件补屏幕起止。
fn discover_endpoints() -> Vec<Endpoint> {
    let mut out = phone_endpoints();
    let base = "http://127.0.0.1:5600".to_string();
    if probe_phone_aw(&base).is_ok() {
        out.push(Endpoint {
            // 用独立来源名，避免和 aw-qtui 推送的 "desktop" 游标/聚合键撞在一起。
            source: "desktop-screen".into(),
            base,
            usage: false,
        });
    }
    out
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
        let fwd = crate::proc::no_window(std::process::Command::new(&adb.exe))
            .args(["-s", &serial, "forward", &format!("tcp:{local_port}"), "tcp:5600"])
            .output();
        let forward_ok = fwd.map(|o| o.status.success()).unwrap_or(false);
        let base = format!("http://127.0.0.1:{local_port}");
        let probe = if forward_ok { probe_phone_aw(&base) } else { Ok(()) };
        match phone_endpoint_result(&serial, local_port, forward_ok, probe) {
            Ok(ep) => out.push(ep),
            Err(msg) => send_event(AwEvent::Log(msg, "warn".into())),
        }
    }
    out
}

/// 探测手机内嵌 aw-server 是否应答。
fn probe_phone_aw(base: &str) -> anyhow::Result<()> {
    let body = ureq::get(&format!("{base}/api/0/info"))
        .timeout(Duration::from_secs(3))
        .call()?
        .into_string()?;
    serde_json::from_str::<ServerInfo>(&body)?;
    Ok(())
}

/// 一台在线设备的探测结论：要么成为端点，要么给出一条能照着做的日志。
///
/// 抽成纯函数是因为这里以前是**静默跳过**：手机没打开 ActivityWatch 时它的内嵌
/// 服务器根本不监听（`startServerTask` 只在 MainActivity.onCreate 调用），探测失败
/// 后设备直接不入列，界面上和日志里一个字都没有，看起来就像「手机 AW 没数据」。
fn phone_endpoint_result(
    serial: &str,
    local_port: u16,
    forward_ok: bool,
    probe: anyhow::Result<()>,
) -> Result<Endpoint, String> {
    if !forward_ok {
        return Err(format!(
            "ActivityWatch（{serial}）：adb 端口转发 tcp:{local_port} → 手机 5600 建立失败，本轮跳过"
        ));
    }
    if let Err(e) = probe {
        return Err(format!(
            "ActivityWatch（{serial}）：手机 5600 没应答（{e}）。请在手机上打开 ActivityWatch——它的内嵌服务器只在主界面启动后才监听"
        ));
    }
    Ok(Endpoint {
        source: serial.to_string(),
        base: format!("http://127.0.0.1:{local_port}"),
        usage: true,
    })
}

/// `adb devices` → 处于 `device` 状态的序列号列表。
fn list_adb_devices(exe: &std::path::Path) -> Vec<String> {
    let Ok(out) = crate::proc::no_window(std::process::Command::new(exe))
        .args(["devices"])
        .output()
    else {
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
    let mut all_screens: Vec<ScreenDay> = Vec::new();
    let mut sources: Vec<String> = Vec::new();
    for ep in discover_endpoints() {
        match pull_endpoint(&ep) {
            Ok((rows, cursors, screens)) => {
                if !rows.is_empty() {
                    sources.push(ep.source.clone());
                    all_rows.extend(rows);
                }
                all_cursors.extend(cursors);
                all_screens.extend(screens);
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
        screen_days: all_screens,
        sources,
    });
    if n > 0 {
        send_event(AwEvent::Log(format!("使用数据已更新（{n} 项聚合）"), "ok".into()));
    }
}

/// 拉单个端点：buckets → 每个 currentwindow 桶按游标增量聚合。
/// 同时从 `afkstatus` 桶里取每天最长的一段「人不在」区间，用来推算睡眠。
fn pull_endpoint(ep: &Endpoint) -> anyhow::Result<(Vec<AppUsage>, Vec<AwCursor>, Vec<ScreenDay>)> {
    let buckets = fetch_buckets(&ep.base)?;
    let lookback_ms = FIRST_PULL_LOOKBACK_DAYS * 86_400_000;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let too_old = |ev: &RawEvent| {
        parse_iso_ms(&ev.timestamp)
            .map(|t| now_ms - t > lookback_ms)
            .unwrap_or(false)
    };
    // 手机夜间空档的独立回看边界：游标增量只带最近几分钟事件，算不出整晚的空档，
    // 所以手机端点每轮额外回看 36 小时。
    let idle_lookback_ms = PHONE_IDLE_LOOKBACK_HOURS * 3_600_000;
    let idle_too_old = |ev: &RawEvent| {
        parse_iso_ms(&ev.timestamp)
            .map(|t| now_ms - t > idle_lookback_ms)
            .unwrap_or(false)
    };

    // AFK 区间（本端点内所有 afkstatus 桶，用于裁剪窗口事件）。
    // 口径必须和窗口事件一样翻到底：只取最新一页会让 older 的 AFK 段缺席，
    // 那段时间的窗口事件就裁不掉，使用时长被高估。
    let mut afk: Vec<Interval> = Vec::new();
    for b in buckets.iter().filter(|b| b.kind == "afkstatus") {
        if let Ok((events, _)) = fetch_events_back_to(&ep.base, &b.id, &too_old) {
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

    let mut rows: Vec<AppUsage> = Vec::new();
    let mut cursors: Vec<AwCursor> = Vec::new();
    let mut screens: Vec<ScreenDay> = Vec::new();
    // 手机端当前窗口事件的时间区间：用来找「一段时间完全没碰手机」的夜间空档。
    let mut phone_activity: Vec<Interval> = Vec::new();
    for b in buckets.iter().filter(|b| b.kind == "currentwindow") {
        let cursor = CURSOR_HINT
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.bucket == bucket_key(&ep.source, &b.id))
            .map(|c| c.last_id)
            .unwrap_or(0);
        // 翻到「上次游标」或「回溯边界」为止，而不是只读最新一页。
        let (events, complete) = fetch_events_back_to(&ep.base, &b.id, &|ev: &RawEvent| {
            if cursor > 0 {
                ev.id <= cursor
            } else {
                too_old(ev)
            }
        })?;
        // 读回来的是从最新往下的连续一段，所以游标推到本段最大 id 不会漏掉中间的事件；
        // 撞页数上限时这段之外的老事件确实没读到，必须说出来而不是假装同步完了。
        let last_id = events.iter().map(|e| e.id).max().unwrap_or(cursor);
        if !complete {
            send_event(AwEvent::Log(
                format!(
                    "ActivityWatch（{}，桶 {}）：事件超出 {} 页上限，本轮只读回最近 {} 条，更早的没读到就被游标跳过了",
                    ep.source,
                    b.id,
                    MAX_EVENT_PAGES,
                    events.len()
                ),
                "warn".into(),
            ));
        }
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
            let dur_ms = (ev.duration * 1000.0) as i64;
            let active_ms = active_duration(start, dur_ms, &mut afk);
            if active_ms <= 0 {
                continue;
            }
            // 首次接入只回溯最近 30 天，历史太老的直接忽略（游标仍推进到最后）
            if cursor == 0 && now_ms - start > lookback_ms {
                continue;
            }
            let app = ev.app();
            let day = crate::model::millis_to_local_epoch_day(start);
            *acc.entry((day, app)).or_insert(0) += active_ms;
        }
        for ((day, app), ms) in acc {
            if ep.usage {
                rows.push(AppUsage {
                    day,
                    source: ep.source.clone(),
                    app,
                    active_sec: ms / 1000,
                });
            }
        }
        cursors.push(AwCursor {
            bucket: bucket_key(&ep.source, &b.id),
            last_id,
        });

        // 手机 AW 没有 afkstatus 桶，单独回看 36 小时，收集窗口事件覆盖的时间段。
        // 只对手机端点做：桌面端点的使用时长由 aw-qtui 全量推送，这里再算会重复。
        if ep.usage {
            if let Ok((recent, _)) = fetch_events_back_to(&ep.base, &b.id, &idle_too_old) {
                for ev in recent {
                    let Some(start) = parse_iso_ms(&ev.timestamp) else {
                        continue;
                    };
                    let dur = (ev.duration * 1000.0) as i64;
                    // duration=0 的窗口事件也是一次真实亮屏，用 1ms 占位保住边界。
                    phone_activity.push((start, start + dur.max(1)));
                }
            }
        }
    }

    // 屏幕熄灭区间 → 睡眠推算：每天最长的一段 afk（3–16 小时）。
    // 不限定具体钟点：用户的作息可能不是「晚上睡」，只按「离屏最长的一段」推断，
    // 手环有数据时两者会并排画在钟面上对照。
    let mut best: HashMap<i64, (i64, i64)> = HashMap::new();
    for &(start, end) in &afk {
        let dur = end - start;
        if !(3 * 3_600_000..=16 * 3_600_000).contains(&dur) {
            continue;
        }
        let day = crate::model::millis_to_local_epoch_day(end);
        best.entry(day)
            .and_modify(|slot| {
                if dur > slot.1 - slot.0 {
                    *slot = (start, end);
                }
            })
            .or_insert((start, end));
    }
    for (day, (start_ms, end_ms)) in best {
        screens.push(ScreenDay {
            day,
            source: ep.source.clone(),
            start_ms,
            end_ms,
            kind: "afk".into(),
        });
    }

    // 手机使用数据 → 夜间空档（睡着且没碰手机的那段）：手环停更时也能推算出起床时间。
    if ep.usage && !phone_activity.is_empty() {
        screens.extend(phone_idle_screens(&ep.source, phone_activity));
    }

    Ok((rows, cursors, screens))
}

/// 手机窗口事件 → 每晚最长的「没在用手机」空档。
///
/// 手机 ActivityWatch 只有 `currentwindow` 桶（没有桌面那种 afkstatus），
/// 所以用两段相邻活动之间的间隔来近似「人没在动手机」：最后一次用手机 ≈ 入睡，
/// 早上第一次用手机 ≈ 起床，这段间隔就是「睡觉没在用的时间」。
///
/// 只认**起点在晚上、终点在早上**的空档：手机放兜里一上午也会产生长间隔，
/// 但那是白天没用手机，不是睡眠。每个醒来日只留最长的一段。
fn phone_idle_screens(source: &str, mut activity: Vec<Interval>) -> Vec<ScreenDay> {
    activity.sort_unstable();
    // 合并重叠 / 紧邻的活动段：应用切换、亮屏瞬间留下的几十秒缝不算空闲。
    let mut merged: Vec<Interval> = Vec::new();
    for (start, end) in activity {
        if let Some(last) = merged.last_mut() {
            if start <= last.1 + PHONE_ACTIVITY_MERGE_GAP_MS {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }

    let mut best: HashMap<i64, (i64, i64)> = HashMap::new();
    for w in merged.windows(2) {
        let (start_ms, end_ms) = (w[0].1, w[1].0);
        let dur = end_ms - start_ms;
        if !(PHONE_IDLE_MIN_MS..=PHONE_IDLE_MAX_MS).contains(&dur) {
            continue;
        }
        let start_min = crate::model::local_minutes_of_day(start_ms);
        let end_min = crate::model::local_minutes_of_day(end_ms);
        // 起点在晚上（18:00 以后或凌晨 5:00 以前），终点在早上（4:00–14:00）。
        let starts_at_night = start_min >= 18 * 60 || start_min <= 5 * 60;
        let ends_in_morning = (4 * 60..=14 * 60).contains(&end_min);
        if !starts_at_night || !ends_in_morning {
            continue;
        }
        let day = crate::model::millis_to_local_epoch_day(end_ms);
        best.entry(day)
            .and_modify(|slot| {
                if dur > slot.1 - slot.0 {
                    *slot = (start_ms, end_ms);
                }
            })
            .or_insert((start_ms, end_ms));
    }

    best.into_iter()
        .map(|(day, (start_ms, end_ms))| ScreenDay {
            day,
            source: source.to_string(),
            start_ms,
            end_ms,
            kind: "phone-idle".into(),
        })
        .collect()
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

/// 取一页事件。`end` 是**闭区间**上界（实测 aw-server-rust v0.14：传某条的
/// timestamp，那条自己也会回来），原样透传服务器给的时间串以保住亚毫秒精度，
/// 只把 `+` 转义掉——时区偏移里的 `+` 在 query 里会被解成空格。
fn events_url(base: &str, bucket: &str, limit: usize, end: Option<&str>) -> String {
    let mut url = format!("{base}/api/0/buckets/{bucket}/events?limit={limit}");
    if let Some(end) = end {
        url.push_str("&end=");
        url.push_str(&end.replace('+', "%2B"));
    }
    url
}

fn fetch_events_page(
    base: &str,
    bucket: &str,
    limit: usize,
    end: Option<&str>,
) -> anyhow::Result<Vec<RawEvent>> {
    let url = events_url(base, bucket, limit, end);
    let resp = ureq::get(&url).timeout(Duration::from_secs(15)).call()?;
    let body = resp.into_string()?;
    Ok(serde_json::from_str(&body)?)
}

/// 从最新往回翻页，直到 `reached` 命中（游标 / 回溯边界）或桶读空。
/// 返回 `(事件, 是否读全)`；`false` 表示撞了页数上限或翻不动了，调用方要出日志。
///
/// 为什么不能「一页 limit 拉倒」：limit 只截最新的一页，而游标会推到这一页的
/// max id，页外的老事件以后永远满足 `id <= cursor`，再也拉不回来。
/// 为什么要按 id 去重：`end` 是闭区间，且同一毫秒可能并列多条事件（实测手机桶
/// 有 532 个重复 timestamp），下一页会把上一页尾部的同毫秒兄弟再带回来；
/// 靠 `end - 1ms` 跳过则会把这些兄弟永久丢掉。
fn collect_pages<F>(
    mut fetch: F,
    reached: &dyn Fn(&RawEvent) -> bool,
    page_size: usize,
    max_pages: usize,
) -> anyhow::Result<(Vec<RawEvent>, bool)>
where
    F: FnMut(Option<&str>) -> anyhow::Result<Vec<RawEvent>>,
{
    let mut out: Vec<RawEvent> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut end: Option<String> = None;
    for _ in 0..max_pages {
        let page = fetch(end.as_deref())?;
        if page.is_empty() {
            return Ok((out, true));
        }
        let full = page.len() >= page_size;
        // 不假设服务器一定按时间倒序，自己取本页最旧的时间戳当下一页上界。
        let oldest = page
            .iter()
            .filter_map(|e| parse_iso_ms(&e.timestamp).map(|t| (t, e.timestamp.clone())))
            .min_by_key(|(t, _)| *t)
            .map(|(_, ts)| ts);
        let mut fresh = 0usize;
        let mut hit = false;
        for ev in page {
            if reached(&ev) {
                hit = true;
            }
            if seen.insert(ev.id) {
                fresh += 1;
                out.push(ev);
            }
        }
        if hit || !full {
            return Ok((out, true));
        }
        match oldest {
            // 整页都是见过的 id：同毫秒事件数超过一页，翻不动了，别死循环。
            Some(ts) if fresh > 0 => end = Some(ts),
            _ => return Ok((out, false)),
        }
    }
    Ok((out, false))
}

fn fetch_events_back_to(
    base: &str,
    bucket: &str,
    reached: &dyn Fn(&RawEvent) -> bool,
) -> anyhow::Result<(Vec<RawEvent>, bool)> {
    collect_pages(
        |end| fetch_events_page(base, bucket, EVENTS_PAGE_SIZE, end),
        reached,
        EVENTS_PAGE_SIZE,
        MAX_EVENT_PAGES,
    )
}

// ---- 主线程侧：事件 → 模型 ----

/// 主线程消费 [`AwEvent`] 并更新模型（与 `lan::apply_event` 同构）。
pub fn apply_event(m: &mut AppModel, ev: AwEvent) {
    match ev {
        AwEvent::UsageSynced {
            rows,
            cursors,
            screen_days,
            sources,
        } => {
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
            m.merge_screen_days(screen_days);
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

    #[test]
    fn phone_endpoint_ok_when_probe_answers() {
        let ep = phone_endpoint_result("SERIAL9", 35600, true, Ok(())).unwrap();
        assert_eq!(ep.source, "SERIAL9");
        assert_eq!(ep.base, "http://127.0.0.1:35600");
    }

    #[test]
    fn phone_probe_failure_is_logged_with_an_actionable_reason() {
        // 以前这里是静默跳过：手机没打开 AW → 服务器不监听 → 设备不入列 → 日志里一个字都没有。
        let err = phone_endpoint_result(
            "SERIAL9",
            35600,
            true,
            Err(anyhow::anyhow!("connection refused")),
        )
        .unwrap_err();
        assert!(err.contains("SERIAL9"), "要点名是哪台设备：{err}");
        assert!(err.contains("打开 ActivityWatch"), "要给出能照着做的动作：{err}");
        assert!(err.contains("connection refused"), "要带上原始原因：{err}");
    }

    #[test]
    fn phone_forward_failure_is_logged_and_probe_is_not_consulted() {
        // 转发就没建起来时，探测结果无关紧要（调用方传 Ok），仍必须出一条带端口号的日志。
        let err = phone_endpoint_result("SERIAL9", 35601, false, Ok(())).unwrap_err();
        assert!(err.contains("SERIAL9"), "{err}");
        assert!(err.contains("35601"), "要带上本机转发端口：{err}");
        assert!(err.contains("5600"), "要带上手机侧端口：{err}");
        assert!(!err.contains("打开 ActivityWatch"), "转发失败不该让用户去开 App：{err}");
    }

    // ---- 分页取事件：真机实测暴露的丢数据缺陷 ----
    //
    // 手机桶 50688 条事件、近 30 天 11147 条，旧代码一页 limit=5000 拉倒，
    // 游标却推到这一页的 max id：页外的 185 行 / 5 整天 / 58394 秒永久拉不回来。
    // 下面这个假服务器照 aw-server-rust v0.14 的实测契约实现：
    // 按时间倒序、`end` 闭区间（传某条的 ts，那条自己也回来）、`limit` 截最新一页。

    fn iso_at(day: i64, sec: i64, ms: i64) -> String {
        format!(
            "{}T{:02}:{:02}:{:02}.{:03}Z",
            crate::model::epoch_day_to_iso(day),
            sec / 3600,
            (sec % 3600) / 60,
            sec % 60,
            ms
        )
    }

    fn raw(id: i64, ts: &str) -> RawEvent {
        RawEvent {
            id,
            timestamp: ts.to_string(),
            duration: 1.0,
            data: serde_json::json!({"app": "X"}),
        }
    }

    /// store 必须按时间倒序（和真服务器一致）。这条前提由夹具自己保证：
    /// 第一版 tie 夹具把 id5 排在了比它旧的 id6 后面，红的是夹具不是实现。
    fn fake_page(store: &[(i64, String)], end: Option<&str>, limit: usize) -> Vec<RawEvent> {
        debug_assert!(
            store.windows(2).all(|w| w[0].1 >= w[1].1),
            "假服务器的 store 必须按时间倒序"
        );
        let bound = end.and_then(parse_iso_ms);
        store
            .iter()
            .filter(|(_, ts)| match bound {
                Some(b) => parse_iso_ms(ts).map(|t| t <= b).unwrap_or(true),
                None => true,
            })
            .take(limit)
            .map(|(id, ts)| raw(*id, ts))
            .collect()
    }

    fn ids(events: &[RawEvent]) -> Vec<i64> {
        let mut v: Vec<i64> = events.iter().map(|e| e.id).collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn paging_reads_every_event_back_to_the_cursor() {
        // 12 条事件、每页 5 条、游标停在 4：必须读回 5..=12 共 8 条，而不是最新 5 条。
        let day = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let store: Vec<(i64, String)> = (1..=12)
            .rev()
            .map(|id| (id, iso_at(day, id * 60, 0)))
            .collect();
        let mut ends: Vec<Option<String>> = Vec::new();
        let (events, complete) = collect_pages(
            |end| {
                ends.push(end.map(|s| s.to_string()));
                Ok(fake_page(&store, end, 5))
            },
            &|ev: &RawEvent| ev.id <= 4,
            5,
            40,
        )
        .unwrap();
        assert!(complete, "读到游标了就该算读全");
        // collect_pages 负责「读回到边界」，边界那条本身也会带回来；
        // 丢弃 id <= cursor 是 pull_endpoint 聚合循环的活，不在这一层。
        let got = ids(&events);
        for id in 5..=12 {
            assert!(got.contains(&id), "游标之后的事件一条都不能少，缺了 {id}：{got:?}");
        }
        assert_eq!(got.first().copied(), Some(4), "要一直翻到游标那条为止");
        assert_eq!(got.len(), 9, "不许有重复 id：{got:?}");
        assert!(ends.len() >= 2, "一页装不下就必须翻第二页：{ends:?}");
        assert!(ends[0].is_none(), "第一页不带 end，从最新开始");
    }

    #[test]
    fn first_pull_pages_back_to_the_lookback_boundary() {
        // 40 天的事件、每页 5 条、回溯 30 天：要翻过边界才算读全，
        // 但不能把 40 天整库都吞下来。
        let today = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let now_ms = parse_iso_ms(&iso_at(today, 12 * 3600, 0)).unwrap();
        let lookback_ms = 30 * 86_400_000;
        let store: Vec<(i64, String)> = (0..40)
            .map(|i| {
                let day = today - i;
                (1000 - i, iso_at(day, 12 * 3600, 0))
            })
            .collect();
        let mut calls = 0usize;
        let (events, complete) = collect_pages(
            |end| {
                calls += 1;
                Ok(fake_page(&store, end, 5))
            },
            &|ev: &RawEvent| {
                parse_iso_ms(&ev.timestamp)
                    .map(|t| now_ms - t > lookback_ms)
                    .unwrap_or(false)
            },
            5,
            40,
        )
        .unwrap();
        assert!(complete);
        let oldest = events
            .iter()
            .filter_map(|e| parse_iso_ms(&e.timestamp))
            .min()
            .unwrap();
        assert!(
            now_ms - oldest > lookback_ms,
            "必须翻过回溯边界，否则边界那几天就是静默丢的"
        );
        assert!(events.len() < 40, "不该把整库 40 天都读下来：{}", events.len());
        assert!(calls >= 7, "30 天 × 每天 1 条 / 每页 5 条，至少 7 页：{calls}");
    }

    #[test]
    fn same_millisecond_siblings_survive_the_inclusive_end_bound() {
        // 8/7/6 三条同一个毫秒，页大小 4：第一页只带到 8、7，
        // 第二页用闭区间 end 会把 8、7 再带回来，同时补上 6。
        // 减 1ms 跳过会丢 6；不去重会把 8、7 累计两次。
        let day = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let tie = iso_at(day, 3 * 3600, 500);
        let store = vec![
            (10, iso_at(day, 5 * 3600, 0)),
            (9, iso_at(day, 4 * 3600, 0)),
            (8, tie.clone()),
            (7, tie.clone()),
            (6, tie.clone()),
            (5, iso_at(day, 2 * 3600, 0)),
            (4, iso_at(day, 3600, 0)),
        ];
        let (events, complete) =
            collect_pages(|end| Ok(fake_page(&store, end, 4)), &|ev| ev.id <= 4, 4, 40)
                .unwrap();
        assert!(complete);
        let got = ids(&events);
        let mut want = vec![4, 5, 6, 7, 8, 9, 10];
        want.sort_unstable();
        assert_eq!(got, want, "同毫秒的兄弟一条都不能少，也一条都不能重");
        assert_eq!(
            events.len(),
            got.len(),
            "返回里不许有重复 id（merge 是累加，重复就是双计）"
        );
    }

    #[test]
    fn page_cap_reports_incomplete_instead_of_silently_truncating() {
        // 无限流：每页都是满页且全是新 id，撞 max_pages 必须报 false，
        // 调用方据此出 warn，而不是假装同步完了。
        let day = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let mut next = 10_000i64;
        let (events, complete) = collect_pages(
            |_| {
                let page = (0..2)
                    .map(|_| {
                        next -= 1;
                        raw(next, &iso_at(day, 3600, 0))
                    })
                    .collect();
                Ok(page)
            },
            &|_| false,
            2,
            3,
        )
        .unwrap();
        assert!(!complete, "撞页数上限必须报读不全");
        assert_eq!(events.len(), 6, "3 页 × 2 条");
    }

    #[test]
    fn stalled_page_reports_incomplete_and_does_not_duplicate() {
        // 同毫秒事件数超过一页时 end 推不动，第二页全是见过的 id：
        // 必须停下来报 false，不能死循环，也不能把重复 id 塞进结果。
        let day = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let tie = iso_at(day, 3600, 0);
        let store = vec![(3, tie.clone()), (2, tie.clone()), (1, tie)];
        let mut calls = 0usize;
        let (events, complete) = collect_pages(
            |end| {
                calls += 1;
                Ok(fake_page(&store, end, 2))
            },
            &|_| false,
            2,
            40,
        )
        .unwrap();
        assert!(!complete);
        assert_eq!(calls, 2, "翻不动就该立刻停，别耗满 40 页");
        assert_eq!(ids(&events), vec![2, 3]);
    }

    #[test]
    fn events_url_keeps_submillisecond_precision_and_escapes_plus() {
        assert_eq!(
            events_url("http://h:1", "b", 5000, None),
            "http://h:1/api/0/buckets/b/events?limit=5000"
        );
        // 服务器给的时间串原样透传（微秒精度不能丢），只转义时区里的 `+`。
        assert_eq!(
            events_url("http://h:1", "b", 5000, Some("2026-11-09T07:30:30.255123+00:00")),
            "http://h:1/api/0/buckets/b/events?limit=5000&end=2026-11-09T07:30:30.255123%2B00:00"
        );
    }

    // ---- 手机事件 → 夜间空档（手机没有 afkstatus 桶） ----

    /// 本地时刻 → UTC 毫秒（模型固定按东八区聚合）。
    fn local_ms(day: i64, hour: i64, minute: i64) -> i64 {
        (day * 86_400 + hour * 3_600 + minute * 60 - crate::model::LOCAL_UTC_OFFSET_SECS) * 1000
    }

    #[test]
    fn phone_idle_takes_last_use_to_first_morning_use() {
        let day = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let activity = vec![
            // 昨晚 22:50–23:00 最后一次用手机
            (local_ms(day, 22, 50), local_ms(day, 23, 0)),
            // 今早 07:00–07:05 第一次用手机
            (local_ms(day + 1, 7, 0), local_ms(day + 1, 7, 5)),
        ];
        let screens = phone_idle_screens("SERIAL9", activity);
        assert_eq!(screens.len(), 1);
        let s = &screens[0];
        assert_eq!(s.kind, "phone-idle");
        assert_eq!(s.source, "SERIAL9");
        assert_eq!(s.day, day + 1, "区间归到醒来的那天");
        assert_eq!(s.start_ms, local_ms(day, 23, 0));
        assert_eq!(s.end_ms, local_ms(day + 1, 7, 0));
        assert_eq!(s.sleep_source_label(), "手机未用");
    }

    #[test]
    fn phone_idle_ignores_daytime_no_phone_gaps() {
        // 上午在电脑前没摸手机：07:05 → 12:00 有近 5 小时空档，但终点/起点都不在夜里。
        let day = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let activity = vec![
            (local_ms(day, 7, 0), local_ms(day, 7, 5)),
            (local_ms(day, 12, 0), local_ms(day, 12, 5)),
        ];
        assert!(phone_idle_screens("SERIAL9", activity).is_empty());
    }

    #[test]
    fn phone_idle_merges_brief_app_switch_gaps_and_picks_the_morning_gap() {
        let day = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let activity = vec![
            // 睡前用手机：中间隔 1 分钟，应合并成一段。
            (local_ms(day, 22, 0), local_ms(day, 22, 1)),
            (local_ms(day, 22, 2), local_ms(day, 22, 3)),
            // 凌晨 03:00 看了 1 分钟手机：前半段 22:03–03:00 终点太早被排除，
            // 应选中 03:01–07:00 这段（终点在早上）。
            (local_ms(day + 1, 3, 0), local_ms(day + 1, 3, 1)),
            (local_ms(day + 1, 7, 0), local_ms(day + 1, 7, 1)),
        ];
        let screens = phone_idle_screens("SERIAL9", activity);
        assert_eq!(screens.len(), 1);
        assert_eq!(screens[0].start_ms, local_ms(day + 1, 3, 1));
        assert_eq!(screens[0].end_ms, local_ms(day + 1, 7, 0));
    }

    #[test]
    fn phone_idle_ignores_too_short_night_gaps() {
        // 23:00 → 01:00 只有 2 小时，不够「睡着」的门槛。
        let day = crate::model::ymd_to_epoch_day(2026, 11, 9);
        let activity = vec![
            (local_ms(day, 22, 50), local_ms(day, 23, 0)),
            (local_ms(day + 1, 1, 0), local_ms(day + 1, 1, 5)),
        ];
        assert!(phone_idle_screens("SERIAL9", activity).is_empty());
    }

    /// 真机取证门（默认 ignore，只手动跑）：
    /// `AW_PROBE_BASE=http://127.0.0.1:35600 cargo test --offline real_device -- --ignored --nocapture`
    ///
    /// 跑的是**真代码** `fetch_events_back_to` / `pull_endpoint`，打的是真手机内嵌
    /// aw-server（经 adb forward）。只读不写：AW_TX 在测试进程里是 None，
    /// CURSOR_HINT 显式清空，所以既不推进真游标也不往 hub 的 state.json 落一行。
    ///
    /// 硬门是「分页读回的近 30 天事件数 == 服务器自己说的近 30 天事件数」。
    /// 这正是 EVENTS_LIMIT=5000 截断缺陷的签名：旧代码这条必红（11147 vs 5000）。
    #[test]
    #[ignore = "需要真机 adb forward；只读不写"]
    fn real_device_paged_pull_covers_the_whole_lookback_window() {
        let Ok(base) = std::env::var("AW_PROBE_BASE") else {
            eprintln!("跳过：未设 AW_PROBE_BASE");
            return;
        };
        CURSOR_HINT.lock().unwrap().clear();
        let buckets = fetch_buckets(&base).expect("手机 aw-server 要在线（先在手机上打开 ActivityWatch）");
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let lookback_ms = FIRST_PULL_LOOKBACK_DAYS * 86_400_000;
        let in_window = |ev: &RawEvent| {
            parse_iso_ms(&ev.timestamp)
                .map(|t| now_ms - t <= lookback_ms)
                .unwrap_or(false)
        };
        let too_old = |ev: &RawEvent| !in_window(ev);

        let mut checked = 0;
        for b in buckets.iter().filter(|b| b.kind == "currentwindow") {
            // 真值：一次要全量。aw-server-rust 的 limit 是 i64，`-1` 才是「不限」，
            // 所以这里不走 events_url（它的 limit 是 usize）。
            let url = format!("{base}/api/0/buckets/{}/events?limit=-1", b.id);
            let body = ureq::get(&url)
                .timeout(Duration::from_secs(60))
                .call()
                .expect("全量取回")
                .into_string()
                .unwrap();
            let all: Vec<RawEvent> = serde_json::from_str(&body).unwrap();
            let truth = all.iter().filter(|e| in_window(e)).count();
            let (paged, complete) =
                fetch_events_back_to(&base, &b.id, &too_old).expect("分页取回");
            let got = paged.iter().filter(|e| in_window(e)).count();
            eprintln!(
                "[真机] 桶 {}：全库 {} 条，近 {} 天真值 {} 条，分页读回 {} 条（窗口内 {}），complete={}",
                b.id, all.len(), FIRST_PULL_LOOKBACK_DAYS, truth, paged.len(), got, complete
            );
            assert!(complete, "没撞页数上限就该读全");
            assert_eq!(got, truth, "分页读回的近 30 天事件数必须等于服务器真值，少一条就是永久丢");
            assert!(truth > 0, "夹具自证：窗口里本来得有数据，否则这条门是空跑");
            checked += 1;
        }
        assert!(checked > 0, "手机得有 currentwindow 桶");

        // 真聚合路径也跑一遍，只打印不落盘。
        let ep = Endpoint { source: "probe".into(), base: base.clone(), usage: true };
        let (rows, cursors, _screens) = pull_endpoint(&ep).expect("pull_endpoint");
        let days: std::collections::HashSet<i64> = rows.iter().map(|r| r.day).collect();
        let secs: i64 = rows.iter().map(|r| r.active_sec).sum();
        eprintln!(
            "[真机] pull_endpoint：{} 行 / {} 天 / {} 秒（{}）；游标 {:?}",
            rows.len(), days.len(), secs,
            AppUsage::duration_label(secs),
            cursors.iter().map(|c| (&c.bucket, c.last_id)).collect::<Vec<_>>()
        );
        assert!(!rows.is_empty(), "窗口里有事件就该聚合出行");
    }
}
