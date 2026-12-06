//! 桌面小组件（今日碎片 / 昨晚睡眠）的数据推导：纯函数、无 I/O、可单测。
//!
//! 口径 1:1 复刻原 Rainmeter 桥接脚本 `vigorhub_bridge.py`（用户 2026-12-03 定稿），
//! 把「手机小组件的桌面复刻」搬到 vigorhub 进程内后，桥接对这两块卡片可以退役：
//! - 今日碎片：近 8 周（8 列 × 周一到周日 7 行）每天活跃秒数 → 6 级蓝色热力
//! - 昨晚睡眠：最近一晚总时长 + 深睡/浅睡/REM 分期条 + 近 3 晚列表
//!
//! 布局常量与原皮肤 .ini 的坐标一一对应，[`crate::widget`] 负责把这里的视图模型
//! 映射成 winpane 元素。

use std::collections::HashMap;

use crate::model::{
    epoch_day_to_date, epoch_day_to_iso, millis_to_local_epoch_day, AppModel, SleepNight,
    LOCAL_UTC_OFFSET_SECS,
};

// ================================================================ 布局常量（来自皮肤 .ini）

/// 卡片几何常量，坐标单位 = winpane 逻辑像素，与皮肤 .ini 数值一致。
pub mod frame {
    /// 今日碎片卡片：220×212，默认放在 (1203, 383)。
    pub const FRAG_SIZE: (f32, f32) = (220.0, 212.0);
    pub const FRAG_POS: (i32, i32) = (1203, 383);
    /// 昨晚睡眠卡片：360×280，默认放在 (1880, 70)。
    pub const SLEEP_SIZE: (f32, f32) = (360.0, 280.0);
    pub const SLEEP_POS: (i32, i32) = (1880, 70);
    /// 顶部拖动条高度（逻辑像素）：两块卡片的标题都在这一条里。
    pub const DRAG_H: u32 = 30;

    /// 热力格子：8 列 × 7 行，首格 (26,45)，步距 21，格子 20×20 圆角 3。
    pub const CELL0: (f32, f32) = (26.0, 45.0);
    pub const CELL_STEP: f32 = 21.0;
    pub const CELL_SIZE: f32 = 20.0;
    /// 碎片卡片右上角文本的右边缘（W=220 - 右边距 14）。
    pub const FRAG_RIGHT: f32 = 206.0;
    /// 睡眠卡片右侧文本的右边缘（W=360 - 右边距 18）。
    pub const SLEEP_RIGHT: f32 = 342.0;
    /// 分期条：x=18 起，总宽 300，高 10，圆角 5。
    pub const BAR_X: f32 = 18.0;
    pub const BAR_Y: f32 = 120.0;
    pub const BAR_W: f32 = 300.0;
    /// 近 3 晚行条的最大宽度 / 时长封顶（10 小时）。
    pub const ROW_BAR_W: f32 = 96.0;
    pub const ROW_CAP_MIN: i64 = 600;
}

/// 热力图 6 级蓝色（对齐手机「今日碎片」点阵配色，也即原皮肤 HEAT_RGB）。
pub const HEAT_COLORS: [[u8; 4]; 6] = [
    [35, 48, 68, 130],
    [45, 80, 128, 190],
    [60, 120, 190, 215],
    [85, 160, 225, 235],
    [120, 195, 245, 250],
    [160, 220, 255, 255],
];

/// 睡眠分期条配色（与皮肤一致：深睡=电光蓝 / 浅睡=紫 / REM=薄荷青）。
pub const STAGE_DEEP: [u8; 4] = [91, 140, 255, 255];
pub const STAGE_LIGHT: [u8; 4] = [167, 139, 250, 255];
pub const STAGE_REM: [u8; 4] = [57, 214, 176, 255];

/// 小组件文本统一用微软雅黑 UI（与原皮肤 FontFace 相同）。
pub const FONT_FAMILY: &str = "Microsoft YaHei UI";

// ================================================================ 快照

/// 主线程从 [`crate::model::AppModel`] 抽出的轻量快照，经 channel 交给小组件线程。
/// 线程内所有推导只依赖快照 + 本地时间，不回头碰 GPUI 模型。
#[derive(Clone, Debug, Default)]
pub struct WidgetSnapshot {
    pub sleeps: Vec<SleepNight>,
    /// (epoch_day, 当天总活跃秒数)，已按天聚合（usage 本身是 天×来源×应用）。
    pub usage_days: Vec<(i64, i64)>,
    /// 最近一段屏幕熄屏/手机闲置区间 (start_ms, end_ms)，用于底部「X起 Y睡」。
    pub screen_last: Option<(i64, i64)>,
    /// 抓快照时的 UTC 毫秒时间戳。
    pub now_millis: i64,
}

