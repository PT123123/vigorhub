//! 解析手环应用（shouhuan）的 DataStore protobuf，提取其中的 CSV 字符串历史数据。
//!
//! 手环应用把数据存进 `files/datastore/band.preferences_pb`，是一个 `PreferenceMap`：
//! - `device_name` / `device_mac`：普通字符串
//! - `sleep_history`：CSV，每行 9 列 `epochDay,totalMinutes,score,bedMinutes,wakeMinutes,deepMinutes,lightMinutes,remMinutes,awakeMinutes`
//! - `heart_rate_series`：CSV，每行 2 列 `atMillis,bpm`
//! - `measure_history`：CSV，每行 3 列 `bpm,finishedAtMillis,durationSec`（手环 BLE 测量）
//! - `ppg_measure_history`：CSV，每行 4 列 `bpm,finishedAtMillis,durationSec,quality`
//!   （手机摄像头 + 闪光灯 PPG 测量）
//!
//! 两个测量 key **刻意分开**：`measure_history` 的 3 列是跨端契约，给它追加
//! 一列来源会让旧版手机端/桌面端把整批记录丢掉。桌面端靠 key 名判断来源，
//! 再把两份合并成一条带 `source` 的时间线。

use std::collections::HashMap;

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::datastore;
use crate::model::{HrSample, Measure, SleepNight};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ShouhuanData {
    pub sleeps: Vec<SleepNight>,
    pub hr_samples: Vec<HrSample>,
    /// 手环 + 手机闪光灯的测量记录，逐条带 `Measure.source`。
    pub measures: Vec<Measure>,
    pub device_name: Option<String>,
    pub device_mac: Option<String>,
}

