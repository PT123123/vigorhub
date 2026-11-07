//! 极简 Protobuf 解码器，只解析 Android DataStore（Preferences）的 `PreferenceMap` 消息。
//!
//! 手环应用把数据存进 `files/datastore/band.preferences_pb`，
//! 这是一个 `map<string, Value>` 结构，其中我们关心的历史数据都是 string 类型的值
//! （`sleep_history` / `measure_history` / `heart_rate_series` 是 CSV 字符串，
//! `device_name` / `device_mac` 是普通字符串）。这里把整张偏好表解码成
//! `HashMap<String, serde_json::Value>`，其余类型也尽量还原。

use std::collections::HashMap;

use anyhow::{anyhow, Result};
use serde_json::Value;

#[derive(Debug)]
struct Field {
    field: u64,
    wire: u8,
    data: Vec<u8>,
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    loop {
        if *pos >= buf.len() {
            return Err(anyhow!("varint 读取越界"));
        }
        let b = buf[*pos];
        *pos += 1;
        result |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift >= 64 {
            return Err(anyhow!("varint 长度异常"));
        }
    }
    Ok(result)
}

fn parse_message(buf: &[u8]) -> Result<Vec<Field>> {
    let mut pos = 0;
    let mut fields = Vec::new();
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        let field = tag >> 3;
        let wire = (tag & 0x7) as u8;
        let data = match wire {
            0 => {
                // varint：把数值以 8 字节小端原样存下，便于后续还原
                let v = read_varint(buf, &mut pos)?;
                v.to_le_bytes().to_vec()
            }
            1 => {
                // 64-bit 定点
                if pos + 8 > buf.len() {
                    return Err(anyhow!("fixed64 读取越界"));
                }
                let d = buf[pos..pos + 8].to_vec();
                pos += 8;
                d
            }
            2 => {
                // 长度分隔
                let len = read_varint(buf, &mut pos)? as usize;
                if pos + len > buf.len() {
                    return Err(anyhow!("长度分隔字段越界"));
                }
                let d = buf[pos..pos + len].to_vec();
                pos += len;
                d
            }
            5 => {
                // 32-bit 定点
                if pos + 4 > buf.len() {
                    return Err(anyhow!("fixed32 读取越界"));
                }
                let d = buf[pos..pos + 4].to_vec();
                pos += 4;
                d
            }
            other => return Err(anyhow!("不支持的 wire type {other}")),
        };
        fields.push(Field { field, wire, data });
    }
    Ok(fields)
}

/// 把 PreferenceMap 解码成 `键 -> 值` 的映射。
pub fn parse_preferences(buf: &[u8]) -> Result<HashMap<String, Value>> {
    let top = parse_message(buf)?;
    let mut out: HashMap<String, Value> = HashMap::new();
    for f in top {
        // field 1 = preferences（map 的每个条目是一个子消息）
        if f.field == 1 {
            let entry = parse_message(&f.data)?;
            let mut key = String::new();
            let mut value: Option<Value> = None;
            for ef in entry {
                match ef.field {
                    1 => key = String::from_utf8_lossy(&ef.data).to_string(),
                    2 => {
                        // field 2 = value，本身是一个 Value oneof 消息
                        let vmsg = parse_message(&ef.data)?;
                        value = Some(decode_value(&vmsg));
                    }
                    _ => {}
                }
            }
            if !key.is_empty() {
                out.insert(key, value.unwrap_or(Value::Null));
            }
        }
    }
    Ok(out)
}

