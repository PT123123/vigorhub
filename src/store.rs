//! 本地持久化：把拉取并归一化后的数据落盘到 `%LOCALAPPDATA%/health-motion/state.json`。
//! 每次同步成功后覆盖写入；启动时读回（重置连接状态）。

use std::path::PathBuf;

use anyhow::Result;
use serde_json::to_string_pretty;

use crate::model::AppModel;

/// 数据目录：`%LOCALAPPDATA%/health-motion`
pub fn data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
    let dir = PathBuf::from(base).join("health-motion");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn state_path() -> PathBuf {
    data_dir().join("state.json")
}

pub fn save(model: &AppModel) -> Result<()> {
    let json = to_string_pretty(model)?;
    std::fs::write(state_path(), json)?;
    Ok(())
}

/// 读回上次落盘的状态；文件不存在或损坏时返回空模型。
pub fn load() -> AppModel {
    match std::fs::read_to_string(state_path()) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_else(|_| AppModel::new()),
        Err(_) => AppModel::new(),
    }
}