impl WidgetSnapshot {
    /// 在 GPUI 主线程调用（`store::save` / `widget::update` 处）。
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

// ================================================================ 今日碎片

/// 「今日碎片」卡片的全部动态内容。
#[derive(Clone, Debug, PartialEq)]
pub struct FragmentView {
    /// 右上角「数据截至」时刻，本地 HH:MM。
    pub updated: String,
    /// 「48 天」：有使用数据的天数。
    pub days_label: String,
    /// 底部一行「03:58起 15:37睡」，来自最近一段屏幕熄屏区间。
    pub sleep_line: String,
    /// 恰 56 项：idx = col*7 + row（列=周 从旧到新，行=周一到周日）。
    pub cells: [[u8; 4]; 56],
}

/// 第 idx 格的左上角坐标。
pub fn cell_xy(idx: usize) -> (f32, f32) {
    let col = (idx / 7) as f32;
    let row = (idx % 7) as f32;
    (frame::CELL0.0 + col * frame::CELL_STEP, frame::CELL0.1 + row * frame::CELL_STEP)
}

/// 活跃秒数 → 热力级别（相对峰值 6 级，阈值同桥接脚本）。
pub fn heat_level(sec: i64, peak: i64) -> usize {
    if sec <= 0 || peak <= 0 {
        return 0;
    }
    let r = sec as f64 / peak as f64;
    if r < 0.12 {
        1
    } else if r < 0.3 {
        2
    } else if r < 0.55 {
        3
    } else if r < 0.8 {
        4
    } else {
        5
    }
}

/// 8 周 × 7 天的格子颜色。`day = today - (7-col)*7 + row - weekday`：
/// 最后一列是本周（右下角 = 今天），行 0 = 周一。
pub fn fragment_cells(usage_days: &[(i64, i64)], today: i64, weekday: i64) -> [[u8; 4]; 56] {
    let by_day: HashMap<i64, i64> = usage_days.iter().copied().collect();
    let peak = by_day.values().copied().max().unwrap_or(0);
    let mut cells = [[0u8; 4]; 56];
    for col in 0..8usize {
        for row in 0..7usize {
            let idx = col * 7 + row;
            let day = today - (7 - col as i64) * 7 + row as i64 - weekday;
            let sec = by_day.get(&day).copied().unwrap_or(0);
            cells[idx] = HEAT_COLORS[heat_level(sec, peak)];
        }
    }
    cells
}

pub fn fragment_view(snap: &WidgetSnapshot) -> FragmentView {
    let cells = fragment_cells(&snap.usage_days, snap.today(), snap.weekday());
    let updated = local_hhmm(snap.now_millis);
    let days_label = format!("{} 天", snap.usage_days.len());
    let sleep_line = match snap.screen_last {
        Some((start, end)) => format!("{}起 {}睡", local_hhmm(start), local_hhmm(end)),
        None => "—".to_string(),
    };
    FragmentView {
        updated,
        days_label,
        sleep_line,
        cells,
    }
}

// ================================================================ 昨晚睡眠

/// 近 3 晚里的一行。
#[derive(Clone, Debug, PartialEq)]
pub struct NightRow {
    /// `MM-DD`。
    pub date: String,
    /// 时长条宽度（0..96），按 10 小时封顶、最短 2。
    pub bar_w: f32,
    /// `11h39分`。
    pub hours: String,
    /// `23:10 → 07:00`，无起止记录时为 `—`。
    pub range: String,
}

/// 「昨晚睡眠」卡片的全部动态内容。
#[derive(Clone, Debug, PartialEq)]
pub struct SleepView {
    /// 大字时长 `11h39分`。
    pub total_label: String,
    /// 醒来那天的 `yyyy-MM-dd`。
    pub date_label: String,
    /// `23:10 → 07:00`。
    pub range_label: String,
    pub deep_label: String,
    pub light_label: String,
    pub rem_label: String,
    /// 分期条各段宽度（x 依次为 18 / 18+deep / 18+deep+light，总宽 300）。
    pub deep_w: f32,
    pub light_w: f32,
    pub rem_w: f32,
    /// 恰 3 条（不足补 `—`）。
    pub rows: [NightRow; 3],
}

/// 分钟数 → `11h39分` / `45分` / `0分`（桥接脚本的 hm()）。
pub fn hm(minutes: i64) -> String {
    let v = minutes.max(0);
    if v >= 60 {
        format!("{}h{:02}分", v / 60, v % 60)
    } else {
        format!("{v}分")
    }
}

/// 入睡/醒来「当天第几分钟」→ `23:10 → 07:00`；没有时刻记录时 `—`。
pub fn night_range(bed_minutes: i64, wake_minutes: i64) -> String {
    if (bed_minutes == 0 && wake_minutes == 0) || bed_minutes == wake_minutes {
        return "—".to_string();
    }
    format!(
        "{} → {}",
        SleepNight::clock(bed_minutes),
        SleepNight::clock(wake_minutes)
    )
}

/// 分期条三段宽度：以 deep+light+rem 为分母（清醒不进条），末段补满避免留缝。
pub fn stage_bar_widths(deep: i64, light: i64, rem: i64) -> (f32, f32, f32) {
    let total = frame::BAR_W as f64;
    let seg = (deep + light + rem).max(1) as f64;
    let dw = (total * deep as f64 / seg).round();
    let lw = (total * light as f64 / seg).round();
    (dw as f32, lw as f32, (total - dw - lw) as f32)
}

/// 近 3 晚行条宽度：10 小时封顶、四舍五入、最短 2。
pub fn night_bar_w(minutes: i64) -> f32 {
    let capped = minutes.clamp(0, frame::ROW_CAP_MIN);
    f32::max(
        2.0,
        (frame::ROW_BAR_W as f64 * capped as f64 / frame::ROW_CAP_MIN as f64).round() as f32,
    )
}

pub fn sleep_view(snap: &WidgetSnapshot) -> SleepView {
    let empty_row = NightRow {
        date: "—".to_string(),
        bar_w: 0.0,
        hours: "—".to_string(),
        range: "—".to_string(),
    };
    let mut rows = [empty_row.clone(), empty_row.clone(), empty_row];
    let mut recent: Vec<&SleepNight> = snap.sleeps.iter().collect();
    // sleeps 已按醒来日去重合并；这里降序取前 3。
    recent.sort_unstable_by(|a, b| b.epoch_day.cmp(&a.epoch_day));

    let Some(last) = recent.first().copied() else {
        return SleepView {
            total_label: "—".to_string(),
            date_label: "—".to_string(),
            range_label: "—".to_string(),
            deep_label: "—".to_string(),
            light_label: "—".to_string(),
            rem_label: "—".to_string(),
            deep_w: 0.0,
            light_w: 0.0,
            rem_w: 0.0,
            rows,
        };
    };

    let total_label = hm(last.total_minutes);
    let date_label = epoch_day_to_iso(last.epoch_day);
    let range_label = night_range(last.bed_minutes, last.wake_minutes);
    let (deep_w, light_w, rem_w) =
        stage_bar_widths(last.deep_minutes, last.light_minutes, last.rem_minutes);
    let deep_label = hm(last.deep_minutes);
    let light_label = hm(last.light_minutes);
    let rem_label = hm(last.rem_minutes);
    for (i, s) in recent.iter().take(3).enumerate() {
        rows[i] = NightRow {
            date: epoch_day_to_date(s.epoch_day),
            bar_w: night_bar_w(s.total_minutes),
            hours: hm(s.total_minutes),
            range: night_range(s.bed_minutes, s.wake_minutes),
        };
    }
    SleepView {
        total_label,
        date_label,
        range_label,
        deep_label,
        light_label,
        rem_label,
        deep_w,
        light_w,
        rem_w,
        rows,
    }
}

// ================================================================ 文本工具

/// UTC 毫秒 → 本地 `HH:MM`（东八区约定与 model.rs 一致）。
pub fn local_hhmm(ms: i64) -> String {
    let secs = ms.div_euclid(1000) + LOCAL_UTC_OFFSET_SECS;
    let tod = secs.rem_euclid(86_400);
    format!("{:02}:{:02}", tod / 3600, tod % 3600 / 60)
}

/// 估算文本宽度：CJK / 全角 ≈ 1.0em，其余 ≈ 0.55em。
/// winpane 文本没有 align 字段，右对齐只能自己算起点 x。
pub fn text_est_width(text: &str, font_size: f32) -> f32 {
    let em: f32 = text
        .chars()
        .map(|ch| {
            let c = ch as u32;
            // CJK 统一表意、CJK 标点、全角形式
            let wide = (0x2E80..=0x9FFF).contains(&c)
                || (0x3000..=0x303F).contains(&c)
                || (0xFF00..=0xFFEF).contains(&c);
            if wide {
                1.0
            } else {
                0.55
            }
        })
        .sum();
    em * font_size
}

/// 右对齐文本的起点 x：右边缘 - 估宽。
pub fn right_x(text: &str, font_size: f32, right_edge: f32) -> f32 {
    right_edge - text_est_width(text, font_size)
}

// ================================================================ 测试

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ymd_to_epoch_day, SleepNight};

    fn snap(sleeps: Vec<SleepNight>, usage_days: Vec<(i64, i64)>) -> WidgetSnapshot {
        WidgetSnapshot {
            sleeps,
            usage_days,
            screen_last: None,
            now_millis: 0,
        }
    }

    #[test]
    fn heat_level_thresholds() {
        // sec<=0 恒为 0 级；其余按 r = sec/peak 的 <0.12/<0.3/<0.55/<0.8 分档
        assert_eq!(heat_level(0, 1000), 0);
        assert_eq!(heat_level(-5, 1000), 0);
        assert_eq!(heat_level(119, 1000), 1);
        assert_eq!(heat_level(120, 1000), 2);
        assert_eq!(heat_level(300, 1000), 3);
        assert_eq!(heat_level(550, 1000), 4);
        assert_eq!(heat_level(800, 1000), 5);
        assert_eq!(heat_level(1000, 1000), 5);
        assert_eq!(heat_level(50, 0), 0); // 峰值为 0（无数据）防御
    }

    #[test]
    fn fragment_grid_maps_week_columns() {
        // 2026-12-06 是周日（weekday=6）
        let today = ymd_to_epoch_day(2026, 12, 6);
        let weekday = (today + 3).rem_euclid(7);
        assert_eq!(weekday, 6);
        let usage = vec![(today, 1000), (today - 1, 500)];
        let cells = fragment_cells(&usage, today, weekday);
        // 右下角 (col=7,row=6) = 今天；其上方一行（row=5）= 昨天
        assert_eq!(cells[7 * 7 + 6], HEAT_COLORS[5]); // 今天 = 峰值
        assert_eq!(cells[7 * 7 + 5], HEAT_COLORS[heat_level(500, 1000)]); // 昨天 0.5 → 4 级
        // 最左列（col=0）全是 8 周前，无数据 → 0 级
        assert_eq!(cells[0], HEAT_COLORS[0]);
        // idx 布局：列 = idx/7，行 = idx%7（与皮肤 F00..F55 的 x/y 一致）
        let (x, y) = cell_xy(55);
        assert_eq!((x, y), (26.0 + 7.0 * 21.0, 45.0 + 6.0 * 21.0));
    }

    #[test]
    fn hm_labels() {
        assert_eq!(hm(0), "0分");
        assert_eq!(hm(45), "45分");
        assert_eq!(hm(59), "59分");
        assert_eq!(hm(60), "1h00分");
        assert_eq!(hm(699), "11h39分");
    }

    #[test]
    fn night_range_labels() {
        assert_eq!(night_range(1390, 420), "23:10 → 07:00");
        assert_eq!(night_range(0, 0), "—");
        assert_eq!(night_range(420, 420), "—");
        // 负数/超一天的分钟也要归到一天内
        assert_eq!(night_range(-30, 480), "23:30 → 08:00");
    }

    #[test]
    fn stage_bar_widths_fill_remainder() {
        assert_eq!(stage_bar_widths(90, 180, 30), (90.0, 180.0, 30.0));
        // 末段补满：不因四舍五入留缝
        assert_eq!(stage_bar_widths(100, 100, 101), (100.0, 100.0, 100.0));
        assert_eq!(stage_bar_widths(1, 0, 0), (300.0, 0.0, 0.0));
        // 全零：分母保护为 1，各段都算出 0，rem 作为末段补满（与桥接脚本一致；
        // 完全无数据时的 (0,0,0) 由 sleep_view 的空态单独给出）
        assert_eq!(stage_bar_widths(0, 0, 0), (0.0, 0.0, 300.0));
    }

    #[test]
    fn night_bar_clamps() {
        assert_eq!(night_bar_w(0), 2.0);
        assert_eq!(night_bar_w(300), 48.0);
        assert_eq!(night_bar_w(600), 96.0);
        assert_eq!(night_bar_w(1200), 96.0); // 封顶 10 小时
    }

    #[test]
    fn local_hhmm_uses_utc8() {
        // 2026-12-06 12:45:00 UTC → 本地 20:45
        let base = ymd_to_epoch_day(2026, 12, 6) * 86_400 + 12 * 3600 + 45 * 60;
        assert_eq!(local_hhmm(base * 1000), "20:45");
        // 跨 0 点：16:05 UTC → 次日 00:05
        let late = base + 3 * 3600 + 20 * 60;
        assert_eq!(local_hhmm(late * 1000), "00:05");
    }

    #[test]
    fn text_width_and_right_align() {
        assert!((text_est_width("ABC", 10.0) - 16.5).abs() < 1e-4);
        assert!((text_est_width("今日碎片", 11.0) - 44.0).abs() < 1e-4);
        assert!((right_x("20:45", 8.0, 206.0) - (206.0 - 8.0 * 0.55 * 5.0)).abs() < 1e-4);
    }

    #[test]
    fn sleep_view_empty_state() {
        let v = sleep_view(&snap(vec![], vec![]));
        assert_eq!(v.total_label, "—");
        assert_eq!(v.range_label, "—");
        assert_eq!((v.deep_w, v.light_w, v.rem_w), (0.0, 0.0, 0.0));
        assert!(v.rows.iter().all(|r| r.date == "—"));
    }

    #[test]
    fn sleep_view_latest_night_and_recent3() {
        let base = ymd_to_epoch_day(2026, 12, 1);
        let mk = |day: i64, total: i64| SleepNight {
            epoch_day: day,
            total_minutes: total,
            bed_minutes: 1390,
            wake_minutes: 420,
            deep_minutes: total / 4,
            light_minutes: total / 2,
            rem_minutes: total - total / 4 - total / 2,
            ..SleepNight::default()
        };
        // 乱序给出，验证取最大醒来日 + 近 3 晚排序
        let s = snap(
            vec![mk(base, 400), mk(base + 2, 600), mk(base + 1, 500), mk(base + 3, 700)],
            vec![],
        );
        let v = sleep_view(&s);
        assert_eq!(v.date_label, epoch_day_to_iso(base + 3));
        assert_eq!(v.total_label, "11h40分");
        assert_eq!(v.rows[0].date, epoch_day_to_date(base + 3));
        assert_eq!(v.rows[1].date, epoch_day_to_date(base + 2));
        assert_eq!(v.rows[2].date, epoch_day_to_date(base + 1));
        // 分期条：deep/4=175, light/2=350, rem=175 → 300×(175/700, 350/700, 175/700)
        assert_eq!((v.deep_w, v.light_w, v.rem_w), (75.0, 150.0, 75.0));
    }

    #[test]
    fn fragment_view_labels() {
        let mut s = snap(vec![], vec![(100, 3600), (101, 1200)]);
        s.screen_last = Some((86_400_000 * 20600 + 19 * 3_600_000, 86_400_000 * 20600 + 23 * 3_600_000));
        s.now_millis = 86_400_000 * 20601 + 12 * 3_600_000; // 本地 20:00
        let v = fragment_view(&s);
        assert_eq!(v.days_label, "2 天");
        assert_eq!(v.updated, "20:00");
        assert_eq!(v.sleep_line, "03:00起 07:00睡");
        // 56 格都有颜色且首尾是合法热力色
        assert_eq!(v.cells.len(), 56);
        assert!(HEAT_COLORS.contains(&v.cells[0]));
    }

    #[test]
    fn snapshot_today_is_local() {
        // 2026-12-06 17:00 UTC = 本地 2026-12-07 01:00 → today 应是本地口径
        let day = ymd_to_epoch_day(2026, 12, 6);
        let mut s = snap(vec![], vec![]);
        s.now_millis = (day * 86_400 + 17 * 3600) * 1000;
        assert_eq!(s.today(), day + 1);
        // 2026-12-07 是周一
        assert_eq!(s.weekday(), 0);
    }
}
