//! A 股行情拉取（腾讯 `qt.gtimg.cn`，免 key），给桌面组件的「行情」卡片供数。
//!
//! 节奏：**交易时段（周一至周五 09:20–15:10）每 3 分钟**，其余时间每 30 分钟
//! 挂机保底（收盘后数据不变，只为明天开盘前有数可看）。
//!
//! 数据源：`https://qt.gtimg.cn/q=sh000001,sz399001,...`，返回 GBK 编码的
//! `v_代码="1~名称~代码~现价~昨收~今开~...~涨跌~涨跌幅~...";` 行。
//! 关注列表存 state.json 的 `stock_symbols`（改完重启主程序生效），
//! 默认：上证指数 / 深证成指 / 创业板指 / 沪深300。

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use serde::{Deserialize, Serialize};

use crate::model::AppModel;

/// 交易时段刷新间隔（秒）。
const TRADING_INTERVAL_SECS: u64 = 180;
/// 非交易时段保底间隔（秒）。
const IDLE_INTERVAL_SECS: u64 = 1800;
/// 启动后的首次拉取延迟（秒）。
const FIRST_DELAY_SECS: u64 = 8;

/// 主线程消费的事件。
pub enum StockEvent {
    /// 拉到了一份新行情（模型更新 + 落盘）。
    Updated(Vec<StockQuote>),
    /// 上次成功之后第一次失败（只写一次日志，不刷屏）。
    Failed(String),
}

/// 一只标的的行情快照（字段名 = state.json 契约）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StockQuote {
    /// 腾讯行情代码（如 sh000001）。
    pub symbol: String,
    /// 名称（API 返回，如「上证指数」）。
    pub name: String,
    pub price: f64,
    /// 涨跌幅 %（正=涨）。
    pub change_pct: f64,
    /// 拉取时刻 UTC 毫秒。
    pub updated_ms: i64,
}

static SYMBOLS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static TX: Mutex<Option<Sender<StockEvent>>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);
static LAST_OK: AtomicBool = AtomicBool::new(true);

/// 用启动时读到的模型初始化关注列表。
pub fn init(model: &AppModel) {
    *SYMBOLS.lock().unwrap() = model.stock_symbols.clone();
}

pub fn set_sender(tx: Sender<StockEvent>) {
    *TX.lock().unwrap() = Some(tx);
}

fn send_event(ev: StockEvent) {
    if let Some(tx) = TX.lock().unwrap().as_ref() {
        let _ = tx.send_blocking(ev);
    }
}

pub fn shutdown() {
    STOP.store(true, Ordering::Relaxed);
}

pub fn start_polling() {
    thread::spawn(|| {
        let mut first = true;
        loop {
            let wait = if first {
                first = false;
                Duration::from_secs(FIRST_DELAY_SECS)
            } else {
                Duration::from_secs(if in_trading_hours() {
                    TRADING_INTERVAL_SECS
                } else {
                    IDLE_INTERVAL_SECS
                })
            };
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
            match fetch() {
                Ok(list) => {
                    LAST_OK.store(true, Ordering::Relaxed);
                    send_event(StockEvent::Updated(list));
                }
                Err(e) => {
                    if LAST_OK.swap(false, Ordering::Relaxed) {
                        send_event(StockEvent::Failed(format!("行情拉取失败：{e}")));
                    }
                }
            }
        }
    });
}

/// 主线程应用事件（落盘由调用方负责）。
pub fn apply_event(m: &mut AppModel, ev: StockEvent) {
    match ev {
        StockEvent::Updated(list) => m.stocks = list,
        StockEvent::Failed(msg) => m.log("warn", msg),
    }
}

// ================================================================ 拉取

