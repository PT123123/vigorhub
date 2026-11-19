//! 状态报告：把最近若干天的睡眠 / 运动 / 心率 / 屏幕使用汇总成**一份**可推送的报告。
//!
//! 这份报告同时喂给两个目标，避免「电脑上的结论」和「手机上弹的结论」对不上：
//!
//! 1. **Windows 通知**：桌面自己弹一条 toast（见 [`crate::notify`]）；
//! 2. **Android 通知**：同一份 JSON 经局域网 `POST /api/health-motion/v1/report`
//!    推给手机端，手机弹一条本地通知（手机端按 `report_id` 去重，重复投递不弹两次）。
//!
//! 本模块是**纯函数**：给定 [`AppModel`] 与窗口天数，算出 [`StatusReport`]，
//! 不碰网络、不碰磁盘，因此可以单测。调度与投递在 [`crate::report_push`]。
//!
//! 窗口口径：闭区间 `[end_day - (window_days - 1), end_day]`，`end_day` 是
//! 「今天」（epochDay）。睡眠按**醒来那天**归属（与数据源一致），心率 / 测量按
//! 本地时区换算成自然日，训练按 gymbuddy 的 `date` 字段（`yyyy-MM-dd`）。

use serde::{Deserialize, Serialize};

use crate::model::{
    epoch_day_to_date, epoch_day_to_iso, millis_to_local_epoch_day, AppModel, SleepNight,
};

/// 报告窗口的默认天数 —— 用户要的「五天一次」。
pub const DEFAULT_WINDOW_DAYS: i64 = 5;
/// 窗口天数的下限 / 上限（界面可调，防止算出荒谬的区间）。
pub const MIN_WINDOW_DAYS: i64 = 1;
pub const MAX_WINDOW_DAYS: i64 = 30;
/// 历史报告保留条数（落盘在 state.json 里，别无限膨胀）。
pub const MAX_HISTORY: usize = 20;

/// 报告里的一项计数（训练部位 / 应用名等）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ReportItem {
    pub label: String,
    /// 计数。训练部位 / 动作是「组数」，应用是「秒数」。
    pub count: i64,
}

/// 睡眠汇总。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SleepSummary {
    /// 有记录的晚数。
    pub nights: i64,
    /// 平均时长（小时）。
    pub avg_hours: f32,
    pub min_hours: f32,
    pub max_hours: f32,
    /// 平均睡眠分。
    pub avg_score: f32,
    /// 各阶段累计小时数。
    pub deep_hours: f32,
    pub light_hours: f32,
    pub rem_hours: f32,
    pub awake_hours: f32,
    /// 最近一晚的起止（`11-18 23:10 → 11-19 07:00`）。
    pub last_range: String,
    /// 与上一个等长窗口相比的平均睡眠变化（小时，正 = 睡得更多）。
    pub delta_hours: f32,
}

/// 运动汇总。gymbuddy 的每条记录是**一组**，所以 `sets` 是组数而不是「次数」。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ExerciseSummary {
    /// 训练组数。
    pub sets: i64,
    /// 有训练的天数。
    pub active_days: i64,
    /// 总次数（Σ reps）。
    pub total_reps: i64,
    /// 总容量（Σ reps × weight，kg）。
    pub volume_kg: f32,
    /// 训练部位 Top。
    pub top_parts: Vec<ReportItem>,
    /// 训练动作 Top。
    pub top_actions: Vec<ReportItem>,
    /// 爬楼次数。
    pub stair_sessions: i64,
    /// 爬楼层数。
    pub stair_floors: i64,
    /// 爬楼时长（分钟）。
    pub stair_minutes: f32,
    /// HIIT 次数。
    pub hiit_sessions: i64,
    /// HIIT 时长（分钟）。
    pub hiit_minutes: f32,
}

/// 心率汇总。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct HeartSummary {
    /// 样本条数。
    pub samples: i64,
    /// 平均心率。
    pub avg_bpm: f32,
    pub min_bpm: i64,
    pub max_bpm: i64,
    /// 测量次数（含两个来源）。
    pub measures: i64,
    /// 手环 BLE 测量次数。
    pub band_measures: i64,
    /// 手机闪光灯 PPG 测量次数。
    pub ppg_measures: i64,
}

