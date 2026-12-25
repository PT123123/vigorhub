//! Clash 订阅流量监控，给桌面组件的「Clash 流量」卡片供数。
//!
//! 纯 Rust 实现，**不依赖 node / python 等运行时**：从 Clash Verge 的
//! `profiles.yaml` 里读出当前订阅地址，定期请求一次订阅接口，读响应头
//! `subscription-userinfo`（`upload=…; download=…; total=…`）。这是机场
//! **实际计费**的累计计数，只含走代理节点的流量；DIRECT 直连（例如 Steam
//! 下载命中 `PROCESS-NAME,steam.exe,DIRECT`）不计入。
//!
//! 不能用 mihomo `/connections` 的 `uploadTotal` / `downloadTotal`：那两项
//! 统计的是**经过内核的全部流量**（含 DIRECT），会把直连下载也算进「今日流量」。
//!
//! 口径：
//! - 「今日流量」= 本地日期内订阅计数的增量之和（订阅计数全设备共用）；
//! - 跨日归零（新的一天第一帧只建基线，不把历史累计算进今天）；
//! - 订阅计数变小（月结重置等）时按新值全额计入，不出现负数；
//! - 只读响应头，不读响应体（订阅正文是几百 KB 的 yaml，用不上）。
//!
//! 产物：
//! - `%LOCALAPPDATA%\vigorhub\clash_traffic.json`：当前快照，桌面组件进程读它渲染卡片；
//! - 达到阈值时弹一次系统通知（[`crate::notify`] 的 WinRT toast），每天最多一次。
//!
//! 线程分工与天气 / 行情一致：后台线程只做网络 IO 并发事件，主线程消费事件写日志。
//! 快照**不**进 state.json（那份文件 1.6MB，每 30s 重写一次纯属浪费磁盘），
//! 单独落一个小文件给桌面组件读。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use serde::{Deserialize, Serialize};

/// 轮询间隔（秒）。订阅计数是实时累计值，5 分钟一次足够，
/// 也把请求次数压到最低（每次只读响应头，不下载订阅正文）。
const INTERVAL_SECS: u64 = 300;
/// 启动后的首次拉取延迟（秒）：只建基线。
const FIRST_DELAY_SECS: u64 = 5;
/// 建完基线后的第二次拉取间隔（秒）：让卡片尽快出现首段真实增量。
const WARMUP_DELAY_SECS: u64 = 30;
/// 每日提醒阈值：2 GiB。
pub const THRESHOLD_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// 快照文件名（与 state.json 同目录，桌面组件按同一目录读）。
const SNAPSHOT_FILE: &str = "clash_traffic.json";
/// 快照口径版本：v2 = 订阅计费流量（旧版是 mihomo 全量口径，没有该字段）。
const VERSION: u32 = 2;
/// 伪装成 Clash Verge 客户端拉取订阅（机场按 UA 返回对应格式的配置）。
const UA: &str = "clash-verge/v2.5.10";

/// 主线程消费的事件。只有「值得进界面日志」的事才发事件——
/// 每轮轮询都发事件会把 state.json 拖成每 30s 重写 1.6MB。
pub enum ClashEvent {
    /// 今日流量第一次越过阈值（提醒已弹出）。
    ThresholdReached { total_bytes: u64 },
    /// 一次失败（只在成功→失败的转折点写日志，不刷屏）。
    Failed(String),
    /// 通知发送失败。
    NotifyFailed(String),
}

/// 一份流量快照。字段名 = 桌面组件的读取契约（snake_case）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    /// 今日累计上行（字节）。
    pub up_bytes: u64,
    /// 今日累计下行（字节）。
    pub down_bytes: u64,
    /// 提醒阈值（字节）。
    pub threshold_bytes: u64,
    /// 今天是否已经提醒过。
    pub alerted: bool,
    /// 快照时刻（UTC 毫秒）。
    pub updated_ms: i64,
    /// 本地 epoch day（跨日归零用）。
    pub day: i64,
    /// 订阅计数的基线（程序重启后据此续算，不丢今日累计）。
    pub last_up_total: Option<u64>,
    pub last_down_total: Option<u64>,
    /// 快照口径版本；旧版快照没有该字段，反序列化成 0 后整份丢弃。
    #[serde(default)]
    pub version: u32,
}

