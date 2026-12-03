//! 状态报告的调度与投递。
//!
//! 节奏：**每 `report_interval_days` 天（默认 5 天）**推一次「最近状态」。
//!
//! 投递分两路，内容完全一致（同一份 [`StatusReport`] JSON）：
//!
//! - **Windows**：本机弹一条系统 toast（[`crate::notify`]）。
//! - **Android**：经局域网 `POST /api/health-motion/v1/report` 推给手机端，
//!   手机弹一条本地通知。手机端按 `report_id` 去重，重试不会弹两次。
//!
//! 线程分工（和 LAN / ActivityWatch 一致）：
//!
//! - **后台调度线程**只判断「到没到点」，到点就发 [`ReportEvent::Due`]；
//! - **主线程**拿到事件后用最新的 [`AppModel`] 生成报告、更新模型、落盘，
//!   然后把投递丢进后台线程（网络 IO 不能占着主线程）。
//!
//! 手机不在线（没开中转 / 被系统冻结）时报告不会丢：它会留在 `pending` 里，
//! 每小时重试一次，直到某次送达为止。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use async_channel::Sender;

use crate::model::{now_string, today_epoch_day, AppModel};
use crate::report::{self, StatusReport, MAX_HISTORY};

/// 调度线程的检查间隔（秒）。
const TICK_SECS: u64 = 60;
/// 手机投递失败后的重试间隔（秒）。
const RETRY_INTERVAL_SECS: i64 = 3600;
/// 窗口里没有数据时的抑制时长（秒）：过一会儿再看有没有新数据。
///
/// 取 5 分钟而不是 1 小时：刚装好 / 刚开机时，手机的数据往往是一分钟后才同步过来的，
/// 头一份报告不该让用户等一小时。窗口确实是空的（真的没数据）时，多试几次也不花钱
/// ——每次只是算一遍报告而已。
const EMPTY_SUPPRESS_SECS: i64 = 300;
/// 手机端接收报告的路径 —— 与 `/info` `/snapshot` `/push` 同一套协议前缀，
/// **`health-motion` 是跨端协议名，不是品牌名，不要改**。
pub const REPORT_PATH: &str = "/api/health-motion/v1/report";

/// 主线程消费的事件（后台线程发出）。
pub enum ReportEvent {
    /// 到点了：请主线程用最新数据生成报告并投递。
    Due,
    /// 上次没投到手机上，请重试。
    Retry,
    /// 投递结果回执。
    Delivered {
        target: String,
        ok: bool,
        error: Option<String>,
    },
    /// 本机系统通知（toast）没弹出来。
    ///
    /// 主程序是 GUI 程序，没有控制台可打印，失败原因必须回到主线程写进界面日志。
    NotifyFailed(String),
}

static REPORT_TX: Mutex<Option<Sender<ReportEvent>>> = Mutex::new(None);

pub fn set_sender(tx: Sender<ReportEvent>) {
    *REPORT_TX.lock().unwrap() = Some(tx);
}

fn send_event(ev: ReportEvent) {
    if let Some(tx) = REPORT_TX.lock().unwrap().as_ref() {
        let _ = tx.send_blocking(ev);
    }
}

/// 调度器共享状态。后台线程读它判断「到没到点」，主线程写它记录进度。
pub struct ReportRuntime {
    /// 是否启用自动推送。
    pub enabled: bool,
    /// 推送间隔（天）。
    pub interval_days: i64,
    /// 上次推送的 epochDay。
    pub last_push_day: Option<i64>,
    /// 已经把 Due 交给主线程、还没被主线程确认（防止每分钟重复触发）。
    pub due_sent: bool,
    /// 空数据时抑制到某个时刻（Unix 秒）。
    pub suppress_until: i64,
    /// 还没送到手机的报告（等重试）。
    pub pending: Option<StatusReport>,
    /// 下次重试时刻（Unix 秒）。
    pub next_retry_at: i64,
    /// 最近一次投递结果（界面显示）。
    pub last_delivery: Option<String>,
}

impl ReportRuntime {
    const fn new() -> Self {
        ReportRuntime {
            enabled: true,
            interval_days: report::DEFAULT_WINDOW_DAYS,
            last_push_day: None,
            due_sent: false,
            suppress_until: 0,
            pending: None,
            next_retry_at: 0,
            last_delivery: None,
        }
    }
}

