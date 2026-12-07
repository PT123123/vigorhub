//! 天气拉取（Open-Meteo，免 key），给桌面组件的「天气」卡片供数。
//!
//! 节奏：**每 30 分钟**一次；城市坐标经 geocoding API 由 `weather_city`
//! （中文名）解析并缓存进 state.json（`weather_geo_city/lat/lon`），
//! 缓存命中后不再调 geocoding。
//!
//! 线程分工与 LAN / ActivityWatch / 报告推送一致：后台线程只做网络 IO
//! 并发事件，主线程在 main.rs 的事件循环里更新模型、落盘（落盘即通知
//! GlassDeck 重绘）。
//!
//! 城市配置改法：改 state.json 的 `weather_city` 后重启主程序（模型在
//! 启动时读盘；运行中改盘上文件会被下次落盘覆盖）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use serde::{Deserialize, Serialize};

use crate::model::AppModel;

/// 刷新间隔（秒）。天气 30 分钟足够；Open-Meteo 免费额度也友好。
const INTERVAL_SECS: u64 = 1800;
/// 启动后的首次拉取延迟（秒）：让 LAN/AW 先起来，别抢启动窗口。
const FIRST_DELAY_SECS: u64 = 5;

/// 主线程消费的事件。
pub enum WeatherEvent {
    /// 拉到了一份新天气（模型更新 + 落盘）。
    Updated(WeatherNow),
    /// 上次成功之后第一次失败（只在这个转折点写一次界面日志，不刷屏）。
    Failed(String),
}

/// 一份天气快照（字段名 = state.json 契约，GlassDeck 直接反序列化）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WeatherNow {
    /// 城市显示名（geocoding 返回的中文名，如「广州市」）。
    pub city: String,
    /// 天气文本（WMO code 映射成中文，如「多云」）。
    pub text: String,
    /// WMO weather code（原始值，调试用）。
    pub code: u16,
    pub temp_c: f64,
    pub feels_c: f64,
    pub humidity: u8,
    pub wind_kmh: f64,
    /// 今日最高 / 最低温。
    pub hi_c: f64,
    pub lo_c: f64,
    /// 拉取时刻 UTC 毫秒。
    pub updated_ms: i64,
}

// ================================================================ 运行时配置

/// 后台线程用的配置快照（init 时从模型拷来；运行中不改）。
struct WeatherCfg {
    city: String,
    geo_city: String,
    lat: Option<f64>,
    lon: Option<f64>,
}

static CFG: Mutex<Option<WeatherCfg>> = Mutex::new(None);
static TX: Mutex<Option<Sender<WeatherEvent>>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);
/// 上一次拉取是否成功（失败告警只在 OK→fail 转折点发一次）。
static LAST_OK: AtomicBool = AtomicBool::new(true);

/// 用启动时读到的模型初始化配置（main.rs 启动序列调用一次）。
pub fn init(model: &AppModel) {
    *CFG.lock().unwrap() = Some(WeatherCfg {
        city: model.weather_city.clone(),
        geo_city: model.weather_geo_city.clone(),
        lat: model.weather_lat,
        lon: model.weather_lon,
    });
}

pub fn set_sender(tx: Sender<WeatherEvent>) {
    *TX.lock().unwrap() = Some(tx);
}

fn send_event(ev: WeatherEvent) {
    if let Some(tx) = TX.lock().unwrap().as_ref() {
        let _ = tx.send_blocking(ev);
    }
}

/// 程序退出时停掉轮询线程。
pub fn shutdown() {
    STOP.store(true, Ordering::Relaxed);
}

/// 启动轮询线程（幂等：只起一次）。
pub fn start_polling() {
    thread::spawn(|| {
        let mut first = true;
        loop {
            let wait = if first {
                first = false;
                Duration::from_secs(FIRST_DELAY_SECS)
            } else {
                Duration::from_secs(INTERVAL_SECS)
            };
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
            match fetch() {
                Ok(w) => {
                    LAST_OK.store(true, Ordering::Relaxed);
                    send_event(WeatherEvent::Updated(w));
                }
                Err(e) => {
                    if LAST_OK.swap(false, Ordering::Relaxed) {
                        // 只在成功→失败的转折点报告一次，避免日志每半小时刷一条
                        send_event(WeatherEvent::Failed(format!("天气拉取失败：{e}")));
                    }
                }
            }
        }
    });
}