impl Snapshot {
    /// 空快照（const 构造：静态初始化需要）。
    const fn empty() -> Self {
        Snapshot {
            up_bytes: 0,
            down_bytes: 0,
            threshold_bytes: THRESHOLD_BYTES,
            alerted: false,
            updated_ms: 0,
            day: 0,
            last_up_total: None,
            last_down_total: None,
            version: VERSION,
        }
    }

    /// 今日累计总量（上行 + 下行）。
    pub fn total(&self) -> u64 {
        self.up_bytes.saturating_add(self.down_bytes)
    }
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot::empty()
    }
}

/// 把一次订阅计数采样并进累计状态（纯函数，便于单测）。
///
/// 返回 true = 本次刚好跨过阈值，需要弹提醒。
pub fn accumulate(st: &mut Snapshot, up_total: u64, down_total: u64, today: i64) -> bool {
    // 跨日：今日累计归零，基线作废（下一帧重新建基线）。
    if st.day != today {
        st.day = today;
        st.up_bytes = 0;
        st.down_bytes = 0;
        st.alerted = false;
        st.last_up_total = None;
        st.last_down_total = None;
    }
    // 没有基线：只建基线，不计增量（否则会把订阅的历史累计算成今天的）。
    let (Some(last_up), Some(last_down)) = (st.last_up_total, st.last_down_total) else {
        st.last_up_total = Some(up_total);
        st.last_down_total = Some(down_total);
        return false;
    };
    // 订阅计数变小（月结重置等）→ 按新值全额计入，不出现负数。
    let up_delta = if up_total >= last_up {
        up_total - last_up
    } else {
        up_total
    };
    let down_delta = if down_total >= last_down {
        down_total - last_down
    } else {
        down_total
    };
    st.up_bytes = st.up_bytes.saturating_add(up_delta);
    st.down_bytes = st.down_bytes.saturating_add(down_delta);
    st.last_up_total = Some(up_total);
    st.last_down_total = Some(down_total);
    if !st.alerted && st.total() >= st.threshold_bytes {
        st.alerted = true;
        return true;
    }
    false
}

/// 字节数 → 「1.86 GB」这种口径。
pub fn human_bytes(b: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let v = b as f64;
    if v >= GB {
        format!("{:.2} GB", v / GB)
    } else if v >= MB {
        format!("{:.1} MB", v / MB)
    } else if v >= KB {
        format!("{:.0} KB", v / KB)
    } else {
        format!("{b} B")
    }
}

// ================================================================ 订阅配置与解析

/// Clash Verge 的配置目录。
fn verge_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("io.github.clash-verge-rev.clash-verge-rev"))
}

/// Clash Verge 的订阅配置文件路径。
fn profiles_path() -> Option<PathBuf> {
    verge_dir().map(|d| d.join("profiles.yaml"))
}

/// 去掉 yaml 标量的引号与行尾注释。
fn unquote(v: &str) -> String {
    let v = v.trim();
    let b = v.as_bytes();
    if b.len() >= 2
        && ((b[0] == b'\'' && b[b.len() - 1] == b'\'')
            || (b[0] == b'"' && b[b.len() - 1] == b'"'))
    {
        return v[1..v.len() - 1].to_string();
    }
    match v.find(" #") {
        Some(i) => v[..i].trim().to_string(),
        None => v.to_string(),
    }
}

