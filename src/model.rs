//! 共享数据模型与归一化数据结构。
//!
//! 两个数据源（手环应用 shouhuan、健身应用 gymbuddy）的数据被拉取到本机后，
//! 统一归一化成这里的类型，并存入 [`AppModel`]（GPUI 的 Model），由 UI 读取展示。

use serde::{Deserialize, Serialize};

/// gymbuddy 的一条训练记录（对应 `fitness_records_v5.records[]`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct GymRecord {
    pub id: String,
    pub date: String, // yyyy-MM-dd（训练日口径）
    pub t: Option<String>,
    pub src: Option<String>,
    pub ts: Option<i64>,
    pub part: Option<String>,
    pub action: Option<String>,
    pub rest: Option<i64>,
    pub reps: Option<i64>,
    pub weight: Option<f64>,
    pub note: Option<String>,
}

/// gymbuddy 的一篇笔记（对应 `fitness_notes_v1[]`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct GymNote {
    pub id: String,
    pub content: String,
    pub pinned: Option<bool>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
}

/// 一晚睡眠（shouhuan `sleep_history` 中的 `SleepNightRecord`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SleepNight {
    pub epoch_day: i64, // 醒来那天的 LocalDate.toEpochDay()
    pub total_minutes: i64,
    pub score: i64,
    pub bed_minutes: i64,
    pub wake_minutes: i64,
    pub deep_minutes: i64,
    pub light_minutes: i64,
    pub rem_minutes: i64,
    pub awake_minutes: i64,
}

/// 一条心率样本（shouhuan `heart_rate_series` 中的 `HeartRateSample`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct HrSample {
    pub at_millis: i64,
    pub bpm: i64,
}

/// 一次心率测量（shouhuan `measure_history` 或 `ppg_measure_history`）。
///
/// `source` 是逐条来源标记："band" = 手环 BLE，"phone_ppg" = 手机闪光灯 PPG，
/// `None` = 老数据（那时还没有来源字段，按手环处理）。刻意用 `Option` +
/// `#[serde(default)]`：旧 `state.json` 和旧手机端推来的 JSON 里没有这两个键，
/// 若做成必填，`store::load()` 解析失败会静默回退到 `AppModel::new()`，
/// 等于把用户全部历史清掉。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Measure {
    pub bpm: i64,
    pub finished_at_millis: i64,
    pub duration_sec: i64,
    #[serde(default)]
    pub source: Option<String>,
    /// PPG 的信号质量 0–100；手环记录没有这个字段。
    #[serde(default)]
    pub quality: Option<i64>,
}

impl Measure {
    /// 归一化来源：`None`（老数据）一律按手环算。
    pub fn source_id(&self) -> &str {
        self.source.as_deref().unwrap_or("band")
    }

    pub fn source_label(&self) -> &'static str {
        if self.source_id() == "phone_ppg" {
            "手机闪光灯"
        } else {
            "手环"
        }
    }

    /// 去重键必须带上来源：手环和手机是两条独立测量流，恰好同一毫秒结束时
    /// 不该互相吞掉，`merge_by_id` 又是「existing 优先」，先到的会永久占住键。
    pub fn dedup_key(&self) -> String {
        format!("{}|{}", self.finished_at_millis, self.source_id())
    }
}

/// 一次同步/连接操作的日志条目。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LogEntry {
    pub at: String,
    pub level: String, // "info" | "ok" | "warn" | "error"
    pub msg: String,
}

/// 局域网中发现的设备（手机端手环 / gymbuddy 应用）。
/// 属于运行时状态，不随 state.json 持久化（IP 会变）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Peer {
    pub alias: String,
    pub fingerprint: String,
    pub device_type: String, // "phone" 等
    pub ip: String,
    pub port: u16,
    pub last_seen: i64, // 最近发现时间（Unix 秒）
}

