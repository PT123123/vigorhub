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

impl SleepNight {
    /// 睡眠总时长（小时）。界面一律用小时，不再直接展示分钟数。
    pub fn hours(&self) -> f32 {
        self.total_minutes as f32 / 60.0
    }

    /// `7.8 小时` / `8 小时`（整数小时不带多余小数点）。
    pub fn hours_label(&self) -> String {
        let h = self.hours();
        if (h - h.round()).abs() < 0.05 {
            format!("{:.0} 小时", h)
        } else {
            format!("{h:.1} 小时")
        }
    }

    /// 分钟偏移 → `HH:MM`。手机端存的是「当天第几分钟」（时刻），不是时长；
    /// 可能超过 1440 或为负（跨天写法），用 rem_euclid 归一到一天内。
    pub fn clock(minutes: i64) -> String {
        let m = minutes.rem_euclid(1440);
        format!("{:02}:{:02}", m / 60, m % 60)
    }

    pub fn bed_clock(&self) -> String {
        Self::clock(self.bed_minutes)
    }

    pub fn wake_clock(&self) -> String {
        Self::clock(self.wake_minutes)
    }

    /// 入睡是否落在「醒来日」的前一天：典型情况是 23:10 → 07:00，
    /// 手机端给的 bed_minutes(1390) 大于 wake_minutes(420)。
    fn bed_day_delta(&self) -> i64 {
        if self.bed_minutes > self.wake_minutes {
            -1
        } else {
            0
        }
    }

    /// 旧数据可能没有记录入睡/醒来时刻，此时不要显示成假的 `00:00 → 00:00`。
    pub fn has_clock_range(&self) -> bool {
        (self.bed_minutes != 0 || self.wake_minutes != 0)
            && self.bed_minutes != self.wake_minutes
    }

    pub fn bed_date(&self) -> String {
        epoch_day_to_date(self.epoch_day + self.bed_day_delta())
    }

    pub fn wake_date(&self) -> String {
        epoch_day_to_date(self.epoch_day)
    }

    /// `11-06 23:10 → 11-07 07:00`，日期 + 时刻一起给出，跨天一眼可见。
    pub fn range_label(&self) -> String {
        if !self.has_clock_range() {
            return "起止时刻未记录".to_string();
        }
        format!(
            "{} {} → {} {}",
            self.bed_date(),
            self.bed_clock(),
            self.wake_date(),
            self.wake_clock()
        )
    }

    /// 单个睡眠阶段的小时数，用于分布视图（深睡 / 浅睡 / REM / 清醒）。
    pub fn stage_hours(minutes: i64) -> f32 {
        minutes as f32 / 60.0
    }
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

/// 应用使用数据（ActivityWatch 接入）。
///
/// 存**聚合结果**而不是原始事件：每条 = 某天 × 某来源 × 某应用的有效使用秒数
/// （已用 AFK 时段裁剪，即「人真正在用」的时间）。手机/桌面两个来源都归到这里，
/// `source` 取 "desktop"（本机使用数据，aw-qtui 推送，见 `lan.rs::AwData`）
/// 或 adb 设备序列号（手机 AW，见 `src/aw.rs`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AppUsage {
    /// 本地时区（东八区）的 epochDay。AW 事件时间戳是 UTC，转本地日再聚合。
    pub day: i64,
    pub source: String,
    pub app: String,
    pub active_sec: i64,
}

impl AppUsage {
    pub fn key(&self) -> (i64, &str, &str) {
        (self.day, self.source.as_str(), self.app.as_str())
    }

    /// `3.5 小时` / `45 分钟`（不足一小时用分钟，与睡眠口径一致）。
    pub fn duration_label(sec: i64) -> String {
        if sec >= 3600 {
            let h = sec as f32 / 3600.0;
            if (h - h.round()).abs() < 0.05 {
                format!("{h:.0} 小时")
            } else {
                format!("{h:.1} 小时")
            }
        } else {
            format!("{} 分钟", sec / 60)
        }
    }
}