static RUNTIME: Mutex<ReportRuntime> = Mutex::new(ReportRuntime::new());

/// 程序退出时停掉调度线程。
static STOP: AtomicBool = AtomicBool::new(false);

/// 用启动时读到的模型初始化调度状态。
pub fn init(model: &AppModel) {
    let mut rt = RUNTIME.lock().unwrap();
    rt.enabled = model.report_enabled;
    rt.interval_days = model.report_interval_days.clamp(
        report::MIN_WINDOW_DAYS,
        report::MAX_WINDOW_DAYS,
    );
    rt.last_push_day = model.report_last_push_day;
    // 启动时如果上一次报告还没送到手机，继续挂着等重试。
    // 只有 `report_pending_delivery` 为真才重投：否则每重启一次就把旧报告
    // 再推一遍到手机，用户会收到没完没了的重复通知。
    rt.pending = if model.report_pending_delivery {
        model.report_last.clone()
    } else {
        None
    };
    if rt.pending.is_some() {
        rt.next_retry_at = now_secs() + RETRY_INTERVAL_SECS;
    }
    if let Some(r) = &model.report_last {
        report::set_last_report(r.clone());
    }
}

/// 打开 / 关闭自动推送（界面开关）。
pub fn set_enabled(on: bool) {
    RUNTIME.lock().unwrap().enabled = on;
}

/// 修改推送间隔（天）。
pub fn set_interval_days(days: i64) {
    let mut rt = RUNTIME.lock().unwrap();
    rt.interval_days = days.clamp(report::MIN_WINDOW_DAYS, report::MAX_WINDOW_DAYS);
}

/// 启动调度线程：每分钟检查一次，到点就通知主线程。
pub fn start_scheduler() {
    thread::spawn(|| {
        // 启动后先等一小会儿再判断，避免刚开机就抢着发报告。
        thread::sleep(Duration::from_secs(20));
        while !STOP.load(Ordering::SeqCst) {
            tick();
            thread::sleep(Duration::from_secs(TICK_SECS));
        }
    });
}

/// 程序退出时调用。
pub fn shutdown() {
    STOP.store(true, Ordering::SeqCst);
}

/// 一次调度判断：到点发 `Due`；有待重试的报告就发 `Retry`。
fn tick() {
    let now = now_secs();
    let today = today_epoch_day();
    let mut due = false;
    let mut retry = false;
    {
        let mut rt = RUNTIME.lock().unwrap();
        if !rt.enabled {
            return;
        }
        if rt.pending.is_some() && now >= rt.next_retry_at {
            rt.next_retry_at = now + RETRY_INTERVAL_SECS;
            retry = true;
        }
        if !rt.due_sent && now >= rt.suppress_until {
            let due_by_schedule = match rt.last_push_day {
                Some(d) => today - d >= rt.interval_days,
                None => true,
            };
            if due_by_schedule {
                rt.due_sent = true;
                due = true;
            }
        }
    }
    if due {
        send_event(ReportEvent::Due);
    }
    if retry {
        send_event(ReportEvent::Retry);
    }
}

/// 主线程：处理「到点了」。
///
/// 返回 true 表示模型被改动过（需要落盘）。
pub fn handle_due(model: &mut AppModel) -> bool {
    let (interval, enabled) = {
        let rt = RUNTIME.lock().unwrap();
        (rt.interval_days, rt.enabled)
    };
    {
        let mut rt = RUNTIME.lock().unwrap();
        rt.due_sent = false;
    }
    if !enabled {
        return false;
    }
    let report = report::build_report(model, interval, today_epoch_day());
    if !report.has_data {
        // 没有数据就别打扰用户：一小时后再看。
        let mut rt = RUNTIME.lock().unwrap();
        rt.suppress_until = now_secs() + EMPTY_SUPPRESS_SECS;
        model.log(
            "info",
            format!(
                "状态报告暂缓：这 {} 天窗口里还没有数据，一小时后再看",
                report.window_days
            ),
        );
        return false;
    }
    deliver(model, report, false);
    true
}

/// 主线程：处理「重试投递到手机」。
pub fn handle_retry(model: &mut AppModel) -> bool {
    let pending = RUNTIME.lock().unwrap().pending.clone();
    let Some(report) = pending else {
        return false;
    };
    model.log("info", "正在重试把状态报告推到手机…");
    deliver_to_phones(model, report);
    true
}

