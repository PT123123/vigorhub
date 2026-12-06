//! 桌面组件的**数据层**：从 [`AppModel`] 聚合出轻量快照，纯函数、无 I/O、可单测。
//!
//! 分层约定（2026-12-07 重构，对标 Rainmeter「程序 + 皮肤」）：
//! - 本模块：数据源与快照（睡眠、按天活跃秒数、最近熄屏区间）——与「显示什么」无关；
//! - [`crate::widget_skins`]：每块皮肤的内容推导（视图模型）与绘制；
//! - [`crate::widget`]：独立进程、窗口、渲染、拖动、持久化、桌面层级等引擎功能。
//!
//! 新增皮肤时通常**不需要**改这里：快照里的原始数据已经够用；确有新数据源时
//! 在这里给 `WidgetSnapshot` 加字段（保持纯函数、可单测）。

use std::collections::HashMap;

use crate::model::{millis_to_local_epoch_day, AppModel, SleepNight};

/// 主线程 / 组件进程从 [`AppModel`] 抽出的轻量快照。
/// 组件进程所有推导只依赖快照 + 本地时间，不回头碰 GPUI 模型。
#[derive(Clone, Debug, Default)]
pub struct WidgetSnapshot {
    pub sleeps: Vec<SleepNight>,
    /// (epoch_day, 当天总活跃秒数)，已按天聚合（usage 本身是 天×来源×应用）。
    pub usage_days: Vec<(i64, i64)>,
    /// 最近一段屏幕熄屏/手机闲置区间 (start_ms, end_ms)，用于「X起 Y睡」。
    pub screen_last: Option<(i64, i64)>,
    /// 抓快照时的 UTC 毫秒时间戳。
    pub now_millis: i64,
}

impl WidgetSnapshot {
    /// 组装快照（主程序落盘前 / 组件进程读盘后调用）。
    pub fn grab(m: &AppModel) -> Self {
        let mut by_day: HashMap<i64, i64> = HashMap::new();
        for u in &m.usage {
            *by_day.entry(u.day).or_insert(0) += u.active_sec;
        }
        let mut usage_days: Vec<(i64, i64)> = by_day.into_iter().collect();
        usage_days.sort_unstable();
        let screen_last = m
            .screen_days
            .iter()
            .filter(|d| d.end_ms > d.start_ms)
            .max_by_key(|d| d.start_ms)
            .map(|d| (d.start_ms, d.end_ms));
        WidgetSnapshot {
            sleeps: m.sleeps.clone(),
            usage_days,
            screen_last,
            now_millis: now_millis(),
        }
    }

    /// 今天（本地时区 epochDay）。usage 的 day 键就是本地口径，必须对齐。
    pub fn today(&self) -> i64 {
        millis_to_local_epoch_day(self.now_millis)
    }

    /// 今天是周几（周一=0 … 周日=6）。1970-01-01 是周四，1970-01-05（epochDay=4）是周一。
    pub fn weekday(&self) -> i64 {
        (self.today() + 3).rem_euclid(7)
    }
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ymd_to_epoch_day;

    #[test]
    fn snapshot_today_is_local() {
        // 2026-12-06 17:00 UTC = 本地 2026-12-07 01:00 → today 应是本地口径
        let day = ymd_to_epoch_day(2026, 12, 6);
        let mut s = WidgetSnapshot::default();
        s.now_millis = (day * 86_400 + 17 * 3600) * 1000;
        assert_eq!(s.today(), day + 1);
        // 2026-12-07 是周一
        assert_eq!(s.weekday(), 0);
    }
}