/// 从 `profiles.yaml` 文本里找出 `current` 指向的订阅条目的 `url`。
///
/// 只认顶层键（`current:` 与 `- uid:` 都顶格写）与条目内缩进的 `url:`；
/// 条目里的 `selected:` 等嵌套列表（缩进的 `  - name:`）不会被当成新条目。
fn parse_subscription_url(text: &str) -> Option<String> {
    let mut current: Option<String> = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("current:") {
            current = Some(unquote(v));
            break;
        }
    }
    let current = current.filter(|u| !u.is_empty())?;

    let mut matched = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("- ") {
            matched = rest
                .trim()
                .strip_prefix("uid:")
                .is_some_and(|uid| unquote(uid) == current);
            continue;
        }
        if !matched {
            continue;
        }
        let t = line.trim();
        if let Some(url) = t.strip_prefix("url:") {
            let url = unquote(url);
            if !url.is_empty() {
                return Some(url);
            }
        }
    }
    None
}

/// 读出当前订阅地址（不启动轮询时返回 None）。
fn subscription_url() -> Option<String> {
    let path = profiles_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    parse_subscription_url(&text)
}

/// 解析 `subscription-userinfo` 响应头，例如：
/// `upload=106300967; download=7986788765; total=450971566080; expire=`
fn parse_userinfo(header: &str) -> Option<(u64, u64)> {
    let mut up = None;
    let mut down = None;
    for part in header.split([';', ',']) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        match key.trim() {
            "upload" => up = value.trim().parse().ok(),
            "download" => down = value.trim().parse().ok(),
            _ => {}
        }
    }
    Some((up?, down?))
}

/// 错误摘要：**不带 URL**（订阅地址里带 token，不能进界面日志）。
fn describe_error(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        ureq::Error::Transport(t) => t.kind().to_string(),
    }
}

/// 拉一次订阅计费计数（upload, download）。
///
/// 只要响应头，不读响应体：订阅正文是几百 KB 的 yaml，白白下载纯属浪费。
/// 直连失败（订阅服务器在境外被拦等）时兜底走 Clash Verge 的本地混合端口
/// （127.0.0.1:<mixed-port>），正常网络下只走直连、不碰代理。
fn fetch_subscription(url: &str) -> anyhow::Result<(u64, u64)> {
    match fetch_once(url, None) {
        Ok(v) => Ok(v),
        Err(direct_err) => match mixed_proxy() {
            Some(proxy) => fetch_once(url, Some(&proxy)).map_err(|e| {
                anyhow::anyhow!("直连失败（{direct_err}），经本地代理失败（{e}）")
            }),
            None => Err(direct_err),
        },
    }
}

/// 单次请求：`proxy` 为 None 时直连，否则经该 HTTP 代理（CONNECT 隧道）。
fn fetch_once(url: &str, proxy: Option<&str>) -> anyhow::Result<(u64, u64)> {
    let mut builder = ureq::AgentBuilder::new().timeout(Duration::from_secs(15));
    if let Some(p) = proxy {
        builder = builder.proxy(ureq::Proxy::new(p)?);
    }
    let agent = builder.build();
    let resp = agent
        .get(url)
        .set("User-Agent", UA)
        .call()
        .map_err(|e| anyhow::anyhow!("{}", describe_error(&e)))?;
    let header = resp
        .header("subscription-userinfo")
        .ok_or_else(|| anyhow::anyhow!("响应缺少 subscription-userinfo 头"))?;
    parse_userinfo(header).ok_or_else(|| anyhow::anyhow!("subscription-userinfo 格式无法解析"))
}

/// Clash Verge 本地混合端口（`clash-verge.yaml` 的 `mixed-port:`，缺省 7897）。
fn mixed_proxy() -> Option<String> {
    let path = verge_dir()?.join("clash-verge.yaml");
    let text = std::fs::read_to_string(path).ok()?;
    parse_mixed_port(&text).map(|p| format!("http://127.0.0.1:{p}"))
}

/// 从 yaml 文本里抠出顶层 `mixed-port:` 的端口号。
fn parse_mixed_port(text: &str) -> Option<u16> {
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("mixed-port:") {
            if let Ok(port) = v.trim().parse::<u16>() {
                if port > 0 {
                    return Some(port);
                }
            }
        }
    }
    None
}