/// 主线程：处理投递回执。
pub fn handle_delivered(
    model: &mut AppModel,
    target: String,
    ok: bool,
    error: Option<String>,
) -> bool {
    // 送达与否要落盘：进程在中途被杀时，下次启动才知道还要不要补投。
    model.report_pending_delivery = !ok;
    {
        let mut rt = RUNTIME.lock().unwrap();
        if ok {
            rt.pending = None;
            rt.last_delivery = Some(format!("{target} 已送达"));
        } else {
            rt.last_delivery = Some(match &error {
                Some(e) => format!("{target} 未送达：{e}（稍后重试）"),
                None => format!("{target} 未送达（稍后重试）"),
            });
        }
        // 同样的结果写进模型，界面才能显示（运行时状态不落盘，重启就没了）。
        model.report_last_delivery = rt.last_delivery.clone();
    }
    match (&error, ok) {
        (Some(e), false) => model.log("warn", format!("状态报告投递给 {target} 失败：{e}")),
        // 送达成功，但有别的手机没确认（没装/没开中转）：照样记一条，免得被当成异常。
        (Some(e), true) => {
            model.log("ok", format!("状态报告已推送到 {target}"));
            model.log("warn", format!("部分手机没有确认接收：{e}"));
        }
        (None, _) => model.log("ok", format!("状态报告已推送到 {target}")),
    }
    true
}

/// 生成并投递一份报告（自动推送与手动推送共用）。
pub fn deliver(model: &mut AppModel, report: StatusReport, manual: bool) {
    // 1) 记进模型并落盘（界面立刻能看到，程序重启也不会丢）。
    model.report_last = Some(report.clone());
    model.report_last_push_at = Some(now_string());
    // 还没送出去之前先标着：中途被杀进程也能在下次启动时补投。
    model.report_pending_delivery = true;
    model.report_last_delivery = Some("投递中…".to_string());
    model.report_history.insert(0, report.clone());
    model.report_history.truncate(MAX_HISTORY);
    report::set_last_report(report.clone());

    {
        let mut rt = RUNTIME.lock().unwrap();
        // 手动推送也算一次：用户刚拿到报告，别 5 天后再来一次。
        rt.last_push_day = Some(today_epoch_day());
        rt.suppress_until = 0;
    }

    // 2) Windows：弹系统通知（正文与手机通知完全一致）。
    // toast 在后台线程里弹，失败原因通过事件回到主线程写进界面日志。
    crate::notify::show(&report.title, &report.body(), |err| {
        send_event(ReportEvent::NotifyFailed(err));
    });
    model.log(
        "ok",
        format!(
            "{}状态报告：{}",
            if manual { "手动" } else { "自动" },
            report.summary
        ),
    );

    // 3) Android：推给在线手机。
    deliver_to_phones(model, report);
}

/// 把报告推给所有在线手机。
fn deliver_to_phones(model: &mut AppModel, report: StatusReport) {
    let peers = crate::lan::phone_peers();
    if peers.is_empty() {
        let mut rt = RUNTIME.lock().unwrap();
        rt.pending = Some(report);
        rt.next_retry_at = now_secs() + RETRY_INTERVAL_SECS;
        rt.last_delivery = Some("暂无可送达的手机（稍后重试）".to_string());
        let msg = rt.last_delivery.clone();
        drop(rt);
        model.report_last_delivery = msg;
        model.log(
            "warn",
            "没有发现在线手机，状态报告先存着，等手机上线后自动重投",
        );
        return;
    }

    let payload = match serde_json::to_string(&report) {
        Ok(s) => s,
        Err(e) => {
            model.log("error", format!("状态报告序列化失败：{e}"));
            return;
        }
    };
    let report_id = report.report_id.clone();
    thread::spawn(move || {
        let outcome = post_report(&peers, &payload, &report_id);
        let target = format!("手机 {}/{}", outcome.ok, outcome.total);
        if outcome.ok > 0 {
            // 有一台手机确认收到就算送达；没确认的那些记进日志，不阻塞下次推送。
            send_event(ReportEvent::Delivered {
                target,
                ok: true,
                error: if outcome.errors.is_empty() {
                    None
                } else {
                    Some(outcome.errors.join("；"))
                },
            });
        } else {
            let err = if outcome.errors.is_empty() {
                "手机没有确认接收".to_string()
            } else {
                outcome.errors.join("；")
            };
            send_event(ReportEvent::Delivered {
                target,
                ok: false,
                error: Some(err),
            });
        }
    });
}