/// 某天「没在用设备」的最长区间，用来推算睡眠。
///
/// 两种口径：
/// - `kind = "afk"`：ActivityWatch `afkstatus` 里的电脑熄屏段；
/// - `kind = "phone-idle"`：手机 `currentwindow` 事件之间的夜间空档
///   （手机 AW 没有 afk 桶，用「最后一次用手机 → 早上第一次用手机」来算）。
///
/// 手环睡眠不一定准，这里用这段区间交叉验证。`day` 是醒来那天（区间结束日），
/// 与手环 `SleepNight.epoch_day` 同口径。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScreenDay {
    pub day: i64,
    pub source: String,
    /// 屏幕熄灭区间开始（UTC 毫秒）。
    pub start_ms: i64,
    /// 屏幕熄灭区间结束，近似醒来时间。
    pub end_ms: i64,
    /// 推算口径：`"afk"` = 电脑熄屏 / 人离开，`"phone-idle"` = 手机应用使用之间的
    /// 夜间空档。老 `state.json` 没有这个键，空串按 `"afk"` 处理。
    pub kind: String,
}

impl ScreenDay {
    /// 钟面悬停文案里的来源标签，明确这段区间是靠什么推出来的。
    pub fn sleep_source_label(&self) -> &'static str {
        match self.kind.as_str() {
            "phone-idle" => "手机未用",
            "afk" | "" => "电脑熄屏",
            _ => "屏幕推算",
        }
    }
}

/// ActivityWatch 桶的拉取游标：每个桶只聚合 `id` 大于游标的新事件，
/// 保证重复拉取幂等（不重复累计时长）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AwCursor {
    pub bucket: String,
    pub last_id: i64,
}

/// 一条日志条目。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LogEntry {
    pub at: String,
    pub level: String, // "info" | "ok" | "warn" | "error"
    pub msg: String,
}

/// 局域网中发现的设备（手环保姆 / gymbuddy / aw-qtui 的 ActivityWatch 伴随服务）。
/// 属于运行时状态，不随 state.json 持久化（IP 会变）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Peer {
    pub alias: String,
    pub fingerprint: String,
    pub device_type: String, // "phone" | "aw" | "desktop"
    pub ip: String,
    pub port: u16,
    pub last_seen: i64, // 最近发现时间（Unix 秒）
}

impl Peer {
    /// 设备列表里那一列的人话标签。协议值（`phone` / `aw`）只活在报文和
    /// `device_type` 字段里，界面上直接打印它用户看不懂这是什么东西。
    /// 未知类型原样返回：以后局域网里加了新种类，至少还能看见它自称什么。
    pub fn device_type_label(&self) -> &str {
        match self.device_type.as_str() {
            "phone" => "手机",
            "aw" => "电脑使用",
            "desktop" => "VigorHub",
            other => other,
        }
    }
}