/// 屏幕使用汇总（ActivityWatch）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct UsageSummary {
    /// 有使用记录的天数。
    pub days: i64,
    /// 窗口内总时长（小时）。
    pub total_hours: f32,
    /// 日均时长（小时）。
    pub avg_hours_per_day: f32,
    /// 用得最多的应用（count = 秒）。
    pub top_apps: Vec<ReportItem>,
}

/// 一份完整的状态报告 —— 桌面与手机共用同一个结构。
///
/// 字段名是 **snake_case**，且是跨端契约：手机端按这些键解析，缺键会让整份
/// 报告解析失败，所以新增字段一律给默认值，不要改成必填。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct StatusReport {
    /// 报告唯一 id：手机端按它去重，重试投递不会弹两次通知。
    pub report_id: String,
    /// 生成时刻（Unix 秒）。
    pub generated_at: i64,
    /// 统计窗口天数。
    pub window_days: i64,
    /// 窗口起止（`yyyy-MM-dd`，闭区间）。
    pub window_start: String,
    pub window_end: String,
    /// 通知标题。
    pub title: String,
    /// 一句话结论（通知正文的第一行）。
    pub summary: String,
    /// 正文多行。
    pub lines: Vec<String>,
    pub sleep: SleepSummary,
    pub exercise: ExerciseSummary,
    pub heart: HeartSummary,
    pub usage: UsageSummary,
    /// 窗口内有没有任何数据。空报告不推送（推了也只是打扰）。
    pub has_data: bool,
}

impl StatusReport {
    /// 通知正文（多行）：一句结论 + 若干明细。
    /// Windows toast 与手机通知都用这一份，两边看到的内容完全一致。
    pub fn body(&self) -> String {
        let mut out = String::new();
        if !self.summary.is_empty() {
            out.push_str(&self.summary);
        }
        for line in &self.lines {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
        }
        out
    }
}

/// 生成报告 id：同一次报告在重试期间必须保持不变，否则手机端会去重失败、
/// 弹出一条重复通知。用「窗口结束日 + 生成时刻」拼，跨天重试也能区分开。
pub fn make_report_id(end_day: i64, generated_at: i64) -> String {
    format!("{}-{}", epoch_day_to_iso(end_day), generated_at)
}

/// 最近一份报告的镜像。
///
/// 局域网伴随服务器的 `/report` 端点由**服务器线程**读取，而报告是主线程
/// 生成的，服务器线程碰不到 GPUI 的 `Entity<AppModel>`。这里用一份进程内
/// 镜像把两者接起来：主线程生成报告时写一份，服务器线程只读。
static LAST_REPORT: std::sync::Mutex<Option<StatusReport>> = std::sync::Mutex::new(None);

pub fn set_last_report(r: StatusReport) {
    *LAST_REPORT.lock().unwrap() = Some(r);
}

pub fn last_report() -> Option<StatusReport> {
    LAST_REPORT.lock().unwrap().clone()
}

/// 按窗口天数与结束日算出窗口起点。
pub fn window_start_day(end_day: i64, window_days: i64) -> i64 {
    end_day - (window_days.clamp(MIN_WINDOW_DAYS, MAX_WINDOW_DAYS) - 1)
}

/// 用模型里的数据生成一份报告。`end_day` 一般传今天（epochDay）。
pub fn build_report(model: &AppModel, window_days: i64, end_day: i64) -> StatusReport {
    let days = window_days.clamp(MIN_WINDOW_DAYS, MAX_WINDOW_DAYS);
    let start_day = window_start_day(end_day, days);
    let prev_end = start_day - 1;
    let prev_start = window_start_day(prev_end, days);

    let sleep = summarize_sleep(&model.sleeps, start_day, end_day);
    let prev_sleep = summarize_sleep(&model.sleeps, prev_start, prev_end);
    let mut sleep = sleep;
    // 与上期比：两个窗口都有数据才有可比性，否则记 0（文案里不写趋势）。
    if sleep.nights > 0 && prev_sleep.nights > 0 {
        sleep.delta_hours = sleep.avg_hours - prev_sleep.avg_hours;
    }

    let exercise = summarize_exercise(model, start_day, end_day);
    let heart = summarize_heart(model, start_day, end_day);
    let usage = summarize_usage(model, start_day, end_day);

    let has_data = sleep.nights > 0
        || exercise.sets > 0
        || exercise.stair_sessions > 0
        || exercise.hiit_sessions > 0
        || heart.samples > 0
        || heart.measures > 0
        || usage.days > 0;

    let generated_at = now_secs();
    let mut report = StatusReport {
        report_id: make_report_id(end_day, generated_at),
        generated_at,
        window_days: days,
        window_start: epoch_day_to_iso(start_day),
        window_end: epoch_day_to_iso(end_day),
        title: format!("最近 {days} 天状态"),
        summary: String::new(),
        lines: Vec::new(),
        sleep,
        exercise,
        heart,
        usage,
        has_data,
    };
    fill_text(&mut report);
    // 数据新鲜度提示：窗口里空着某一块，多半是「设备没同步」而不是「真的没有」。
    // 说清楚比让用户对着空章节猜强。
    let stale = stale_sources(model, start_day, end_day);
    if !stale.is_empty() {
        report.lines.push(format!("数据新鲜度：{}", stale.join("、")));
    }
    report
}