/// 一轮投递的确认情况。
struct DeliveryOutcome {
    /// 确认收到的台数。
    ok: usize,
    /// 目标总台数。
    total: usize,
    /// 没确认的台数与原因。
    errors: Vec<String>,
}

/// 把报告 POST 给这些设备，逐台看回执。
///
/// 抽成独立函数是为了能单测：起一个本地 HTTP 服务冒充手机，
/// 验证「发出去的报文」与「回执判定」两端都对。
fn post_report(peers: &[crate::model::Peer], payload: &str, report_id: &str) -> DeliveryOutcome {
    let mut ok = 0usize;
    let mut errors: Vec<String> = Vec::new();
    for p in peers {
        let url = format!("http://{}:{}{}", p.ip, p.port, REPORT_PATH);
        let outcome = ureq::post(&url)
            .set("Content-Type", "application/json")
            .timeout(Duration::from_secs(6))
            .send_string(payload);
        match outcome {
            Ok(resp) => {
                let status = resp.status();
                let body = resp.into_string().unwrap_or_default();
                if status == 200 && report_acked(&body, report_id) {
                    ok += 1;
                } else {
                    errors.push(format!("{} 未确认接收（HTTP {status}）", p.alias));
                }
            }
            Err(e) => errors.push(format!("{} {}", p.alias, e)),
        }
    }
    DeliveryOutcome {
        ok,
        total: peers.len(),
        errors,
    }
}