/// 应用全局状态（GPUI Model）。UI 读取它来渲染，后台同步线程更新它。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppModel {
    // ---- 配置 ----
    pub phone_ip: String,        // 手机 WiFi 调试地址，如 192.0.2.20（文档示例网段）
    pub adb_path: String,        // 检测到的 adb 可执行文件路径
    #[serde(default)]
    pub auto_start: bool,        // 是否开机自启（写入 Windows 注册表 Run 键）
    /// 用户是否显式设置过「开机自启」。首次运行（老 state.json 没有该键）默认为
    /// false，程序会自动开启自启；用户一旦手动开关过就置 true，此后不再自动改。
    #[serde(default)]
    pub autostart_configured: bool,
    /// 后台自动同步：手机组播上线后自动定期拉取快照，无需人工点按钮。默认开。
    #[serde(default = "default_true")]
    pub auto_sync: bool,
    /// 桌面小组件（今日碎片 / 昨晚睡眠）是否显示。默认开；
    /// 数据照常随每次落盘刷新，这里只控制显隐。
    #[serde(default = "default_true")]
    pub widgets_enabled: bool,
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
    // ---- ActivityWatch 使用数据（桌面：aw-qtui 推送；手机 AW：src/aw.rs 聚合）----
    #[serde(default)]
    pub usage: Vec<AppUsage>,
    #[serde(default)]
    pub aw_cursors: Vec<AwCursor>,
    /// 每天屏幕活动的起止时间（AW 原始事件里推出），用来推算真实的入睡 / 醒来时刻。
    /// 手环数据可能不准，这里只保留每天最早一次和最后一次「人在用」的时间。
    #[serde(default)]
    pub screen_days: Vec<ScreenDay>,
    // ---- 状态报告（每 N 天推一次的「最近状态」汇总）----
    /// 是否启用自动推送。默认开。
    #[serde(default = "default_true")]
    pub report_enabled: bool,
    /// 推送间隔（天）。默认 5 —— 用户要的「五天一次」。
    #[serde(default = "default_report_interval")]
    pub report_interval_days: i64,
    /// 上次推送的 epochDay（调度器据此判断是否到期）。
    #[serde(default)]
    pub report_last_push_day: Option<i64>,
    /// 上次推送时刻（展示用，`MM-DD HH:MM:SS`）。
    #[serde(default)]
    pub report_last_push_at: Option<String>,
    /// 上次投递结果（界面显示，如「手机 1/1 已送达」）。
    #[serde(default)]
    pub report_last_delivery: Option<String>,
    /// 最近一份报告。它同时是「已生成但还没送到手机、等着重投」的那一份。
    #[serde(default)]
    pub report_last: Option<crate::report::StatusReport>,
    /// 最近这份报告**还没**送到手机（要留着重投）。与 `report_last` 配套：
    /// 只有这个标志为 true 才会重投，否则重启一次就重推一次，骚扰手机。
    #[serde(default)]
    pub report_pending_delivery: bool,
    /// 历史报告，新的在前，最多留 20 份。
    #[serde(default)]
    pub report_history: Vec<crate::report::StatusReport>,
    // ---- 天气（Open-Meteo 免 key，拉给桌面组件显示）----
    /// 城市名（中文，geocoding API 解析坐标）。改了它，下次刷新重新解析坐标。
    #[serde(default = "default_weather_city")]
    pub weather_city: String,
    /// 坐标缓存对应的城市名（判断缓存是否还有效）。
    #[serde(default)]
    pub weather_geo_city: String,
    #[serde(default)]
    pub weather_lat: Option<f64>,
    #[serde(default)]
    pub weather_lon: Option<f64>,
    /// 最近一次成功拉到的天气。随 state.json 落盘，GlassDeck 组件读它重绘。
    #[serde(default)]
    pub weather: Option<crate::weather::WeatherNow>,
    // ---- A 股行情（腾讯 qt.gtimg.cn 免 key，拉给桌面组件显示）----
    /// 关注列表：腾讯行情代码，如 sh000001（上证指数）、sz399001（深证成指）。
    #[serde(default = "default_stock_symbols")]
    pub stock_symbols: Vec<String>,
    /// 最近一次成功拉到的行情快照。随 state.json 落盘。
    #[serde(default)]
    pub stocks: Vec<crate::stocks::StockQuote>,
}

fn default_weather_city() -> String {
    "广州市".to_string()
}

fn default_stock_symbols() -> Vec<String> {
    vec![
        "sh000001".to_string(), // 上证指数
        "sz399001".to_string(), // 深证成指
        "sz399006".to_string(), // 创业板指
        "sh000300".to_string(), // 沪深300
    ]
}

impl AppModel {
    pub fn new() -> Self {
        AppModel {
            phone_ip: String::new(),
            adb_path: String::new(),
            auto_start: false,
            autostart_configured: false,
            auto_sync: true,
            widgets_enabled: true,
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
            usage: Vec::new(),
            aw_cursors: Vec::new(),
            screen_days: Vec::new(),
            report_enabled: true,
            report_interval_days: crate::report::DEFAULT_WINDOW_DAYS,
            report_last_push_day: None,
            report_last_push_at: None,
            report_last_delivery: None,
            report_last: None,
            report_pending_delivery: false,
            report_history: Vec::new(),
            weather_city: default_weather_city(),
            weather_geo_city: String::new(),
            weather_lat: None,
            weather_lon: None,
            weather: None,
            stock_symbols: default_stock_symbols(),
            stocks: Vec::new(),
        }
    }

