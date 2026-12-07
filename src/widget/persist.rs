//! 位置持久化（**物理屏幕绝对坐标**，v5 起按皮肤 id 存）。
//!
//! ```json
//! { "v": 5, "positions": { "fragment": [1203, 383], "sleep": [1880, 70] } }
//! ```
//! v4 及更早是固定 `fragment`/`sleep` 两个字段，读取时自动迁移。
//! 本模块与具体皮肤解耦：归一化时按 [`super::skins::SKINS`] 补齐默认位置。

use serde::{Deserialize, Serialize};

use super::skins;

/// 位置存档。
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct WidgetPosStore {
    #[serde(default)]
    v: u32,
    /// 皮肤 id → (物理屏幕 x, y)。
    #[serde(default)]
    pub positions: std::collections::HashMap<String, (i32, i32)>,
    /// v4 兼容字段（读旧档用；写出时省略）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fragment: Option<(i32, i32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sleep: Option<(i32, i32)>,
}

const POS_VERSION: u32 = 5;

fn pos_path() -> std::path::PathBuf {
    crate::store::data_dir().join("widget_pos.json")
}

/// 位置是否落在某块真实显示器上（系统瞬态可能产生屏外垃圾坐标；
/// 这种值绝不能进持久化复原路径）。
#[cfg(windows)]
fn pos_on_monitor(x: i32, y: i32) -> bool {
    use windows::Win32::Foundation::POINT as WPoint;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONULL};
    let pt = WPoint { x, y };
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONULL) };
    !mon.is_invalid()
}

/// 归一化：v4→v5 迁移；补齐缺失皮肤（默认位置）；无效坐标回退默认。
/// `valid` 可注入，便于单测（真实路径传 `pos_on_monitor`）。
pub fn normalize_store(
    mut store: WidgetPosStore,
    valid: impl Fn(i32, i32) -> bool,
) -> WidgetPosStore {
    // 仅 v4 的遗留字段语义与当前一致（物理屏幕坐标）；v3 及更早不可靠，回退默认。
    if store.v == 4 {
        if let Some(p) = store.fragment.take() {
            store.positions.entry("fragment".to_string()).or_insert(p);
        }
        if let Some(p) = store.sleep.take() {
            store.positions.entry("sleep".to_string()).or_insert(p);
        }
        store.v = POS_VERSION;
    }
    for spec in skins::SKINS {
        let keep = store
            .positions
            .get(spec.id)
            .copied()
            .filter(|&(x, y)| valid(x, y));
        store
            .positions
            .insert(spec.id.to_string(), keep.unwrap_or(spec.default_pos));
    }
    store.fragment = None;
    store.sleep = None;
    store
}

/// 读档（并把归一化结果写回，缺字段/旧版本自动升级落盘）。
#[cfg(windows)]
pub fn load_pos_store() -> WidgetPosStore {
    let parsed: WidgetPosStore = std::fs::read_to_string(pos_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let store = normalize_store(parsed, pos_on_monitor);
    let Ok(json) = serde_json::to_string_pretty(&store) else {
        return store.clone();
    };
    let _ = std::fs::write(pos_path(), json);
    store
}

#[cfg(windows)]
pub fn save_pos(store: &WidgetPosStore) {
    let Ok(json) = serde_json::to_string_pretty(store) else {
        return;
    };
    let _ = std::fs::write(pos_path(), json);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_from(json: &str) -> WidgetPosStore {
        serde_json::from_str(json).unwrap()
    }

    fn default_of(id: &str) -> (i32, i32) {
        skins::SKINS
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.default_pos)
            .unwrap()
    }

    #[test]
    fn v4_archive_migrates_to_id_map() {
        let s = store_from(r#"{"v":4,"fragment":[1203,383],"sleep":[1880,70]}"#);
        let n = normalize_store(s, |_, _| true);
        assert_eq!(n.v, 5);
        assert_eq!(n.positions.get("fragment"), Some(&(1203, 383)));
        assert_eq!(n.positions.get("sleep"), Some(&(1880, 70)));
        // 兼容字段用完即弃，不会回写
        assert!(n.fragment.is_none() && n.sleep.is_none());
    }

    #[test]
    fn v3_archive_is_not_migrated() {
        // v3 的坐标语义与 v4/v5 不同（曾出现混合 DPI 垃圾值），不可信 → 默认
        let s = store_from(r#"{"v":3,"fragment":[-1800,1300],"sleep":[10,20]}"#);
        let n = normalize_store(s, |_, _| true);
        assert_eq!(n.positions.get("fragment"), Some(&default_of("fragment")));
        assert_eq!(n.positions.get("sleep"), Some(&default_of("sleep")));
    }

    #[test]
    fn missing_positions_fall_back_to_skin_defaults() {
        let s = store_from(r#"{"v":5,"positions":{"fragment":[10,10]}}"#);
        let n = normalize_store(s, |_, _| true);
        assert_eq!(n.positions.get("fragment"), Some(&(10, 10)));
        for spec in skins::SKINS {
            assert!(n.positions.contains_key(spec.id), "missing key {}", spec.id);
        }
        assert_eq!(n.positions.get("sleep"), Some(&default_of("sleep")));
    }

    #[test]
    fn invalid_position_is_replaced_and_legacy_fields_are_not_written() {
        let s = store_from(r#"{"v":5,"positions":{"fragment":[-99999,0],"sleep":[1880,70]}}"#);
        let n = normalize_store(s, |x, _| x > -5000);
        assert_eq!(n.positions.get("fragment"), Some(&default_of("fragment")));
        assert_eq!(n.positions.get("sleep"), Some(&(1880, 70)));
        let v: serde_json::Value = serde_json::to_value(&n).unwrap();
        assert_eq!(v["v"], 5);
        assert!(v.get("fragment").is_none());
        assert!(v.get("sleep").is_none());
    }
}