/// 应用全局状态（GPUI Model）。UI 读取它来渲染，后台同步线程更新它。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppModel {
    // ---- 配置 ----
    pub phone_ip: String,        // 手机 WiFi 调试地址，如 192.168.1.20
    pub adb_path: String,        // 检测到的 adb 可执行文件路径
    #[serde(default)]
    pub auto_start: bool,        // 是否开机自启（写入 Windows 注册表 Run 键）
    // ---- 局域网同步（LAN，参考 LocalSend 发现 + Quire 伴随服务器）----
    #[serde(default)]
    pub lan_enabled: bool,       // 桌面 HTTP 服务是否运行中
    #[serde(default)]
    pub lan_port: u16,           // 桌面 HTTP 服务端口（手环 app 推送目标）
    #[serde(skip)]
    pub peers: Vec<Peer>,        // 局域网内发现到的设备（运行时状态，不持久化）
    // ---- 连接 / 同步状态 ----
    pub connected: bool,
    pub last_sync_at: Option<String>,
    pub status: String,
    pub log: Vec<LogEntry>,
    // ---- gymbuddy 数据 ----
    pub records: Vec<GymRecord>,
    pub notes: Vec<GymNote>,
    pub hiit_sessions: Vec<serde_json::Value>,
    pub stair_sessions: Vec<serde_json::Value>,
    // ---- shouhuan（手环）数据 ----
    pub sleeps: Vec<SleepNight>,
    pub hr_samples: Vec<HrSample>,
    pub measures: Vec<Measure>,
    pub device_name: Option<String>,
    pub device_mac: Option<String>,
}

impl AppModel {
    pub fn new() -> Self {
        AppModel {
            phone_ip: String::new(),
            adb_path: String::new(),
            auto_start: false,
            lan_enabled: false,
            lan_port: crate::lan::DEFAULT_HTTP_PORT,
            peers: Vec::new(),
            connected: false,
            last_sync_at: None,
            status: "未连接".to_string(),
            log: Vec::new(),
            records: Vec::new(),
            notes: Vec::new(),
            hiit_sessions: Vec::new(),
            stair_sessions: Vec::new(),
            sleeps: Vec::new(),
            hr_samples: Vec::new(),
            measures: Vec::new(),
            device_name: None,
            device_mac: None,
        }
    }

    pub fn log(&mut self, level: &str, msg: impl Into<String>) {
        let at = now_string();
        let msg = msg.into();
        self.log.push(LogEntry {
            at,
            level: level.to_string(),
            msg,
        });
        // 只保留最近 200 条，避免无限增长
        if self.log.len() > 200 {
            let drop = self.log.len() - 200;
            self.log.drain(0..drop);
        }
    }

    pub fn set_status(&mut self, s: impl Into<String>) {
        self.status = s.into();
    }

    /// 合并 gymbuddy 拉取结果，按 id 去重。
    pub fn merge_gymbuddy(
        &mut self,
        records: Vec<GymRecord>,
        notes: Vec<GymNote>,
        hiit: Vec<serde_json::Value>,
        stair: Vec<serde_json::Value>,
    ) {
        merge_by_id(&mut self.records, records, |r| r.id.clone());
        merge_by_id(&mut self.notes, notes, |n| n.id.clone());
        merge_sessions(&mut self.hiit_sessions, hiit);
        merge_sessions(&mut self.stair_sessions, stair);
    }

    /// 合并 shouhuan 拉取结果，按稳定键去重（幂等）。
    pub fn merge_shouhuan(
        &mut self,
        sleeps: Vec<SleepNight>,
        hr: Vec<HrSample>,
        measures: Vec<Measure>,
        device_name: Option<String>,
        device_mac: Option<String>,
    ) {
        // 睡眠按 epoch_day 去重，保留时长更长的一条（与 shouhuan 的幂等口径一致）
        for s in sleeps {
            if let Some(existing) = self.sleeps.iter_mut().find(|e| e.epoch_day == s.epoch_day) {
                if s.total_minutes > existing.total_minutes {
                    *existing = s;
                }
            } else {
                self.sleeps.push(s);
            }
        }
        merge_by_id(&mut self.hr_samples, hr, |h| h.at_millis.to_string());
        merge_by_id(&mut self.measures, measures, |m| m.dedup_key());
        if device_name.is_some() {
            self.device_name = device_name;
        }
        if device_mac.is_some() {
            self.device_mac = device_mac;
        }
    }
}

/// 按某个稳定键去重合并：existing 优先（保留旧值），新增的不覆盖已有的同键项。
fn merge_by_id<T, F>(target: &mut Vec<T>, incoming: Vec<T>, key: F)
where
    T: Clone,
    F: Fn(&T) -> String,
{
    let mut seen: std::collections::HashSet<String> =
        target.iter().map(|x| key(x)).collect();
    for item in incoming {
        let k = key(&item);
        if seen.insert(k) {
            target.push(item);
        }
    }
}

