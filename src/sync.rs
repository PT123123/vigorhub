//! 同步编排：连接手机 → 拉取两个 App 的数据 → 解析 → 归并进模型。
//! 阻塞式（adb 命令本身耗时几秒），由 UI 层在后台任务里调用。

use crate::adb::{self, Adb};
use crate::model::AppModel;
use crate::sources::{gymbuddy, shouhuan};

pub struct SyncResult {
    /// 过程日志：(级别, 消息)
    pub logs: Vec<(String, String)>,
    pub gymbuddy: Option<gymbuddy::GymbuddyData>,
    pub shouhuan: Option<shouhuan::ShouhuanData>,
    pub adb_path: String,
}

/// 执行一次完整同步，返回过程日志与解析结果（不修改模型）。
pub fn run(ip: &str) -> anyhow::Result<SyncResult> {
    let mut logs: Vec<(String, String)> = Vec::new();

    let adb = Adb::new()?;
    let adb_path = adb.exe.to_string_lossy().to_string();
    logs.push(("info".into(), format!("使用 adb：{adb_path}")));

    let serial = adb.connect(ip)?;
    logs.push(("info".into(), format!("已连接设备 {serial}")));

    match adb.state(&serial) {
        Ok(s) => logs.push(("info".into(), format!("设备状态：{s}"))),
        Err(e) => logs.push(("warn".into(), format!("获取设备状态失败：{e}"))),
    }

    // ---- gymbuddy ----
    let mut gym = None;
    let gym_pkgs = ["com.pt123123.gymbuddy", "com.gymbuddy", "com.example.fitness"];
    for pkg in gym_pkgs {
        let path = adb::app_data_path(pkg, "files/fitness_data.json");
        match adb.pull_file(&serial, pkg, &path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => match gymbuddy::parse_snapshot(&text) {
                    Ok(data) => {
                        logs.push((
                            "ok".into(),
                            format!(
                                "gymbuddy（{pkg}）：训练记录 {} 条、笔记 {} 条、HIIT {}、爬楼 {}",
                                data.records.len(),
                                data.notes.len(),
                                data.hiit_sessions.len(),
                                data.stair_sessions.len()
                            ),
                        ));
                        gym = Some(data);
                        break;
                    }
                    Err(e) => logs.push(("warn".into(), format!("gymbuddy（{pkg}）解析失败：{e}"))),
                },
                Err(e) => logs.push(("warn".into(), format!("gymbuddy（{pkg}）内容非 UTF-8：{e}"))),
            },
            Err(e) => logs.push(("warn".into(), format!("gymbuddy（{pkg}）拉取失败：{e}"))),
        }
    }
    if gym.is_none() {
        logs.push((
            "warn".into(),
            "未能从任何包名拉取到 gymbuddy 数据（请确认已安装且为调试版）".into(),
        ));
    }

    // ---- shouhuan（手环）----
    let mut band = None;
    let pkg = "com.mibandhub.app";
    let path = adb::app_data_path(pkg, "files/datastore/band.preferences_pb");
    match adb.pull_file(&serial, pkg, &path) {
        Ok(bytes) => match shouhuan::parse_pb(&bytes) {
            Ok(data) => {
                logs.push((
                    "ok".into(),
                    format!(
                        "手环：睡眠 {} 晚、心率样本 {} 条、测量 {} 次、设备 {}",
                        data.sleeps.len(),
                        data.hr_samples.len(),
                        data.measures.len(),
                        data.device_name.clone().unwrap_or_else(|| "未知".into())
                    ),
                ));
                band = Some(data);
            }
            Err(e) => logs.push(("warn".into(), format!("手环解析失败：{e}"))),
        },
        Err(e) => logs.push(("warn".into(), format!("手环（{pkg}）拉取失败：{e}"))),
    }

    Ok(SyncResult {
        logs,
        gymbuddy: gym,
        shouhuan: band,
        adb_path,
    })
}

/// 把同步结果并入模型（追加日志 + 归并数据）。
pub fn apply(result: &SyncResult, m: &mut AppModel) {
    m.adb_path = result.adb_path.clone();
    for (level, msg) in &result.logs {
        m.log(level, msg.clone());
    }
    if let Some(g) = &result.gymbuddy {
        m.merge_gymbuddy(
            g.records.clone(),
            g.notes.clone(),
            g.hiit_sessions.clone(),
            g.stair_sessions.clone(),
        );
    }
    if let Some(b) = &result.shouhuan {
        m.merge_shouhuan(
            b.sleeps.clone(),
            b.hr_samples.clone(),
            b.measures.clone(),
            b.device_name.clone(),
            b.device_mac.clone(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppModel, GymRecord, HrSample, SleepNight};
    use crate::sources::{gymbuddy, shouhuan};

    fn make_result() -> SyncResult {
        let gym = gymbuddy::GymbuddyData {
            records: vec![GymRecord {
                id: "r1".into(),
                date: "2024-01-01".into(),
                ..Default::default()
            }],
            notes: vec![],
            hiit_sessions: vec![],
            stair_sessions: vec![],
        };
        let band = shouhuan::ShouhuanData {
            sleeps: vec![SleepNight {
                epoch_day: 1,
                total_minutes: 480,
                ..Default::default()
            }],
            hr_samples: vec![HrSample {
                at_millis: 1000,
                bpm: 70,
            }],
            measures: vec![],
            device_name: Some("Band".into()),
            device_mac: Some("MAC".into()),
        };
        SyncResult {
            logs: vec![("ok".into(), "测试日志".into())],
            gymbuddy: Some(gym),
            shouhuan: Some(band),
            adb_path: "C:\\adb.exe".into(),
        }
    }

    #[test]
    fn apply_merges_gymbuddy_and_shouhuan() {
        let mut m = AppModel::new();
        apply(&make_result(), &mut m);
        assert_eq!(m.records.len(), 1);
        assert_eq!(m.sleeps.len(), 1);
        assert_eq!(m.hr_samples.len(), 1);
        assert_eq!(m.device_name.as_deref(), Some("Band"));
        assert_eq!(m.device_mac.as_deref(), Some("MAC"));
        assert_eq!(m.adb_path, "C:\\adb.exe");
    }

    #[test]
    fn apply_appends_logs() {
        let mut m = AppModel::new();
        apply(&make_result(), &mut m);
        assert!(!m.log.is_empty());
        assert_eq!(m.log[0].msg, "测试日志");
        assert_eq!(m.log[0].level, "ok");
    }

    #[test]
    fn apply_is_idempotent() {
        let mut m = AppModel::new();
        apply(&make_result(), &mut m);
        apply(&make_result(), &mut m);
        // 去重后应仍是各 1 条
        assert_eq!(m.records.len(), 1);
        assert_eq!(m.sleeps.len(), 1);
        assert_eq!(m.hr_samples.len(), 1);
    }
}