/// 哪些数据源在窗口之外（没同步进来），返回人话描述。
fn stale_sources(model: &AppModel, start_day: i64, end_day: i64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(d) = model.sleeps.iter().map(|s| s.epoch_day).max() {
        if d < start_day {
            out.push(format!(
                "手环最后更新于 {}（{} 天前）",
                epoch_day_to_date(d),
                end_day - d
            ));
        }
    }
    let start_iso = epoch_day_to_iso(start_day);
    let newest_train = model
        .records
        .iter()
        .map(|r| r.date.as_str())
        .filter(|d| !d.is_empty())
        .max();
    if let Some(d) = newest_train {
        if d < start_iso.as_str() {
            let days = end_day - crate::model::ymd_to_epoch_day(
                d[..4].parse().unwrap_or(1970),
                d[5..7].parse().unwrap_or(1),
                d[8..10].parse().unwrap_or(1),
            );
            out.push(format!("训练最后更新于 {d}（{days} 天前）"));
        }
    }
    out
}

/// 填充标题 / 一句话结论 / 正文多行。纯文案，不含数据。
fn fill_text(r: &mut StatusReport) {
    let mut summary_parts: Vec<String> = Vec::new();
    if r.sleep.nights > 0 {
        summary_parts.push(format!("睡眠 {}/晚", hours_label(r.sleep.avg_hours)));
    }
    if r.exercise.active_days > 0 {
        summary_parts.push(format!("训练 {} 天 {} 组", r.exercise.active_days, r.exercise.sets));
    }
    if r.usage.days > 0 {
        // hours_label 自带「小时」，别再补一遍（会变成「30.6 小时 小时」）。
        summary_parts.push(format!("屏幕 {}", hours_label(r.usage.total_hours)));
    }
    r.summary = if summary_parts.is_empty() {
        "这个窗口还没有数据".to_string()
    } else {
        summary_parts.join(" · ")
    };

    let mut lines: Vec<String> = Vec::new();
    if r.sleep.nights > 0 {
        let mut line = format!(
            "睡眠：{} 晚，平均 {}（最短 {} / 最长 {}）",
            r.sleep.nights,
            hours_label(r.sleep.avg_hours),
            hours_label(r.sleep.min_hours),
            hours_label(r.sleep.max_hours)
        );
        if r.sleep.avg_score > 0.0 {
            line.push_str(&format!("，平均 {} 分", r.sleep.avg_score.round() as i64));
        }
        if r.sleep.delta_hours.abs() >= 0.05 {
            line.push_str(&format!("，较上期 {}", trend_label(r.sleep.delta_hours)));
        }
        if !r.sleep.last_range.is_empty() {
            line.push_str(&format!("；最近一晚 {}", r.sleep.last_range));
        }
        lines.push(line);
        lines.push(format!(
            "睡眠构成：深睡 {} · 浅睡 {} · REM {} · 清醒 {}",
            hours_label(r.sleep.deep_hours),
            hours_label(r.sleep.light_hours),
            hours_label(r.sleep.rem_hours),
            hours_label(r.sleep.awake_hours)
        ));
    }
    if r.exercise.sets > 0 || r.exercise.stair_sessions > 0 || r.exercise.hiit_sessions > 0 {
        let mut line = format!(
            "运动：{} 天共 {} 组、{} 次、{} 公斤",
            r.exercise.active_days,
            r.exercise.sets,
            r.exercise.total_reps,
            r.exercise.volume_kg.round() as i64
        );
        if r.exercise.stair_sessions > 0 {
            line.push_str(&format!(
                "；爬楼 {} 次 {} 层 {}",
                r.exercise.stair_sessions,
                r.exercise.stair_floors,
                minutes_label(r.exercise.stair_minutes)
            ));
        }
        if r.exercise.hiit_sessions > 0 {
            line.push_str(&format!(
                "；HIIT {} 次 {}",
                r.exercise.hiit_sessions,
                minutes_label(r.exercise.hiit_minutes)
            ));
        }
        lines.push(line);
        if let Some(p) = r.exercise.top_parts.first() {
            let mut line = format!("常练部位：{}", p.label);
            if let Some(a) = r.exercise.top_actions.first() {
                line.push_str(&format!("；常做动作：{}", a.label));
            }
            lines.push(line);
        }
    }
    if r.heart.samples > 0 || r.heart.measures > 0 {
        let mut line = if r.heart.samples > 0 {
            format!(
                "心率：{} 个样本，平均 {} BPM（{}-{}）",
                r.heart.samples,
                r.heart.avg_bpm.round() as i64,
                r.heart.min_bpm,
                r.heart.max_bpm
            )
        } else {
            format!("心率：{} 次测量", r.heart.measures)
        };
        if r.heart.band_measures > 0 || r.heart.ppg_measures > 0 {
            line.push_str(&format!(
                "；测量 {} 次（手环 {} / 闪光灯 {}）",
                r.heart.measures, r.heart.band_measures, r.heart.ppg_measures
            ));
        }
        lines.push(line);
    }
    if r.usage.days > 0 {
        let mut line = format!(
            "屏幕：{} 天共 {}，日均 {}",
            r.usage.days,
            hours_label(r.usage.total_hours),
            hours_label(r.usage.avg_hours_per_day)
        );
        if let Some(app) = r.usage.top_apps.first() {
            line.push_str(&format!(
                "；最久：{} {}",
                app.label,
                hours_label(app.count as f32 / 3600.0)
            ));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push("这个窗口还没有睡眠 / 运动 / 心率 / 使用数据".to_string());
    }
    r.lines = lines;
}

// ---------------------------------------------------------------- 睡眠

fn summarize_sleep(sleeps: &[SleepNight], start: i64, end: i64) -> SleepSummary {
    let mut out = SleepSummary::default();
    let mut total_minutes = 0i64;
    let mut score_sum = 0i64;
    let mut last: Option<&SleepNight> = None;

    for s in sleeps
        .iter()
        .filter(|s| s.epoch_day >= start && s.epoch_day <= end)
    {
        out.nights += 1;
        total_minutes += s.total_minutes;
        score_sum += s.score;
        let h = s.hours();
        if out.nights == 1 || h < out.min_hours {
            out.min_hours = h;
        }
        if h > out.max_hours {
            out.max_hours = h;
        }
        out.deep_hours += s.deep_minutes as f32 / 60.0;
        out.light_hours += s.light_minutes as f32 / 60.0;
        out.rem_hours += s.rem_minutes as f32 / 60.0;
        out.awake_hours += s.awake_minutes as f32 / 60.0;
        if last.map_or(true, |l| s.epoch_day >= l.epoch_day) {
            last = Some(s);
        }
    }

    if out.nights > 0 {
        out.avg_hours = total_minutes as f32 / 60.0 / out.nights as f32;
        out.avg_score = score_sum as f32 / out.nights as f32;
    }
    if let Some(l) = last {
        out.last_range = l.range_label();
    }
    out
}

// ---------------------------------------------------------------- 运动

fn summarize_exercise(model: &AppModel, start_day: i64, end_day: i64) -> ExerciseSummary {
    let mut out = ExerciseSummary::default();
    let start_iso = epoch_day_to_iso(start_day);
    let end_iso = epoch_day_to_iso(end_day);

    let mut days: Vec<String> = Vec::new();
    let mut parts: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let mut actions: std::collections::HashMap<String, i64> = std::collections::HashMap::new();

    for r in &model.records {
        if r.date.is_empty() || r.date < start_iso || r.date > end_iso {
            continue;
        }
        out.sets += 1;
        out.total_reps += r.reps.unwrap_or(0);
        if let Some(w) = r.weight {
            out.volume_kg += w as f32 * r.reps.unwrap_or(0) as f32;
        }
        if !days.contains(&r.date) {
            days.push(r.date.clone());
        }
        if let Some(p) = r.part.as_ref().filter(|s| !s.is_empty()) {
            *parts.entry(p.clone()).or_insert(0) += 1;
        }
        if let Some(a) = r.action.as_ref().filter(|s| !s.is_empty()) {
            *actions.entry(a.clone()).or_insert(0) += 1;
        }
    }
    out.active_days = days.len() as i64;
    out.top_parts = top_items(parts, 3);
    out.top_actions = top_items(actions, 3);

    // 爬楼 / HIIT：session 是自由 JSON，只取用得到的键（date / duration / floors）。
    for s in &model.stair_sessions {
        if !session_in_window(s, &start_iso, &end_iso) {
            continue;
        }
        out.stair_sessions += 1;
        out.stair_floors += s.get("floors").and_then(|v| v.as_i64()).unwrap_or(0);
        out.stair_minutes += session_minutes(s);
    }
    for s in &model.hiit_sessions {
        if !session_in_window(s, &start_iso, &end_iso) {
            continue;
        }
        out.hiit_sessions += 1;
        out.hiit_minutes += session_minutes(s);
    }
    out
}

/// session 的 `date` 是否落在窗口内（`yyyy-MM-dd`，按字符串比即可）。
fn session_in_window(v: &serde_json::Value, start_iso: &str, end_iso: &str) -> bool {
    match v.get("date").and_then(|d| d.as_str()) {
        Some(d) => d >= start_iso && d <= end_iso,
        None => false,
    }
}

/// session 时长：`duration` 是毫秒。没这个键就按 0。
fn session_minutes(v: &serde_json::Value) -> f32 {
    v.get("duration")
        .and_then(|d| d.as_i64())
        .unwrap_or(0) as f32
        / 60_000.0
}

fn top_items(map: std::collections::HashMap<String, i64>, top: usize) -> Vec<ReportItem> {
    let mut v: Vec<(String, i64)> = map.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(top);
    v.into_iter()
        .map(|(label, count)| ReportItem { label, count })
        .collect()
}

// ---------------------------------------------------------------- 心率

fn summarize_heart(model: &AppModel, start_day: i64, end_day: i64) -> HeartSummary {
    let mut out = HeartSummary::default();
    let mut sum = 0i64;

    for h in &model.hr_samples {
        if millis_to_local_epoch_day(h.at_millis) < start_day
            || millis_to_local_epoch_day(h.at_millis) > end_day
        {
            continue;
        }
        out.samples += 1;
        sum += h.bpm;
        if out.samples == 1 || h.bpm < out.min_bpm {
            out.min_bpm = h.bpm;
        }
        if h.bpm > out.max_bpm {
            out.max_bpm = h.bpm;
        }
    }
    if out.samples > 0 {
        out.avg_bpm = sum as f32 / out.samples as f32;
    }

    for m in &model.measures {
        let day = millis_to_local_epoch_day(m.finished_at_millis);
        if day < start_day || day > end_day {
            continue;
        }
        out.measures += 1;
        match m.source_id() {
            "phone_ppg" => out.ppg_measures += 1,
            _ => out.band_measures += 1,
        }
    }
    out
}

// ---------------------------------------------------------------- 屏幕使用

fn summarize_usage(model: &AppModel, start_day: i64, end_day: i64) -> UsageSummary {
    let mut out = UsageSummary::default();
    let mut apps: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let mut days: Vec<i64> = Vec::new();

    for u in &model.usage {
        if u.day < start_day || u.day > end_day {
            continue;
        }
        if !days.contains(&u.day) {
            days.push(u.day);
        }
        *apps.entry(u.app.clone()).or_insert(0) += u.active_sec;
    }
    out.days = days.len() as i64;
    let total: i64 = model
        .usage
        .iter()
        .filter(|u| u.day >= start_day && u.day <= end_day)
        .map(|u| u.active_sec)
        .sum();
    out.total_hours = total as f32 / 3600.0;
    if out.days > 0 {
        out.avg_hours_per_day = out.total_hours / out.days as f32;
    }
    out.top_apps = top_items(apps, 3);
    out
}

// ---------------------------------------------------------------- 文案工具

/// `6.8 小时` / `8 小时`（与界面里睡眠的口径一致）。
pub fn hours_label(h: f32) -> String {
    if (h - h.round()).abs() < 0.05 {
        format!("{:.0} 小时", h)
    } else {
        format!("{h:.1} 小时")
    }
}

/// `45 分钟` / `1.5 小时`。
pub fn minutes_label(min: f32) -> String {
    if min < 60.0 {
        format!("{min:.0} 分钟")
    } else {
        hours_label(min / 60.0)
    }
}

/// 趋势：`↑ 0.3` / `↓ 0.5` / `持平`。
pub fn trend_label(delta: f32) -> String {
    if delta >= 0.05 {
        format!("↑ {:.1} 小时", delta)
    } else if delta <= -0.05 {
        format!("↓ {:.1} 小时", -delta)
    } else {
        "持平".to_string()
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppUsage, GymRecord, HrSample, Measure};

    fn day(y: i64, mo: i64, d: i64) -> i64 {
        crate::model::ymd_to_epoch_day(y, mo, d)
    }

    fn sleep(d: i64, mins: i64) -> SleepNight {
        SleepNight {
            epoch_day: d,
            total_minutes: mins,
            ..Default::default()
        }
    }

    fn model_with() -> AppModel {
        let mut m = AppModel::new();
        // 睡眠：11-15 与 11-19 各一晚，窗口外 11-10 一晚不该被算进来。
        m.sleeps = vec![
            sleep(day(2026, 11, 15), 420),
            sleep(day(2026, 11, 19), 480),
            sleep(day(2026, 11, 10), 300),
        ];
        // 训练：窗口内两组 + 窗口外一组。
        m.records = vec![
            GymRecord {
                id: "a".into(),
                date: "2026-11-18".into(),
                reps: Some(10),
                weight: Some(60.0),
                part: Some("胸".into()),
                action: Some("卧推".into()),
                ..Default::default()
            },
            GymRecord {
                id: "b".into(),
                date: "2026-11-18".into(),
                reps: Some(8),
                weight: Some(50.0),
                part: Some("背".into()),
                action: Some("引体".into()),
                ..Default::default()
            },
            GymRecord {
                id: "c".into(),
                date: "2026-11-01".into(),
                reps: Some(99),
                weight: Some(99.0),
                ..Default::default()
            },
        ];
        m.hr_samples = vec![HrSample {
            at_millis: 1_700_000_000_000,
            bpm: 70,
        }];
        m.measures = vec![Measure {
            bpm: 80,
            finished_at_millis: 1_700_000_000_000,
            duration_sec: 30,
            source: Some("band".into()),
            quality: None,
        }];
        m.usage = vec![AppUsage {
            day: day(2026, 11, 18),
            source: "desktop".into(),
            app: "Code".into(),
            active_sec: 3600,
        }];
        m
    }

    #[test]
    fn report_only_counts_data_inside_the_window() {
        let m = model_with();
        let end = day(2026, 11, 19);
        let r = build_report(&m, 5, end);
        // 11-15 与 11-19 两晚；11-10 在窗口外。
        assert_eq!(r.sleep.nights, 2);
        // 训练只有 11-18 的两组，11-01 那组在窗口外。
        assert_eq!(r.exercise.sets, 2);
        assert_eq!(r.exercise.total_reps, 18);
        assert_eq!(r.exercise.active_days, 1);
        // 容量 = 10×60 + 8×50 = 1000
        assert_eq!(r.exercise.volume_kg.round() as i64, 1000);
        // 使用数据只有 11-18 一天、1 小时。
        assert_eq!(r.usage.days, 1);
        assert_eq!(r.usage.total_hours.round() as i64, 1);
        assert!(r.has_data);
    }

    #[test]
    fn report_window_bounds_are_inclusive() {
        assert_eq!(window_start_day(100, 5), 96);
        assert_eq!(window_start_day(100, 1), 100);
        // 越界的窗口天数要被夹住，不能算出负数窗口。
        assert_eq!(window_start_day(100, 0), 100);
        assert_eq!(window_start_day(100, 999), 100 - (MAX_WINDOW_DAYS - 1));
    }

    #[test]
    fn report_text_mentions_sleep_and_training() {
        let m = model_with();
        let r = build_report(&m, 5, day(2026, 11, 19));
        let body = r.body();
        assert!(body.contains("睡眠"), "正文应提到睡眠：{body}");
        assert!(body.contains("运动"), "正文应提到运动：{body}");
        assert!(r.summary.contains("睡眠"));
        assert!(r.title.contains("5"));
    }

    #[test]
    fn empty_window_produces_empty_report_without_data() {
        let m = AppModel::new();
        let r = build_report(&m, 5, day(2026, 11, 19));
        assert!(!r.has_data);
        assert_eq!(r.sleep.nights, 0);
        assert!(!r.summary.is_empty());
        assert!(!r.lines.is_empty());
    }

    #[test]
    fn report_id_is_stable_for_the_same_instant_and_unique_otherwise() {
        let a = make_report_id(day(2026, 11, 19), 1_700_000_000);
        let b = make_report_id(day(2026, 11, 19), 1_700_000_000);
        let c = make_report_id(day(2026, 11, 19), 1_700_000_001);
        assert_eq!(a, b, "同一份报告重试时 id 必须不变");
        assert_ne!(a, c, "不同报告 id 必须不同");
    }

    #[test]
    fn sleep_delta_compares_with_previous_window() {
        let mut m = AppModel::new();
        // 上一窗口（11-10~11-14）一晚 300 分钟；本窗口（11-15~11-19）一晚 480 分钟。
        m.sleeps = vec![
            sleep(day(2026, 11, 10), 300),
            sleep(day(2026, 11, 19), 480),
        ];
        let r = build_report(&m, 5, day(2026, 11, 19));
        assert_eq!(r.sleep.nights, 1);
        assert_eq!(r.sleep.avg_hours.round() as i64, 8);
        // 8 - 5 = 3 小时
        assert_eq!(r.sleep.delta_hours.round() as i64, 3);
    }

    #[test]
    fn stair_and_hiit_sessions_are_counted_by_date() {
        let mut m = AppModel::new();
        m.stair_sessions = vec![
            serde_json::json!({"date":"2026-11-18","duration":600000,"floors":20}),
            serde_json::json!({"date":"2026-11-01","duration":600000,"floors":99}),
        ];
        m.hiit_sessions = vec![serde_json::json!({"date":"2026-11-17","duration":1_200_000})];
        let r = build_report(&m, 5, day(2026, 11, 19));
        assert_eq!(r.exercise.stair_sessions, 1);
        assert_eq!(r.exercise.stair_floors, 20);
        assert_eq!(r.exercise.stair_minutes.round() as i64, 10);
        assert_eq!(r.exercise.hiit_sessions, 1);
        assert_eq!(r.exercise.hiit_minutes.round() as i64, 20);
    }

    #[test]
    fn heart_measures_split_by_source() {
        let mut m = AppModel::new();
        // 时间戳要落在窗口内（2026-11-18 当天），否则会被窗口过滤掉。
        let base = crate::model::ymd_to_epoch_day(2026, 11, 18) * 86_400_000;
        m.measures = vec![
            Measure {
                bpm: 70,
                finished_at_millis: base,
                duration_sec: 30,
                source: Some("band".into()),
                quality: None,
            },
            Measure {
                bpm: 71,
                finished_at_millis: base + 1,
                duration_sec: 30,
                source: Some("phone_ppg".into()),
                quality: Some(90),
            },
        ];
        let r = build_report(&m, 5, day(2026, 11, 19));
        assert_eq!(r.heart.measures, 2);
        assert_eq!(r.heart.band_measures, 1);
        assert_eq!(r.heart.ppg_measures, 1);
    }

    #[test]
    fn body_puts_the_conclusion_first_then_the_details() {
        let m = model_with();
        let r = build_report(&m, 5, day(2026, 11, 19));
        let body = r.body();
        assert!(body.starts_with(&r.summary), "正文第一行应是一句结论");
        for l in &r.lines {
            assert!(body.contains(l), "正文应包含明细：{l}");
        }
    }

    #[test]
    fn hour_and_minute_labels_match_ui_wording() {        assert_eq!(hours_label(7.8), "7.8 小时");
        assert_eq!(hours_label(8.0), "8 小时");
        assert_eq!(minutes_label(45.0), "45 分钟");
        assert_eq!(minutes_label(90.0), "1.5 小时");
        assert_eq!(trend_label(0.4), "↑ 0.4 小时");
        assert_eq!(trend_label(-0.4), "↓ 0.4 小时");
        assert_eq!(trend_label(0.01), "持平");
    }
}