// ================================================================ 状态与事件

static TX: Mutex<Option<Sender<ClashEvent>>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);
/// 上一次拉取是否成功（失败日志只在 OK→fail 转折点写一次）。
static LAST_OK: AtomicBool = AtomicBool::new(true);
/// 当前累计状态（后台线程独占写，落盘时读）。
static STATE: Mutex<Snapshot> = Mutex::new(Snapshot::empty());

fn send_event(ev: ClashEvent) {
    if let Some(tx) = TX.lock().unwrap().as_ref() {
        let _ = tx.send_blocking(ev);
    }
}

/// 主线程把事件接收端交给后台线程（启动时调用一次）。
pub fn set_sender(tx: Sender<ClashEvent>) {
    *TX.lock().unwrap() = Some(tx);
}

/// 程序退出时停掉轮询线程。
pub fn shutdown() {
    STOP.store(true, Ordering::Relaxed);
}

/// 主线程收到事件时写界面日志（真正要落盘的东西在快照文件里）。
pub fn apply_event(m: &mut crate::model::AppModel, ev: ClashEvent) {
    match ev {
        ClashEvent::ThresholdReached { total_bytes } => m.log(
            "ok",
            format!("Clash 订阅今日流量达到 {}", human_bytes(total_bytes)),
        ),
        ClashEvent::Failed(msg) => m.log("warn", msg),
        ClashEvent::NotifyFailed(msg) => m.log("warn", msg),
    }
}

// ================================================================ 快照落盘

/// 快照文件路径（与 state.json 同目录）。
fn snapshot_path() -> PathBuf {
    crate::store::data_dir().join(SNAPSHOT_FILE)
}

/// 读回上次落盘的累计状态（程序重启后据此续算，不丢今日累计）。
/// 旧口径（没有 version 或版本不符）的快照直接丢弃。
fn load_snapshot() -> Snapshot {
    std::fs::read(snapshot_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<Snapshot>(&b).ok())
        .filter(|s| s.version == VERSION)
        .unwrap_or_default()
}

/// 落盘当前快照（桌面组件读它渲染卡片）。
fn save_snapshot(s: &Snapshot) {
    if let Ok(bytes) = serde_json::to_vec_pretty(s) {
        let _ = std::fs::write(snapshot_path(), bytes);
    }
}

// ================================================================ 轮询

/// 启动轮询线程（幂等：只起一次）。
///
/// 采集与累计都在后台线程里完成；跨日归零、订阅重置的兜底都在
/// [`accumulate`] 里（纯函数，有单测）。
pub fn start_polling() {
    thread::spawn(|| {
        // 先把上次落盘的累计状态接回来（重启不丢今日累计）；
        // 顺便回写一次：旧口径的快照在首次拉取成功前就先清掉，免得卡片继续显示旧数。
        {
            let st = load_snapshot();
            save_snapshot(&st);
            *STATE.lock().unwrap() = st;
        }
        let Some(url) = subscription_url() else {
            send_event(ClashEvent::Failed(
                "未找到 Clash 订阅地址（profiles.yaml），流量监控未启动".into(),
            ));
            return;
        };
        let mut round: u32 = 0;
        loop {
            // 第 1 轮只建基线，第 2 轮尽快出增量，之后稳定在 5 分钟一次。
            let wait = match round {
                0 => Duration::from_secs(FIRST_DELAY_SECS),
                1 => Duration::from_secs(WARMUP_DELAY_SECS),
                _ => Duration::from_secs(INTERVAL_SECS),
            };
            round = round.saturating_add(1);
            // 分段睡，退出信号能及时生效
            let deadline = std::time::Instant::now() + wait;
            while std::time::Instant::now() < deadline {
                if STOP.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
            if STOP.load(Ordering::Relaxed) {
                return;
            }
            match fetch_subscription(&url) {
                Ok((up_total, down_total)) => {
                    LAST_OK.store(true, Ordering::Relaxed);
                    let today = local_day();
                    let (snapshot, crossed) = {
                        let mut st = STATE.lock().unwrap();
                        let crossed = accumulate(&mut st, up_total, down_total, today);
                        st.updated_ms = now_ms();
                        (st.clone(), crossed)
                    };
                    save_snapshot(&snapshot);
                    if crossed {
                        notify_threshold(&snapshot);
                        send_event(ClashEvent::ThresholdReached {
                            total_bytes: snapshot.total(),
                        });
                    }
                }
                Err(e) => {
                    if LAST_OK.swap(false, Ordering::Relaxed) {
                        send_event(ClashEvent::Failed(format!("Clash 订阅流量拉取失败：{e}")));
                    }
                }
            }
        }
    });
}

/// 阈值提醒（WinRT toast；每天只弹一次，标志位随快照落盘）。
fn notify_threshold(s: &Snapshot) {
    let body = format!(
        "今天的 Clash 订阅流量累计已达到 {}。",
        human_bytes(s.total())
    );
    crate::notify::show("Clash 流量提醒", &body, |err| {
        send_event(ClashEvent::NotifyFailed(err));
    });
}

/// 本地 epoch day（东八区口径，与 model::LOCAL_UTC_OFFSET_SECS 一致）。
fn local_day() -> i64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    (secs + crate::model::LOCAL_UTC_OFFSET_SECS) / 86_400
}

