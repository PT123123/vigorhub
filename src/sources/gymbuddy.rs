//! 解析 gymbuddy 的 `fitness_data.json` 快照。
//!
//! 包裹结构：`{ "app": "gymbuddy", "ts": ..., "keys": { "fitness_records_v5": {...}, "fitness_hiit_v2": {...}, "fitness_stair_v2": {...}, "fitness_notes_v1": [...] } }`
//! 兼容老包名（com.gymbuddy / com.example.fitness）的同类结构。

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{GymNote, GymRecord};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GymbuddyData {
    pub records: Vec<GymRecord>,
    pub notes: Vec<GymNote>,
    pub hiit_sessions: Vec<Value>,
    pub stair_sessions: Vec<Value>,
}

pub fn parse_snapshot(text: &str) -> Result<GymbuddyData> {
    let v: Value =
        serde_json::from_str(text).map_err(|e| anyhow!("gymbuddy JSON 解析失败：{e}"))?;
    let keys = v.get("keys").and_then(|k| k.as_object());

    // ---- 训练记录 ----
    let mut records = Vec::new();
    if let Some(arr) = keys
        .and_then(|k| k.get("fitness_records_v5"))
        .and_then(|m| m.get("records"))
        .and_then(|r| r.as_array())
    {
        for item in arr {
            records.push(GymRecord {
                id: str_or(item, "id"),
                date: str_or(item, "date"),
                t: opt_str(item, "t"),
                src: opt_str(item, "src"),
                ts: item.get("ts").and_then(|x| x.as_i64()),
                part: opt_str(item, "part"),
                action: opt_str(item, "action"),
                rest: item.get("rest").and_then(|x| x.as_i64()),
                reps: item.get("reps").and_then(|x| x.as_i64()),
                weight: item.get("weight").and_then(|x| x.as_f64()),
                note: opt_str(item, "note"),
            });
        }
    }

    // ---- 笔记 ----
    let mut notes = Vec::new();
    if let Some(arr) = keys
        .and_then(|k| k.get("fitness_notes_v1"))
        .and_then(|n| n.as_array())
    {
        for item in arr {
            notes.push(GymNote {
                id: str_or(item, "id"),
                content: str_or(item, "content"),
                pinned: item.get("pinned").and_then(|x| x.as_bool()),
                created_at: item.get("createdAt").and_then(|x| x.as_i64()),
                updated_at: item.get("updatedAt").and_then(|x| x.as_i64()),
            });
        }
    }

    // ---- HIIT / 爬楼 ----
    let hiit = extract_sessions(keys.and_then(|k| k.get("fitness_hiit_v2")));
    let stair = extract_sessions(keys.and_then(|k| k.get("fitness_stair_v2")));

    Ok(GymbuddyData {
        records,
        notes,
        hiit_sessions: hiit,
        stair_sessions: stair,
    })
}

/// 取出 `<module>.sessions` 数组；若模块本身就是数组也兼容。
fn extract_sessions(module: Option<&Value>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(m) = module {
        if let Some(arr) = m.get("sessions").and_then(|x| x.as_array()) {
            out.extend(arr.iter().cloned());
        } else if let Some(arr) = m.as_array() {
            out.extend(arr.iter().cloned());
        }
    }
    out
}

fn str_or(v: &Value, k: &str) -> String {
    opt_str(v, k).unwrap_or_default()
}

fn opt_str(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "app": "gymbuddy",
        "ts": 123,
        "keys": {
            "fitness_records_v5": { "records": [
                {"id":"r1","date":"2024-01-01","t":"10:00","src":"gymbuddy","ts":1,
                 "part":"胸","action":"卧推","rest":60,"reps":12,"weight":60.5,"note":"好"}
            ]},
            "fitness_notes_v1": [
                {"id":"n1","content":"多喝水","pinned":true,"createdAt":2,"updatedAt":3}
            ],
            "fitness_hiit_v2": { "sessions": [
                {"date":"2024-01-02","t":"08:00","cal":120}
            ]},
            "fitness_stair_v2": { "sessions": [
                {"date":"2024-01-03","t":"09:00","floors":15}
            ]}
        }
    }"#;

    #[test]
    fn parse_records_and_notes() {
        let d = parse_snapshot(SAMPLE).unwrap();
        assert_eq!(d.records.len(), 1);
        let r = &d.records[0];
        assert_eq!(r.id, "r1");
        assert_eq!(r.date, "2024-01-01");
        assert_eq!(r.part.as_deref(), Some("胸"));
        assert_eq!(r.action.as_deref(), Some("卧推"));
        assert_eq!(r.rest, Some(60));
        assert_eq!(r.reps, Some(12));
        assert_eq!(r.weight, Some(60.5));

        assert_eq!(d.notes.len(), 1);
        assert_eq!(d.notes[0].content, "多喝水");
        assert_eq!(d.notes[0].pinned, Some(true));
        assert_eq!(d.notes[0].created_at, Some(2));
    }

    #[test]
    fn parse_sessions() {
        let d = parse_snapshot(SAMPLE).unwrap();
        assert_eq!(d.hiit_sessions.len(), 1);
        assert_eq!(d.stair_sessions.len(), 1);
        assert_eq!(d.hiit_sessions[0].get("cal").and_then(|x| x.as_i64()), Some(120));
        assert_eq!(d.stair_sessions[0].get("floors").and_then(|x| x.as_i64()), Some(15));
    }

    #[test]
    fn parse_empty_or_missing_keys_is_safe() {
        // 没有 keys 字段
        let d = parse_snapshot(r#"{"app":"gymbuddy"}"#).unwrap();
        assert!(d.records.is_empty());
        assert!(d.notes.is_empty());
        assert!(d.hiit_sessions.is_empty());
        assert!(d.stair_sessions.is_empty());

        // 非法 JSON 应报错
        assert!(parse_snapshot("not json").is_err());
    }
}