pub fn parse_pb(bytes: &[u8]) -> Result<ShouhuanData> {
    let prefs: HashMap<String, Value> = datastore::parse_preferences(bytes)
        .map_err(|e| anyhow!("手环 DataStore 解析失败：{e}"))?;

    let sleeps = parse_sleep(prefs.get("sleep_history").and_then(|v| v.as_str()));
    let hr = parse_hr(prefs.get("heart_rate_series").and_then(|v| v.as_str()));
    let mut measures = parse_measure(
        prefs.get("measure_history").and_then(|v| v.as_str()),
        "band",
    );
    measures.extend(parse_ppg_measure(
        prefs.get("ppg_measure_history").and_then(|v| v.as_str()),
    ));
    let device_name = prefs
        .get("device_name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let device_mac = prefs
        .get("device_mac")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Ok(ShouhuanData {
        sleeps,
        hr_samples: hr,
        measures,
        device_name,
        device_mac,
    })
}

/// 睡眠：9 列 CSV
fn parse_sleep(raw: Option<&str>) -> Vec<SleepNight> {
    let mut out = Vec::new();
    let Some(raw) = raw else {
        return out;
    };
    for line in raw.lines() {
        let p: Vec<&str> = line.split(',').collect();
        if p.len() != 9 {
            continue;
        }
        let n: Vec<i64> = p.iter().filter_map(|x| x.trim().parse::<i64>().ok()).collect();
        if n.len() != 9 {
            continue;
        }
        out.push(SleepNight {
            epoch_day: n[0],
            total_minutes: n[1],
            score: n[2],
            bed_minutes: n[3],
            wake_minutes: n[4],
            deep_minutes: n[5],
            light_minutes: n[6],
            rem_minutes: n[7],
            awake_minutes: n[8],
        });
    }
    out
}

/// 心率分钟样本：2 列 CSV
fn parse_hr(raw: Option<&str>) -> Vec<HrSample> {
    let mut out = Vec::new();
    let Some(raw) = raw else {
        return out;
    };
    for line in raw.lines() {
        let p: Vec<&str> = line.split(',').collect();
        if p.len() != 2 {
            continue;
        }
        let at = p[0].trim().parse::<i64>().ok();
        let bpm = p[1].trim().parse::<i64>().ok();
        if let (Some(at), Some(bpm)) = (at, bpm) {
            out.push(HrSample { at_millis: at, bpm });
        }
    }
    out
}

/// 手环心率测量记录：3 列 CSV。`source` 由调用方给（固定 "band"）。
fn parse_measure(raw: Option<&str>, source: &str) -> Vec<Measure> {
    let mut out = Vec::new();
    let Some(raw) = raw else {
        return out;
    };
    for line in raw.lines() {
        let p: Vec<&str> = line.split(',').collect();
        if p.len() != 3 {
            continue;
        }
        let bpm = p[0].trim().parse::<i64>().ok();
        let fin = p[1].trim().parse::<i64>().ok();
        let dur = p[2].trim().parse::<i64>().ok();
        if let (Some(bpm), Some(fin), Some(dur)) = (bpm, fin, dur) {
            out.push(Measure {
                bpm,
                finished_at_millis: fin,
                duration_sec: dur,
                source: Some(source.to_string()),
                quality: None,
            });
        }
    }
    out
}

/// 手机闪光灯 PPG 测量记录：4 列 CSV（兼容早期 3 列，quality 记 None）。
///
/// 列数判断只作用于这个**独立 key**，不会碰 `measure_history` 的 3 列契约。
fn parse_ppg_measure(raw: Option<&str>) -> Vec<Measure> {
    let mut out = Vec::new();
    let Some(raw) = raw else {
        return out;
    };
    for line in raw.lines() {
        let p: Vec<&str> = line.split(',').collect();
        if p.len() != 3 && p.len() != 4 {
            continue;
        }
        let bpm = p[0].trim().parse::<i64>().ok();
        let fin = p[1].trim().parse::<i64>().ok();
        let dur = p[2].trim().parse::<i64>().ok();
        let quality = p.get(3).and_then(|s| s.trim().parse::<i64>().ok());
        if let (Some(bpm), Some(fin), Some(dur)) = (bpm, fin, dur) {
            out.push(Measure {
                bpm,
                finished_at_millis: fin,
                duration_sec: dur,
                source: Some("phone_ppg".to_string()),
                quality,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn enc_len_field(field: u64, data: &[u8], out: &mut Vec<u8>) {
        enc_varint((field << 3) | 2, out);
        enc_varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }
    fn enc_str_entry(key: &str, val: &str) -> Vec<u8> {
        let mut entry = Vec::new();
        enc_len_field(1, key.as_bytes(), &mut entry);
        let mut value_msg = Vec::new();
        enc_len_field(5, val.as_bytes(), &mut value_msg);
        enc_len_field(2, &value_msg, &mut entry);
        entry
    }
    fn build_prefs(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = Vec::new();
        for (k, v) in entries {
            let e = enc_str_entry(k, v);
            enc_len_field(1, &e, &mut buf);
        }
        buf
    }

    #[test]
    fn parse_full_snapshot() {
        let buf = build_prefs(&[
            (
                "sleep_history",
                "1,480,90,500,30,120,300,40,10\n2,460,85,500,40,100,280,30,20",
            ),
            ("heart_rate_series", "1700000000000,72\n1700000003600,75"),
            ("measure_history", "80,1700000000000,30"),
            ("device_name", "Mi Band 7"),
            ("device_mac", "AA:BB:CC:DD:EE:FF"),
        ]);
        let d = parse_pb(&buf).unwrap();
        assert_eq!(d.sleeps.len(), 2);
        assert_eq!(d.sleeps[0].epoch_day, 1);
        assert_eq!(d.sleeps[0].total_minutes, 480);
        assert_eq!(d.sleeps[0].deep_minutes, 120);
        assert_eq!(d.sleeps[1].score, 85);

        assert_eq!(d.hr_samples.len(), 2);
        assert_eq!(d.hr_samples[0].at_millis, 1_700_000_000_000);
        assert_eq!(d.hr_samples[0].bpm, 72);
        assert_eq!(d.hr_samples[1].bpm, 75);

        assert_eq!(d.measures.len(), 1);
        assert_eq!(d.measures[0].bpm, 80);
        assert_eq!(d.measures[0].duration_sec, 30);
        assert_eq!(d.measures[0].source_id(), "band");
        assert_eq!(d.measures[0].quality, None);

        assert_eq!(d.device_name.as_deref(), Some("Mi Band 7"));
        assert_eq!(d.device_mac.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
    }

    #[test]
    fn parse_merges_ppg_history_with_source_and_quality() {
        let buf = build_prefs(&[
            ("measure_history", "80,1700000000000,30"),
            (
                "ppg_measure_history",
                "76,1700000005000,20,87\n74,1700000009000,15,62",
            ),
        ]);
        let d = parse_pb(&buf).unwrap();
        assert_eq!(d.measures.len(), 3);
        let ppg: Vec<&Measure> = d
            .measures
            .iter()
            .filter(|m| m.source_id() == "phone_ppg")
            .collect();
        assert_eq!(ppg.len(), 2);
        assert_eq!(ppg[0].bpm, 76);
        assert_eq!(ppg[0].quality, Some(87));
        assert_eq!(ppg[0].source_label(), "手机闪光灯");
        assert_eq!(d.measures[0].source_id(), "band");
    }

    #[test]
    fn parse_ppg_accepts_three_column_legacy_rows() {
        let buf = build_prefs(&[("ppg_measure_history", "70,1700000000000,20")]);
        let d = parse_pb(&buf).unwrap();
        assert_eq!(d.measures.len(), 1);
        assert_eq!(d.measures[0].quality, None);
        assert_eq!(d.measures[0].source_id(), "phone_ppg");
    }

    #[test]
    fn parse_handles_ragged_and_empty_lines() {
        // 含表头行（非数字）与空行：应被安全跳过，不丢数据
        let buf = build_prefs(&[(
            "heart_rate_series",
            "atMillis,bpm\n1700000000000,72\n\n1700000003600,75\n",
        )]);
        let d = parse_pb(&buf).unwrap();
        assert_eq!(d.hr_samples.len(), 2);
    }

    #[test]
    fn parse_missing_keys_gives_empty() {
        let buf = build_prefs(&[("device_name", "X")]);
        let d = parse_pb(&buf).unwrap();
        assert!(d.sleeps.is_empty());
        assert!(d.hr_samples.is_empty());
        assert!(d.measures.is_empty());
        assert_eq!(d.device_name.as_deref(), Some("X"));
        assert_eq!(d.device_mac, None);
    }
}