/// UTC 毫秒。
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> Snapshot {
        Snapshot::default()
    }

    #[test]
    fn first_sample_only_establishes_baseline() {
        let mut s = st();
        // 第一帧只建基线：订阅的历史累计不算进今天。
        assert!(!accumulate(&mut s, 1_000_000, 2_000_000, 100));
        assert_eq!(s.total(), 0);
        assert_eq!(s.last_up_total, Some(1_000_000));
        assert_eq!(s.last_down_total, Some(2_000_000));
    }

    #[test]
    fn delta_accumulates_across_samples() {
        let mut s = st();
        accumulate(&mut s, 1_000, 2_000, 100);
        accumulate(&mut s, 1_500, 2_300, 100);
        assert_eq!(s.up_bytes, 500);
        assert_eq!(s.down_bytes, 300);
        assert_eq!(s.total(), 800);
    }

    #[test]
    fn counter_reset_is_counted_in_full_not_negative() {
        let mut s = st();
        accumulate(&mut s, 1_000_000, 1_000_000, 100);
        // 订阅月结重置：累计值变小 → 按新值全额计入，不出现负数。
        accumulate(&mut s, 500, 300, 100);
        assert_eq!(s.up_bytes, 500);
        assert_eq!(s.down_bytes, 300);
    }

    #[test]
    fn day_rollover_resets_and_rebaselines() {
        let mut s = st();
        accumulate(&mut s, 1_000_000, 1_000_000, 100);
        accumulate(&mut s, 2_000_000, 2_000_000, 100);
        assert_eq!(s.total(), 2_000_000);
        // 换了一天：归零，且当天第一帧只建基线。
        assert!(!accumulate(&mut s, 2_100_000, 2_100_000, 101));
        assert_eq!(s.total(), 0);
        assert!(!s.alerted);
        // 次帧开始正常累计。
        accumulate(&mut s, 2_150_000, 2_150_000, 101);
        assert_eq!(s.total(), 100_000);
    }

    #[test]
    fn threshold_fires_once_per_day() {
        let mut s = st();
        s.threshold_bytes = 1000;
        accumulate(&mut s, 0, 0, 100);
        // 1200 >= 阈值 1000 → 本次跨过阈值。
        assert!(accumulate(&mut s, 0, 1200, 100));
        assert!(s.alerted);
        // 同一天不再重复提醒。
        assert!(!accumulate(&mut s, 0, 1500, 100));
        // 换一天后提醒标志复位。
        accumulate(&mut s, 0, 1600, 101);
        assert!(!s.alerted);
    }

    #[test]
    fn parse_userinfo_reads_upload_download() {
        let h = "upload=106300967; download=7986788765; total=450971566080; expire=";
        assert_eq!(parse_userinfo(h), Some((106_300_967, 7_986_788_765)));
        // 没有 expire、逗号分隔也能认。
        assert_eq!(parse_userinfo("upload=1,download=2"), Some((1, 2)));
        // 缺字段 / 非数字 → None。
        assert_eq!(parse_userinfo("total=1"), None);
        assert_eq!(parse_userinfo("upload=x; download=2"), None);
    }

    #[test]
    fn parse_subscription_url_picks_current_remote_profile() {
        let yaml = "current: RUE5wEHGHPjX\n\
                    items:\n\
                    - uid: Merge\n\
                      type: merge\n\
                      file: Merge.yaml\n\
                    - uid: RUE5wEHGHPjX\n\
                      type: remote\n\
                      name: 魔戒.net\n\
                      file: RUE5wEHGHPjX.yaml\n\
                      url: https://example.com/sub?token=abc\n\
                      selected:\n\
                      - name: ChatGPT\n\
                        now: 新加坡-优化-GPT\n\
                      extra:\n\
                        upload: 1\n";
        assert_eq!(
            parse_subscription_url(yaml).as_deref(),
            Some("https://example.com/sub?token=abc")
        );
    }

    #[test]
    fn parse_subscription_url_handles_quotes_and_missing() {
        let quoted = "current: 'u1'\nitems:\n- uid: \"u1\"\n  url: 'https://a/b'\n";
        assert_eq!(parse_subscription_url(quoted).as_deref(), Some("https://a/b"));
        assert_eq!(parse_subscription_url("items:\n- uid: u1\n  url: https://a/b\n"), None);
        assert_eq!(parse_subscription_url("current: nope\nitems:\n- uid: u1\n  url: https://a/b\n"), None);
    }

    #[test]
    fn unquote_strips_quotes_and_comments() {
        assert_eq!(unquote("'123'"), "123");
        assert_eq!(unquote("\"abc\""), "abc");
        assert_eq!(unquote("plain # tail"), "plain");
    }

    #[test]
    fn human_bytes_uses_binary_units() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2 * 1024 * 1024), "2.0 MB");
        assert_eq!(human_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
    }

    #[test]
    fn parse_mixed_port_reads_top_level_key() {
        let yaml = "mode: rule\nmixed-port: 7897\nport: 7899\n";
        assert_eq!(parse_mixed_port(yaml), Some(7897));
        assert_eq!(parse_mixed_port("mixed-port: 0\n"), None);
        assert_eq!(parse_mixed_port("proxies:\n  - mixed-port: 1\n"), None);
    }

    #[test]
    fn old_snapshot_without_version_is_discarded() {
        let raw = br#"{"up_bytes":515193839,"down_bytes":11844177623,"carried_bytes":1901836097,
                       "threshold_bytes":2147483648,"alerted":true,"updated_ms":1798172198297,
                       "day":20812,"last_up_total":589367053,"last_down_total":12696365973}"#;
        let s: Snapshot = serde_json::from_slice(raw).expect("parse");
        assert_eq!(s.version, 0);
        assert_ne!(s.version, VERSION);
    }

    #[test]
    fn snapshot_round_trips_with_version() {
        let mut s = st();
        assert_eq!(s.version, VERSION);
        accumulate(&mut s, 10, 20, 100);
        accumulate(&mut s, 15, 28, 100);
        s.updated_ms = 1_798_172_198_297;
        let bytes = serde_json::to_vec(&s).expect("serialize");
        let back: Snapshot = serde_json::from_slice(&bytes).expect("parse");
        assert_eq!(back.version, VERSION);
        assert_eq!(back.day, 100);
        assert_eq!(back.total(), 13);
        assert_eq!(back.last_up_total, Some(15));
        assert_eq!(back.last_down_total, Some(28));
    }
}