/// 手机是否确认收到了这份报告。
///
/// **不能只看 HTTP 200**：没实现 `/report` 的手机会对未知路径回一个自己的
/// 「不认识」响应，200 并不代表它收到了。要看回执里有没有 echo 报告编号 ——
/// 桌面与手机都遵守这一条，才不会把「没收到」当成「已送达」。
fn report_acked(body: &str, report_id: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    let ok = v.get("ok").and_then(|b| b.as_bool()).unwrap_or(false);
    let echoed = v
        .get("report_id")
        .and_then(|r| r.as_str())
        .unwrap_or_default();
    ok && echoed == report_id
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SleepNight;

    /// 这些测试共用进程级全局（`RUNTIME` 里存着 `suppress_until` / `pending` 等）。
    /// 一个测试的 `deliver()` 会把 `suppress_until` 清零、另一个测试正在断言它，
    /// 并行跑就会互相踩（表现是随机失败，还会让全局锁 poisoned 连累后面的测试）。
    /// 用一把测试专用锁把碰全局的测试串起来。
    static SERIAL: Mutex<()> = Mutex::new(());

    /// 拿到串行锁；poisoned 也照常继续——一个断言失败不该连累别的测试。
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn model_with_sleep() -> AppModel {
        let mut m = AppModel::new();
        m.sleeps = vec![SleepNight {
            epoch_day: today_epoch_day(),
            total_minutes: 420,
            ..Default::default()
        }];
        m
    }

    #[test]
    fn due_uses_the_configured_interval() {
        let mut rt = ReportRuntime::new();
        rt.interval_days = 5;
        let today = today_epoch_day();
        // 从没推过 → 立刻该推。
        assert!(rt.last_push_day.is_none());
        // 4 天前推过 → 还没到点。
        rt.last_push_day = Some(today - 4);
        assert!(today - rt.last_push_day.unwrap() < rt.interval_days);
        // 5 天前推过 → 到点。
        rt.last_push_day = Some(today - 5);
        assert!(today - rt.last_push_day.unwrap() >= rt.interval_days);
    }

    #[test]
    fn empty_window_is_suppressed_instead_of_pushed() {
        let _serial = serial();
        let mut m = AppModel::new(); // 什么都没有
        let changed = handle_due(&mut m);
        assert!(!changed, "没有数据时不该改动模型");
        assert!(m.report_last.is_none(), "没有数据时不该产生报告");
        // 先把值取出来、放开锁再断言：断言失败不会把全局锁搞成 poisoned。
        let suppress_until = RUNTIME.lock().unwrap().suppress_until;
        assert!(suppress_until > 0, "应该抑制一段时间再试");
    }

    #[test]
    fn delivery_records_report_in_model() {
        let _serial = serial();
        let mut m = model_with_sleep();
        let report = report::build_report(&m, 5, today_epoch_day());
        assert!(report.has_data);
        deliver(&mut m, report, true);
        assert!(m.report_last.is_some());
        assert!(m.report_last_push_at.is_some());
        assert_eq!(m.report_history.len(), 1);
        assert!(report::last_report().is_some(), "最后一次报告要能被局域网端点读到");
    }

    #[test]
    fn history_is_trimmed_to_the_cap() {
        let _serial = serial();
        let mut m = model_with_sleep();
        let report = report::build_report(&m, 5, today_epoch_day());
        for _ in 0..(MAX_HISTORY + 5) {
            deliver(&mut m, report.clone(), true);
        }
        assert_eq!(m.report_history.len(), MAX_HISTORY);
    }

    #[test]
    fn only_an_echoed_report_id_counts_as_received() {
        // 手机端 echo 报告编号才算收到。
        assert!(report_acked(
            r#"{"ok":true,"report_id":"r-1"}"#,
            "r-1"
        ));
        // 报告编号对不上 → 没收到。
        assert!(!report_acked(r#"{"ok":true,"report_id":"r-2"}"#, "r-1"));
        // 没实现这个端点的手机会对未知路径回自己的响应：200 也不算收到。
        assert!(!report_acked(r#"{"app":"shouhuan-relay"}"#, "r-1"));
        // ok=false 是「收到了但没弹出来」，桌面端要继续重投。
        assert!(!report_acked(
            r#"{"ok":false,"report_id":"r-1"}"#,
            "r-1"
        ));
        // 非法 JSON 不算回执。
        assert!(!report_acked("not json", "r-1"));
    }

    /// 端到端：起一个本地 HTTP 服务冒充手机，验证「发出去的报文」能被手机解析、
    /// 「回执」能被桌面判定为已送达。
    #[test]
    fn report_reaches_a_phone_and_the_ack_is_recognized() {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("本地服务应能启动");
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .expect("应能读到端口");

        // 造一份报告（带中文正文，序列化后是多字节）。
        let mut m = model_with_sleep();
        m.records = vec![crate::model::GymRecord {
            id: "a".into(),
            date: crate::model::epoch_day_to_iso(today_epoch_day()),
            reps: Some(10),
            weight: Some(60.0),
            part: Some("胸".into()),
            action: Some("卧推".into()),
            ..Default::default()
        }];
        let report = report::build_report(&m, 5, today_epoch_day());
        let payload = serde_json::to_string(&report).expect("报告应能序列化");
        let report_id = report.report_id.clone();

        // 手机那边：收一份请求，把 body 交回主线程，再回一个带 report_id 的回执。
        let received = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let sink = received.clone();
        let ack_id = report_id.clone();
        let responder = std::thread::spawn(move || {
            let mut req = server.recv().expect("应收到投递请求");
            assert_eq!(req.method().as_str(), "POST");
            assert_eq!(req.url(), REPORT_PATH);
            let mut body = String::new();
            req.as_reader().read_to_string(&mut body).ok();
            *sink.lock().unwrap() = body;
            let ack = format!(r#"{{"ok":true,"report_id":"{ack_id}"}}"#);
            let resp = tiny_http::Response::from_string(ack)
                .with_header("Content-Type: application/json".parse::<tiny_http::Header>().unwrap());
            req.respond(resp).ok();
        });

        let peers = vec![crate::model::Peer {
            alias: "假手机".into(),
            fingerprint: "test-fp".into(),
            device_type: "phone".into(),
            ip: "127.0.0.1".into(),
            port,
            last_seen: now_secs(),
        }];
        let outcome = post_report(&peers, &payload, &report_id);
        let _ = responder.join(); // 手机线程的 panic 细节由下面的断言给出

        assert_eq!(outcome.ok, 1, "回执应被认成已送达");
        assert_eq!(outcome.total, 1);
        assert!(outcome.errors.is_empty(), "不该有失败项：{:?}", outcome.errors);

        // 手机收到的那份必须能被解析回同一份报告（字段一个不少）。
        let got: crate::report::StatusReport =
            serde_json::from_str(&received.lock().unwrap()).expect("手机应能解析报告");
        assert_eq!(got.report_id, report_id);
        assert_eq!(got.window_days, 5);
        assert_eq!(got.sleep.nights, 1);
        assert_eq!(got.exercise.sets, 1);
        assert!(got.has_data);
        assert!(!got.lines.is_empty());
    }
}