/// 主线程应用事件（main.rs 事件循环调用；落盘由调用方负责）。
pub fn apply_event(m: &mut AppModel, ev: WeatherEvent) {
    match ev {
        WeatherEvent::Updated(w) => {
            m.weather = Some(w);
            // 坐标缓存回写：city/geo_city/lat/lon 一起落盘，下次不再 geocode
            if let Some(cfg) = CFG.lock().unwrap().as_ref() {
                m.weather_geo_city = cfg.city.clone();
                m.weather_lat = cfg.lat;
                m.weather_lon = cfg.lon;
            }
        }
        WeatherEvent::Failed(msg) => m.log("warn", msg),
    }
}

// ================================================================ 拉取

#[derive(Deserialize)]
struct GeoResp {
    #[serde(default)]
    results: Vec<GeoPlace>,
}

#[derive(Deserialize)]
struct GeoPlace {
    name: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Deserialize)]
struct ForecastResp {
    current: Current,
    daily: Daily,
}

#[derive(Deserialize)]
struct Current {
    temperature_2m: f64,
    #[serde(rename = "relative_humidity_2m")]
    humidity: u8,
    apparent_temperature: f64,
    weather_code: u16,
    wind_speed_10m: f64,
}

#[derive(Deserialize)]
struct Daily {
    #[serde(rename = "temperature_2m_max")]
    t_max: Vec<f64>,
    #[serde(rename = "temperature_2m_min")]
    t_min: Vec<f64>,
}

fn fetch() -> anyhow::Result<WeatherNow> {
    let (city, geo_city, mut lat, mut lon) = {
        let cfg = CFG.lock().unwrap();
        let cfg = cfg.as_ref().ok_or_else(|| anyhow::anyhow!("天气配置未初始化"))?;
        (cfg.city.clone(), cfg.geo_city.clone(), cfg.lat, cfg.lon)
    };

    // 坐标缓存失效（城市改了 / 还没解析过）→ geocoding 一次并更新缓存
    if lat.is_none() || lon.is_none() || geo_city != city {
        let url = format!(
            "https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=zh&format=json",
            urlencode(&city),
        );
        let geo: GeoResp = ureq::get(&url).call()?.into_json()?;
        let place = geo
            .results
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("找不到城市「{city}」的坐标"))?;
        {
            let mut cfg = CFG.lock().unwrap();
            if let Some(c) = cfg.as_mut() {
                c.lat = Some(place.latitude);
                c.lon = Some(place.longitude);
            }
        }
        lat = Some(place.latitude);
        lon = Some(place.longitude);
    }
    let (lat, lon) = (lat.unwrap_or(0.0), lon.unwrap_or(0.0));

    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,relative_humidity_2m,apparent_temperature,weather_code,wind_speed_10m\
         &daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto",
    );
    let resp: ForecastResp = ureq::get(&url).call()?.into_json()?;
    Ok(WeatherNow {
        city,
        text: wmo_text(resp.current.weather_code).to_string(),
        code: resp.current.weather_code,
        temp_c: resp.current.temperature_2m,
        feels_c: resp.current.apparent_temperature,
        humidity: resp.current.humidity,
        wind_kmh: resp.current.wind_speed_10m,
        hi_c: resp.daily.t_max.first().copied().unwrap_or(f64::NAN),
        lo_c: resp.daily.t_min.first().copied().unwrap_or(f64::NAN),
        updated_ms: utc_millis(),
    })
}

/// 极简百分号编码：只处理城市名这种短查询串，够用。
fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// WMO weather code → 中文文本（字符全部在字形图集 charset 里）。
fn wmo_text(code: u16) -> &'static str {
    match code {
        0 => "晴",
        1 => "大部晴",
        2 => "多云",
        3 => "阴",
        45 | 48 => "雾",
        51 | 53 | 55 => "毛毛雨",
        56 | 57 | 66 | 67 => "冻雨",
        61 => "小雨",
        63 => "中雨",
        65 => "大雨",
        71 => "小雪",
        73 => "中雪",
        75 | 77 => "大雪",
        80 => "小阵雨",
        81 => "阵雨",
        82 => "强阵雨",
        85 | 86 => "阵雪",
        95 => "雷阵雨",
        96 | 99 => "雷雨冰雹",
        _ => "未知",
    }
}

fn utc_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urlencode_handles_cjk_and_ascii() {
        assert_eq!(urlencode("广州市"), "%E5%B9%BF%E5%B7%9E%E5%B8%82");
        assert_eq!(urlencode("New-York_1"), "New-York_1");
    }

    #[test]
    fn wmo_text_covers_common_codes() {
        assert_eq!(wmo_text(0), "晴");
        assert_eq!(wmo_text(3), "阴");
        assert_eq!(wmo_text(95), "雷阵雨");
        assert_eq!(wmo_text(999), "未知");
    }
}