fn fetch() -> anyhow::Result<Vec<StockQuote>> {
    let symbols = SYMBOLS.lock().unwrap().clone();
    if symbols.is_empty() {
        anyhow::bail!("关注列表为空");
    }
    let url = format!("https://qt.gtimg.cn/q={}", symbols.join(","));
    // 腾讯返回 GBK：必须拿原始字节再解码；ureq 的 into_string() 会按 UTF-8
    // 强转（中文直接乱码且不可逆），不能用。
    let resp = ureq::get(&url).call()?;
    let mut raw = Vec::new();
    resp.into_reader().take(1 << 20).read_to_end(&mut raw)?;
    let (text, _, had_errors) = encoding_rs::GBK.decode(&raw);
    if had_errors {
        anyhow::bail!("行情响应不是合法 GBK");
    }

    let now = utc_millis();
    let mut out = Vec::new();
    for line in text.split(';') {
        let Some((tag, data)) = line.split_once('=') else {
            continue;
        };
        // tag 形如 v_sh000001
        let symbol = tag.trim().strip_prefix("v_").unwrap_or(tag.trim()).to_string();
        // 行尾是 `";`：引号和分号一起剥
        let data = data.trim().trim_matches(|c| c == '"' || c == ';');
        let f: Vec<&str> = data.split('~').collect();
        if f.len() < 33 {
            continue;
        }
        let name = f[1].trim().to_string();
        let price = f[3].parse::<f64>().unwrap_or(f64::NAN);
        let change_pct = f[32].parse::<f64>().unwrap_or(f64::NAN);
        if name.is_empty() || price.is_nan() {
            continue;
        }
        out.push(StockQuote {
            symbol,
            name,
            price,
            change_pct,
            updated_ms: now,
        });
    }
    if out.is_empty() {
        anyhow::bail!("响应里没有可解析的行情");
    }
    // 按关注列表的顺序排（API 返回顺序一致，但保险起见重排一次）
    out.sort_by_key(|q| {
        symbols
            .iter()
            .position(|s| s.eq_ignore_ascii_case(&q.symbol))
            .unwrap_or(usize::MAX)
    });
    Ok(out)
}

/// 现在是否在 A 股交易时段附近（周一至周五 09:20–15:10，东八区）。
fn in_trading_hours() -> bool {
    let ms = utc_millis() + 8 * 3600 * 1000;
    let days = ms.div_euclid(86_400_000);
    let tod_min = ms.rem_euclid(86_400_000) / 60_000;
    let weekday = (days + 3).rem_euclid(7); // 0=周一（1970-01-01 是周四）
    weekday <= 4 && (560..=910).contains(&tod_min) // 09:20..15:10（含集合竞价）
}

fn utc_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn trading_hours_weekday_logic() {
        // 2026-12-08（周二）10:00 北京时间 = 02:00 UTC
        let ms = 1_796_695_200_000i64;
        let days = ms.div_euclid(86_400_000);
        let tod_min = ms.rem_euclid(86_400_000) / 60_000;
        let weekday = (days + 3).rem_euclid(7);
        assert_eq!(weekday, 1); // 周二
        assert_eq!(tod_min, 120);
    }

    #[test]
    fn parse_tencent_quote_line() {
        // 构造一行简化响应（字段名/位置与真实接口一致：1~名称~代码~现价~…~涨跌幅）
        let mut f = vec!["1"; 33];
        f[1] = "上证指数";
        f[3] = "3395.69";
        f[32] = "0.46";
        let data = f.join("~");
        let line = format!("v_sh000001=\"{data}\";");
        let (tag, d) = line.split_once('=').unwrap();
        let symbol = tag.trim().strip_prefix("v_").unwrap().to_string();
        let fields: Vec<&str> = d
            .trim()
            .trim_matches(|c| c == '"' || c == ';')
            .split('~')
            .collect();
        assert_eq!(symbol, "sh000001");
        assert_eq!(fields[1], "上证指数");
        assert_eq!(fields[3].parse::<f64>().unwrap(), 3395.69);
        assert_eq!(fields[32].parse::<f64>().unwrap(), 0.46);
    }

    #[test]
    fn gbk_roundtrip() {
        // 「上证指数」的 GBK 字节 → 正确解码（第三个返回值是 had_errors）
        let raw_gbk: &[u8] = &[0xC9, 0xCF, 0xD6, 0xA4, 0xD6, 0xB8, 0xCA, 0xFD];
        let (text, _, had_errors) = encoding_rs::GBK.decode(raw_gbk);
        assert!(!had_errors);
        assert_eq!(text, "上证指数");
    }
}