fn decode_value(vmsg: &[Field]) -> Value {
    for vf in vmsg {
        match (vf.field, vf.wire) {
            (1, 0) => {
                // boolean
                let v = read_u64(&vf.data).unwrap_or(0);
                return Value::Bool(v != 0);
            }
            (2, 5) => {
                // float
                if vf.data.len() == 4 {
                    let bits = u32::from_le_bytes([vf.data[0], vf.data[1], vf.data[2], vf.data[3]]);
                    return Value::from(f32::from_bits(bits));
                }
            }
            (3, 0) => {
                // int32
                let v = read_u64(&vf.data).unwrap_or(0);
                return Value::from(v as i64);
            }
            (4, 0) => {
                // int64 / long
                let v = read_u64(&vf.data).unwrap_or(0);
                return Value::from(v as i64);
            }
            (5, 2) => {
                // string
                return Value::String(String::from_utf8_lossy(&vf.data).to_string());
            }
            (6, 1) => {
                // double
                if vf.data.len() == 8 {
                    let mut b = [0u8; 8];
                    b.copy_from_slice(&vf.data);
                    return Value::from(f64::from_bits(u64::from_le_bytes(b)));
                }
            }
            _ => {}
        }
    }
    Value::Null
}

fn read_u64(data: &[u8]) -> Option<u64> {
    let mut b = [0u8; 8];
    let n = data.len().min(8);
    b[..n].copy_from_slice(&data[..n]);
    Some(u64::from_le_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 极简 protobuf 编码器，仅用于构造测试数据 ----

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

    /// 编码一个 length-delimited 字段：`(field << 3) | 2` + varint(len) + data。
    fn enc_len_field(field: u64, data: &[u8], out: &mut Vec<u8>) {
        enc_varint((field << 3) | 2, out);
        enc_varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    /// 编码一个 `map<string,Value>` 条目：子消息 field1=key(str), field2=Value(str)。
    fn enc_str_entry(key: &str, val: &str) -> Vec<u8> {
        let mut entry = Vec::new();
        enc_len_field(1, key.as_bytes(), &mut entry);
        let mut value_msg = Vec::new();
        enc_len_field(5, val.as_bytes(), &mut value_msg); // Value.string_value = 5
        enc_len_field(2, &value_msg, &mut entry);
        entry
    }

    /// 构造一个 PreferenceMap 字节流（外层就是把各条目包成 field1 消息）。
    fn build_prefs(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = Vec::new();
        for (k, v) in entries {
            let e = enc_str_entry(k, v);
            enc_len_field(1, &e, &mut buf);
        }
        buf
    }

    #[test]
    fn parse_empty_buffer_is_empty_map() {
        let m = parse_preferences(&[]).unwrap();
        assert!(m.is_empty());
    }

    #[test]
    fn parse_string_preferences() {
        let buf = build_prefs(&[
            ("device_name", "Mi Band 7"),
            ("device_mac", "AA:BB:CC:DD:EE:FF"),
            ("sleep_history", "1,480,90,500,30,120,300,40,10"),
        ]);
        let m = parse_preferences(&buf).unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m.get("device_name").unwrap(), &Value::String("Mi Band 7".into()));
        assert_eq!(m.get("device_mac").unwrap(), &Value::String("AA:BB:CC:DD:EE:FF".into()));
        assert_eq!(
            m.get("sleep_history").unwrap(),
            &Value::String("1,480,90,500,30,120,300,40,10".into())
        );
    }

    #[test]
    fn parse_int_and_double_values() {
        // 构造一个 Value 同时含 int64(=4) 与 double(=6)
        let mut value_msg = Vec::new();
        enc_varint((4 << 3) | 0, &mut value_msg); // int64 long_value=4
        enc_varint(12345, &mut value_msg);
        enc_varint((6 << 3) | 1, &mut value_msg); // double double_value=6 (wire 1 = 64bit)
        value_msg.extend_from_slice(&64.5f64.to_le_bytes());
        let mut entry = Vec::new();
        enc_len_field(1, b"some_int", &mut entry);
        enc_len_field(2, &value_msg, &mut entry);
        let mut buf = Vec::new();
        enc_len_field(1, &entry, &mut buf);

        let m = parse_preferences(&buf).unwrap();
        assert_eq!(m.get("some_int").unwrap(), &Value::from(12345i64));
        assert_eq!(m.get("some_int_nonexist"), None);
    }
}