    /// 合并一次 AW 增量聚合结果：同 (day, source, app) 直接累加秒数
    /// （增量由桶 id 游标保证不重复），并推进游标、清理 180 天前的旧数据。
    pub fn merge_usage(&mut self, rows: Vec<AppUsage>, cursors: Vec<AwCursor>) {
        for r in rows {
            if let Some(e) = self
                .usage
                .iter_mut()
                .find(|e| e.key() == r.key())
            {
                e.active_sec += r.active_sec;
            } else {
                self.usage.push(r);
            }
        }
        for c in cursors {
            if let Some(e) = self
                .aw_cursors
                .iter_mut()
                .find(|e| e.bucket == c.bucket)
            {
                e.last_id = e.last_id.max(c.last_id);
            } else {
                self.aw_cursors.push(c);
            }
        }
        self.prune_usage();
    }

    /// 合并 aw-qtui 推送来的使用数据：推送方带的是**某天某应用的全量累计秒数**
    /// （不是增量），所以同 (day, source, app) 直接**替换**而不是累加。
    /// 全量 + 替换让推送天然幂等：旧直连拉取的残留、推送重试、推端游标重置
    /// 都只会把对应天校准回正确值，不会把总量算重。游标仍走 [`Self::merge_usage`]
    /// 的 max 语义（仅作展示/诊断，去重不依赖它）。
    pub fn merge_usage_full(&mut self, rows: Vec<AppUsage>) {
        for r in rows {
            if let Some(e) = self
                .usage
                .iter_mut()
                .find(|e| e.key() == r.key())
            {
                e.active_sec = r.active_sec;
            } else {
                self.usage.push(r);
            }
        }
        self.prune_usage();
    }

    /// 合并屏幕熄灭区间：同 (day, source, 口径) 只留最长的一段，重复拉取幂等。
    /// 口径要进 key：手机将来若同时有 AFK 和事件空档两种推算，不能让它们互相覆盖。
    pub fn merge_screen_days(&mut self, rows: Vec<ScreenDay>) {
        for r in rows {
            let dur = r.end_ms - r.start_ms;
            if let Some(e) = self.screen_days.iter_mut().find(|e| {
                e.day == r.day && e.source == r.source && kind_class(&e.kind) == kind_class(&r.kind)
            }) {
                if dur > e.end_ms - e.start_ms {
                    *e = r;
                }
            } else {
                self.screen_days.push(r);
            }
        }
        self.prune_usage();
    }

    /// 某天优先级最高的睡眠推算区间。
    ///
    /// 手机夜间空档优先于电脑熄屏：手机就在枕边，早上第一次亮屏基本就是起床，
    /// 而电脑熄屏在「白天离开工位」时也会出现长段，容易把白天误当睡眠。
    /// 没有手机推算结果时，退回所有来源里最长的一段。
    pub fn screen_sleep_entry_on_day(&self, day: i64) -> Option<&ScreenDay> {
        let mut best_phone: Option<&ScreenDay> = None;
        let mut best_any: Option<&ScreenDay> = None;
        for d in self
            .screen_days
            .iter()
            .filter(|d| d.day == day && d.end_ms > d.start_ms)
        {
            let dur = d.end_ms - d.start_ms;
            if best_any
                .map(|b| dur > b.end_ms - b.start_ms)
                .unwrap_or(true)
            {
                best_any = Some(d);
            }
            if kind_class(&d.kind) == "phone-idle"
                && best_phone
                    .map(|b| dur > b.end_ms - b.start_ms)
                    .unwrap_or(true)
            {
                best_phone = Some(d);
            }
        }
        best_phone.or(best_any)
    }

    /// 只保留最近 180 天的使用聚合，避免 state.json 无限膨胀。
    fn prune_usage(&mut self) {
        let cutoff = today_epoch_day() - 180;
        self.usage.retain(|u| u.day >= cutoff);
        self.screen_days.retain(|s| s.day >= cutoff);
    }

    /// 某天的总有效使用秒数（全部来源）。
    pub fn usage_seconds_on_day(&self, day: i64) -> i64 {
        self.usage
            .iter()
            .filter(|u| u.day == day)
            .map(|u| u.active_sec)
            .sum()
    }

