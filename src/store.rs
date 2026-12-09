//! 本地持久化：把拉取并归一化后的数据落盘到 `%LOCALAPPDATA%/vigorhub/state.json`。
//! 每次同步成功后覆盖写入；启动时读回（重置连接状态）。
//!
//! 项目从 `health-motion` 更名为 `vigorhub` 后，数据目录也跟着换了。旧目录里的
//! `state.json` **不删不动**：新目录第一次没有数据时，把旧文件复制一份过来完成
//! 一次性迁移，用户既不会丢历史数据，回滚到旧构建也还有原文件在。

use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::Result;
use serde_json::to_string_pretty;

use crate::model::AppModel;

/// 上次成功落盘的内容哈希（FNV-1a 64）。LAN 组播自收等事件会让保存被
/// 每 2 秒左右调用一次，而内容常常完全相同；重写只会白白刷新 mtime，
/// 却把监控 state.json 的桌面组件（glassdeck）带进「每 2 秒全量重绘」的
/// 空转。内容没变就跳过写盘。
static LAST_SAVED: Mutex<Option<u64>> = Mutex::new(None);

fn content_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 数据目录：`%LOCALAPPDATA%/vigorhub`
pub fn data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
    let dir = PathBuf::from(base).join("vigorhub");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 更名前的数据文件，只在一次性迁移时读取。
fn legacy_state_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("health-motion").join("state.json")
}

pub fn state_path() -> PathBuf {
    data_dir().join("state.json")
}

pub fn save(model: &AppModel) -> Result<()> {
    let json = to_string_pretty(model)?;
    let hash = content_hash(json.as_bytes());
    {
        let last = LAST_SAVED.lock().unwrap();
        if *last == Some(hash) {
            return Ok(()); // 内容与上次落盘一致：不写盘（见 LAST_SAVED 注释）
        }
    }
    std::fs::write(state_path(), json)?;
    *LAST_SAVED.lock().unwrap() = Some(hash);
    // 桌面组件是独立进程（glassdeck.exe）：它自己监视 state.json 的
    // 内容哈希并重绘——落盘即通知，不需要主程序把快照再推一遍。
    Ok(())
}

/// 读回上次落盘的状态；文件不存在或损坏时返回空模型。
///
/// 首次切到新目录时，若存在更名前的 `state.json` 就复制过来（保留原文件），
/// 避免改名导致训练 / 睡眠 / 心率 / AW 游标等历史数据全部清零。
pub fn load() -> AppModel {
    let path = state_path();
    if !path.exists() {
        if let Ok(text) = std::fs::read_to_string(legacy_state_path()) {
            let _ = std::fs::write(&path, text);
        }
    }
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_else(|_| AppModel::new()),
        Err(_) => AppModel::new(),
    }
}