/// hiit / stair 的 session 没有稳定 id，按 (date,t) 去重，兜底按整条 JSON 文本。
fn merge_sessions(target: &mut Vec<serde_json::Value>, incoming: Vec<serde_json::Value>) {
    let mut seen: std::collections::HashSet<String> = target
        .iter()
        .map(|v| session_key(v))
        .collect();
    for item in incoming {
        let k = session_key(&item);
        if seen.insert(k) {
            target.push(item);
        }
    }
}

fn session_key(v: &serde_json::Value) -> String {
    let date = v.get("date").and_then(|x| x.as_str()).unwrap_or("");
    let t = v.get("t").and_then(|x| x.as_str()).unwrap_or("");
    if !date.is_empty() || !t.is_empty() {
        format!("{date}|{t}")
    } else {
        v.to_string()
    }
}

/// 当前本地时间，格式 `MM-DD HH:MM:SS`，用于日志与同步时间展示。
pub fn now_string() -> String {
    // 不引入 chrono，用 std 简单格式化
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (h, m, s, mo, d) = epoch_to_hms(secs);
    format!("{mo:02}-{d:02} {h:02}:{m:02}:{s:02}")
}

/// 把 Unix 秒换算成 UTC 的 月/日/时/分/秒（展示用，足够）。
/// `pub` 是因为 UI 的测量记录列表也要把 `finished_at_millis` 格式化成时间。
pub fn epoch_to_hms(secs: i64) -> (i64, i64, i64, i64, i64) {
    // 简化：用 1970 起的日数估算，仅用于日志展示，不要求时区精确
    let days = secs / 86400;
    let mut y = 1970i64;
    let mut rem = days;
    loop {
        let leap = if is_leap(y) { 366 } else { 365 };
        if rem < leap {
            break;
        }
        rem -= leap;
        y += 1;
    }
    let month_days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut mo = 1;
    let mut d = rem;
    let md = if is_leap(y) {
        let mut v = month_days;
        v[1] = 29;
        v
    } else {
        month_days
    };
    while d >= md[(mo - 1) as usize] {
        d -= md[(mo - 1) as usize];
        mo += 1;
    }
    let h = (secs % 86400) / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    (h, m, s, mo, d + 1)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str) -> GymRecord {
        GymRecord {
            id: id.into(),
            date: "2024-01-01".into(),
            ..Default::default()
        }
    }
    fn note(id: &str) -> GymNote {
        GymNote {
            id: id.into(),
            content: "x".into(),
            ..Default::default()
        }
    }
    fn sleep(day: i64, mins: i64) -> SleepNight {
        SleepNight {
            epoch_day: day,
            total_minutes: mins,
            ..Default::default()
        }
    }
    fn hr(at: i64, bpm: i64) -> HrSample {
        HrSample { at_millis: at, bpm }
    }
    fn measure(at: i64, source: Option<&str>) -> Measure {
        Measure {
            bpm: 72,
            finished_at_millis: at,
            duration_sec: 20,
            source: source.map(|s| s.to_string()),
            quality: None,
        }
    }

    #[test]
    fn merge_gymbuddy_dedups_by_id() {
        let mut m = AppModel::new();
        m.merge_gymbuddy(vec![rec("r1"), rec("r2")], vec![note("n1")], vec![], vec![]);
        assert_eq!(m.records.len(), 2);
        assert_eq!(m.notes.len(), 1);
        // 重复 id 不应增加
        m.merge_gymbuddy(vec![rec("r1"), rec("r3")], vec![note("n1"), note("n2")], vec![], vec![]);
        assert_eq!(m.records.len(), 3); // r1,r2,r3
        assert_eq!(m.notes.len(), 2); // n1,n2
    }

    #[test]
    fn merge_gymbuddy_sessions_dedup_by_date_t() {
        let mut m = AppModel::new();
        let s1: serde_json::Value = serde_json::json!({"date":"2024-01-02","t":"08:00"});
        let s2: serde_json::Value = serde_json::json!({"date":"2024-01-02","t":"08:00"}); // 重复
        let s3: serde_json::Value = serde_json::json!({"date":"2024-01-02","t":"09:00"});
        m.merge_gymbuddy(vec![], vec![], vec![s1.clone(), s2.clone()], vec![]);
        assert_eq!(m.hiit_sessions.len(), 1);
        m.merge_gymbuddy(vec![], vec![], vec![s3.clone()], vec![]);
        assert_eq!(m.hiit_sessions.len(), 2);
    }

    #[test]
    fn merge_shouhuan_sleeps_keep_longer_by_epoch_day() {
        let mut m = AppModel::new();
        m.merge_shouhuan(vec![sleep(1, 400), sleep(2, 300)], vec![], vec![], None, None);
        assert_eq!(m.sleeps.len(), 2);
        // 同一 epoch_day=1 但更短，不应覆盖
        m.merge_shouhuan(vec![sleep(1, 200)], vec![], vec![], None, None);
        assert_eq!(m.sleeps.len(), 2);
        assert_eq!(m.sleeps.iter().find(|s| s.epoch_day == 1).unwrap().total_minutes, 400);
        // 同一 epoch_day=1 但更长，应覆盖
        m.merge_shouhuan(vec![sleep(1, 500)], vec![], vec![], None, None);
        assert_eq!(m.sleeps.len(), 2);
        assert_eq!(m.sleeps.iter().find(|s| s.epoch_day == 1).unwrap().total_minutes, 500);
    }

    #[test]
    fn merge_shouhuan_hr_dedups_by_at_millis() {
        let mut m = AppModel::new();
        m.merge_shouhuan(vec![], vec![hr(1000, 70), hr(2000, 80)], vec![], None, None);
        assert_eq!(m.hr_samples.len(), 2);
        m.merge_shouhuan(vec![], vec![hr(1000, 71)], vec![], None, None); // 重复 at
        assert_eq!(m.hr_samples.len(), 2);
    }

    #[test]
    fn merge_shouhuan_measures_keep_both_sources_on_same_millis() {
        let mut m = AppModel::new();
        m.merge_shouhuan(vec![], vec![], vec![measure(1000, Some("band"))], None, None);
        // 手环和手机闪光灯恰好同一毫秒完成：两条都该留下
        m.merge_shouhuan(vec![], vec![], vec![measure(1000, Some("phone_ppg"))], None, None);
        assert_eq!(m.measures.len(), 2);
        // 同一来源同一时刻仍要去重
        m.merge_shouhuan(vec![], vec![], vec![measure(1000, Some("band"))], None, None);
        assert_eq!(m.measures.len(), 2);
        // 老数据（source=None）与 band 是同一个键，也不该重复
        m.merge_shouhuan(vec![], vec![], vec![measure(1000, None)], None, None);
        assert_eq!(m.measures.len(), 2);
    }

    #[test]
    fn legacy_measure_json_without_source_deserializes_as_band() {
        let raw = r#"{"bpm":80,"finished_at_millis":1700000000000,"duration_sec":30}"#;
        let m: Measure = serde_json::from_str(raw).unwrap();
        assert_eq!(m.source, None);
        assert_eq!(m.quality, None);
        assert_eq!(m.source_id(), "band");
        assert_eq!(m.source_label(), "手环");
    }

    #[test]
    fn merge_shouhuan_device_name_overwrite_when_some() {
        let mut m = AppModel::new();
        m.merge_shouhuan(vec![], vec![], vec![], Some("Band A".into()), Some("MAC1".into()));
        assert_eq!(m.device_name.as_deref(), Some("Band A"));
        assert_eq!(m.device_mac.as_deref(), Some("MAC1"));
        // None 不覆盖已有值
        m.merge_shouhuan(vec![], vec![], vec![], None, None);
        assert_eq!(m.device_name.as_deref(), Some("Band A"));
        // 新的 Some 覆盖
        m.merge_shouhuan(vec![], vec![], vec![], Some("Band B".into()), None);
        assert_eq!(m.device_name.as_deref(), Some("Band B"));
    }

    #[test]
    fn log_keeps_recent_200_entries() {
        let mut m = AppModel::new();
        for i in 0..250 {
            m.log("info", format!("line {i}"));
        }
        assert_eq!(m.log.len(), 200);
        // 最旧的两批应被丢弃，保留最新 200 条
        assert_eq!(m.log[0].msg, "line 50");
        assert_eq!(m.log[199].msg, "line 249");
    }
}