    /// 自 `since_day`（含）起按应用聚合的活跃时长，降序返回前 `top` 个。
    pub fn usage_top_apps(&self, since_day: i64, top: usize) -> Vec<(String, i64)> {
        let mut acc: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
        for u in &self.usage {
            if u.day >= since_day {
                *acc.entry(u.app.clone()).or_insert(0) += u.active_sec;
            }
        }
        let mut v: Vec<(String, i64)> = acc.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(top);
        v
    }

    /// 自 `since_day`（含）起按来源（desktop / adb 序列号）聚合的活跃时长，降序。
    pub fn usage_by_source(&self, since_day: i64) -> Vec<(String, i64)> {
        let mut acc: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
        for u in &self.usage {
            if u.day >= since_day {
                *acc.entry(u.source.clone()).or_insert(0) += u.active_sec;
            }
        }
        let mut v: Vec<(String, i64)> = acc.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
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

/// 老 `state.json` 的 `ScreenDay` 没有 `kind`，空串按 `"afk"` 处理，
/// 避免升级后新旧两条同键记录并存、互不覆盖。
fn kind_class(kind: &str) -> &str {
    if kind.is_empty() {
        "afk"
    } else {
        kind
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

/// `#[serde(default = ...)]` 用：新字段默认 true，而不是 bool 默认的 false。
fn default_true() -> bool {
    true
}

/// 报告推送间隔的默认值（天）。
fn default_report_interval() -> i64 {
    crate::report::DEFAULT_WINDOW_DAYS
}

/// epochDay（Java `LocalDate.toEpochDay`，1970-01-01 = 0）→ `MM-DD`。
/// 从 UI 层提升到这里：睡眠起止日期、图表日期轴、明细列表都要用。
pub fn epoch_day_to_date(epoch_day: i64) -> String {
    let (_, mo, d) = epoch_day_to_ymd(epoch_day);
    format!("{mo:02}-{d:02}")
}

/// epochDay → `yyyy-MM-dd`，与 gymbuddy 记录的 `date` 字段同口径，便于按天聚合。
pub fn epoch_day_to_iso(epoch_day: i64) -> String {
    let (y, mo, d) = epoch_day_to_ymd(epoch_day);
    format!("{y:04}-{mo:02}-{d:02}")
}

/// 毫秒时间戳 → epochDay（UTC 口径，与 `epoch_to_hms` 保持一致）。
pub fn millis_to_epoch_day(ms: i64) -> i64 {
    ms / 86_400_000
}

/// 今天的 epochDay，用于生成连续的自然日轴（没有数据的日子也要出现在趋势图里）。
pub fn today_epoch_day() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64 / 86_400)
        .unwrap_or(0)
}

/// 本机时区相对 UTC 的偏移秒数。部署环境固定东八区（GMT+8），
/// 没有引入 chrono 拿真实时区，AW 使用数据的「按天聚合」用它换算。
pub const LOCAL_UTC_OFFSET_SECS: i64 = 8 * 3600;

/// UTC 毫秒时间戳 → 本地时区的 epochDay（跨 0 点的日子归到对应那天）。
pub fn millis_to_local_epoch_day(ms: i64) -> i64 {
    (ms / 1000 + LOCAL_UTC_OFFSET_SECS).div_euclid(86_400)
}

/// UTC 毫秒时间戳 → 本地时区「当天第几分钟」（0..1439）。
/// 屏幕活动推算睡眠时刻时用：早上第一次亮屏就是醒来时间。
pub fn local_minutes_of_day(ms: i64) -> i64 {
    (ms / 1000 + LOCAL_UTC_OFFSET_SECS).rem_euclid(86_400) / 60
}

/// 年月日 → epochDay（`epoch_day_to_ymd` 的逆运算），用于解析 AW 的 ISO 时间戳。
/// 基准：1970-01-01 = 0，支持负数（1970 年以前）。
pub fn ymd_to_epoch_day(y: i64, mo: i64, d: i64) -> i64 {
    // Howard Hinnant 的 days_from_civil 算法
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let mp = (mo + 9) % 12; // 3月=0 ... 2月=11
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn epoch_day_to_ymd(epoch_day: i64) -> (i64, i64, i64) {
    let mut y = 1970i64;
    let mut rem = epoch_day;
    if rem < 0 {
        loop {
            y -= 1;
            rem += if is_leap(y) { 366 } else { 365 };
            if rem >= 0 {
                break;
            }
        }
    } else {
        loop {
            let days = if is_leap(y) { 366 } else { 365 };
            if rem < days {
                break;
            }
            rem -= days;
            y += 1;
        }
    }
    let month_days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let md = if is_leap(y) {
        let mut v = month_days;
        v[1] = 29;
        v
    } else {
        month_days
    };
    let mut mo = 1usize;
    let mut d = rem;
    while d >= md[mo - 1] as i64 {
        d -= md[mo - 1] as i64;
        mo += 1;
    }
    (y, mo as i64, d + 1)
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

    #[test]
    fn sleep_hours_label_uses_hours_not_minutes() {
        let s = SleepNight {
            total_minutes: 470,
            ..Default::default()
        };
        assert_eq!(s.hours_label(), "7.8 小时");
        let exact = SleepNight {
            total_minutes: 480,
            ..Default::default()
        };
        assert_eq!(exact.hours_label(), "8 小时");
        assert_eq!(exact.hours(), 8.0);
    }

    #[test]
    fn sleep_range_label_crosses_midnight() {
        // 2024-01-02 醒来，前一晚 23:10 入睡、07:00 起床。
        let s = SleepNight {
            epoch_day: 19724,
            total_minutes: 470,
            bed_minutes: 23 * 60 + 10,
            wake_minutes: 7 * 60,
            ..Default::default()
        };
        assert_eq!(s.bed_clock(), "23:10");
        assert_eq!(s.wake_clock(), "07:00");
        assert_eq!(s.bed_date(), "01-01");
        assert_eq!(s.wake_date(), "01-02");
        assert_eq!(s.range_label(), "01-01 23:10 → 01-02 07:00");
    }

    #[test]
    fn sleep_range_label_handles_missing_clock() {
        let s = SleepNight {
            total_minutes: 480,
            ..Default::default()
        };
        assert!(!s.has_clock_range());
        assert_eq!(s.range_label(), "起止时刻未记录");
    }

    #[test]
    fn sleep_clock_normalizes_out_of_range_minutes() {
        assert_eq!(SleepNight::clock(1440 + 30), "00:30");
        assert_eq!(SleepNight::clock(-30), "23:30");
    }

    #[test]
    fn epoch_day_helpers_match_java_localdate() {
        assert_eq!(epoch_day_to_iso(0), "1970-01-01");
        assert_eq!(epoch_day_to_iso(19723), "2024-01-01");
        assert_eq!(epoch_day_to_date(19723), "01-01");
        assert_eq!(epoch_day_to_date(-1), "12-31");
        assert_eq!(millis_to_epoch_day(86_400_000 * 3 + 12), 3);
    }

    #[test]
    fn legacy_state_defaults_to_auto_sync_on_and_autostart_unconfigured() {
        // 用真实 AppModel 的完整 JSON，再删掉两个新增键，模拟升级前的 state.json。
        let mut v = serde_json::to_value(AppModel::new()).unwrap();
        let obj = v.as_object_mut().unwrap();
        obj.remove("auto_sync");
        obj.remove("autostart_configured");
        let m: AppModel = serde_json::from_value(v).unwrap();
        assert!(m.auto_sync, "老 state.json 没有该键时默认开启自动同步");
        assert!(!m.autostart_configured, "老数据视为「从未设置过自启」，首次启动自动开");
    }

    fn usage(day: i64, source: &str, app: &str, sec: i64) -> AppUsage {
        AppUsage {
            day,
            source: source.into(),
            app: app.into(),
            active_sec: sec,
        }
    }

    #[test]
    fn ymd_to_epoch_day_roundtrips_with_epoch_day_to_ymd() {
        assert_eq!(ymd_to_epoch_day(1970, 1, 1), 0);
        assert_eq!(ymd_to_epoch_day(2024, 1, 1), 19723);
        assert_eq!(ymd_to_epoch_day(1969, 12, 31), -1);
        assert_eq!(ymd_to_epoch_day(2026, 11, 7), 20764);
        // 与已有的正向换算互逆
        for day in [0i64, 1, 19723, 20730, -1, -366] {
            let (y, mo, d) = epoch_day_to_ymd(day);
            assert_eq!(ymd_to_epoch_day(y, mo, d), day, "day={day}");
        }
    }

    #[test]
    fn millis_to_local_day_shifts_utc_midnight_to_next_day() {
        // UTC 2026-11-06 16:30 = 北京时间 11-07 00:30 → 本地日 11-07
        let utc_ms = ymd_to_epoch_day(2026, 11, 6) * 86_400_000 + 16 * 3_600_000 + 1_800_000;
        assert_eq!(millis_to_local_epoch_day(utc_ms), ymd_to_epoch_day(2026, 11, 7));
        // UTC 2026-11-06 15:59 = 北京 23:59 → 还是 11-06
        let utc_ms2 = utc_ms - 31 * 60_000;
        assert_eq!(millis_to_local_epoch_day(utc_ms2), ymd_to_epoch_day(2026, 11, 6));
    }

    #[test]
    fn merge_usage_accumulates_and_advances_cursor() {
        // 用最近的日期，避免被 180 天裁剪清掉
        let t = today_epoch_day();
        let mut m = AppModel::new();
        m.merge_usage(
            vec![usage(t, "desktop", "msedge", 60), usage(t, "desktop", "ZCode", 120)],
            vec![AwCursor { bucket: "b1".into(), last_id: 10 }],
        );
        assert_eq!(m.usage.len(), 2);
        // 第二批同一键累加，不同键新增
        m.merge_usage(
            vec![usage(t, "desktop", "msedge", 30), usage(t + 1, "desktop", "msedge", 45)],
            vec![AwCursor { bucket: "b1".into(), last_id: 12 }],
        );
        assert_eq!(m.usage.len(), 3);
        assert_eq!(m.usage_seconds_on_day(t), 210);
        assert_eq!(m.usage_seconds_on_day(t + 1), 45);
        assert_eq!(m.aw_cursors[0].last_id, 12);
        // 游标不能被旧值倒退
        m.merge_usage(vec![], vec![AwCursor { bucket: "b1".into(), last_id: 5 }]);
        assert_eq!(m.aw_cursors[0].last_id, 12);
    }

    #[test]
    fn peer_device_type_label_is_human_readable_and_keeps_unknown_types() {
        let mk = |t: &str| Peer {
            alias: "对端".into(),
            fingerprint: "fp".into(),
            device_type: t.into(),
            ip: "127.0.0.1".into(),
            port: 18765,
            last_seen: 0,
        };
        assert_eq!(mk("phone").device_type_label(), "手机");
        assert_eq!(mk("aw").device_type_label(), "电脑使用");
        assert_eq!(mk("desktop").device_type_label(), "VigorHub");
        // 以后局域网里加了新种类，界面上至少还能看见它自称什么，而不是空白。
        assert_eq!(mk("watch").device_type_label(), "watch");
    }

    #[test]
    fn merge_usage_full_replaces_instead_of_accumulating() {
        // 用最近的日期，避免被 180 天裁剪清掉
        let t = today_epoch_day();
        let mut m = AppModel::new();
        m.merge_usage(
            vec![usage(t, "desktop", "msedge", 60), usage(t, "desktop", "ZCode", 120)],
            vec![],
        );
        // 推送方发的是全量：同键替换为最新总量，不同键新增
        m.merge_usage_full(vec![
            usage(t, "desktop", "msedge", 90),
            usage(t, "desktop", "explorer", 15),
        ]);
        assert_eq!(m.usage.len(), 3);
        assert_eq!(m.usage_seconds_on_day(t), 90 + 120 + 15);
        // 重复推送同样的全量不会把总量翻倍（幂等）
        m.merge_usage_full(vec![usage(t, "desktop", "msedge", 90)]);
        assert_eq!(m.usage_seconds_on_day(t), 90 + 120 + 15);
        // 旧直连拉取的残留也能被下一次全量推送校准回去
        m.merge_usage_full(vec![usage(t, "desktop", "msedge", 100)]);
        assert_eq!(
            m.usage
                .iter()
                .find(|e| e.app == "msedge")
                .unwrap()
                .active_sec,
            100
        );
    }

    #[test]
    fn usage_top_apps_and_by_source_sort_desc() {
        let t = today_epoch_day();
        let mut m = AppModel::new();
        m.merge_usage(
            vec![
                usage(t, "desktop", "a", 100),
                usage(t, "desktop", "b", 300),
                usage(t, "desktop", "b", 50),
                usage(t, "phone1", "a", 200),
                usage(t - 200, "desktop", "c", 999), // 早于 since_day，不计
            ],
            vec![],
        );
        let top = m.usage_top_apps(t, 10);
        assert_eq!(top[0], ("b".into(), 350));
        assert_eq!(top[1], ("a".into(), 300));
        let src = m.usage_by_source(t);
        assert_eq!(src[0], ("desktop".into(), 450));
        assert_eq!(src[1], ("phone1".into(), 200));
    }

    #[test]
    fn usage_duration_label_switches_hours_minutes() {
        assert_eq!(AppUsage::duration_label(45 * 60), "45 分钟");
        assert_eq!(AppUsage::duration_label(3 * 3600 + 30 * 60), "3.5 小时");
        assert_eq!(AppUsage::duration_label(2 * 3600), "2 小时");
    }

    #[test]
    fn prune_usage_drops_older_than_180_days() {
        let mut m = AppModel::new();
        let old = today_epoch_day() - 200;
        let recent = today_epoch_day() - 1;
        m.merge_usage(vec![usage(old, "desktop", "x", 10), usage(recent, "desktop", "x", 20)], vec![]);
        assert_eq!(m.usage.len(), 1);
        assert_eq!(m.usage[0].day, recent);
    }

    #[test]
    fn merge_screen_days_keeps_longest_interval() {
        let mut m = AppModel::new();
        let day = today_epoch_day() - 1;
        m.merge_screen_days(vec![ScreenDay {
            day,
            source: "adb".into(),
            start_ms: 1_000,
            end_ms: 2_000,
            kind: "afk".into(),
        }]);
        // 重复拉同一段：只留更长的那段，幂等。
        m.merge_screen_days(vec![ScreenDay {
            day,
            source: "adb".into(),
            start_ms: 500,
            end_ms: 9_000,
            kind: "afk".into(),
        }]);
        assert_eq!(m.screen_days.len(), 1);
        let got = m.screen_sleep_entry_on_day(day).unwrap();
        assert_eq!((got.start_ms, got.end_ms), (500, 9_000));
    }

    #[test]
    fn screen_sleep_prefers_phone_idle_over_longer_desktop_afk() {
        let day = today_epoch_day() - 1;
        let mut m = AppModel::new();
        m.merge_screen_days(vec![
            ScreenDay {
                day,
                source: "desktop-screen".into(),
                start_ms: 0,
                end_ms: 10 * 3_600_000,
                kind: "afk".into(),
            },
            // 手机空档只有 8 小时，比电脑熄屏短，但它才是真实作息。
            ScreenDay {
                day,
                source: "phone-serial".into(),
                start_ms: 5_000,
                end_ms: 5_000 + 8 * 3_600_000,
                kind: "phone-idle".into(),
            },
        ]);
        let got = m.screen_sleep_entry_on_day(day).unwrap();
        assert_eq!((got.start_ms, got.end_ms), (5_000, 5_000 + 8 * 3_600_000));
        assert_eq!(
            m.screen_sleep_entry_on_day(day).unwrap().sleep_source_label(),
            "手机未用"
        );
    }

    #[test]
    fn local_minutes_of_day_handles_cross_midnight() {
        // 本地 07:30 → 450 分钟；UTC 前一天 23:30 对应本地次日 07:30。
        assert_eq!(local_minutes_of_day(0), 8 * 60);
        assert_eq!(local_minutes_of_day(23 * 3_600_000 + 30 * 60_000), 7 * 60 + 30);
    }
}

