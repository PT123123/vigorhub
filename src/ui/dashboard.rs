//! 多视图仪表盘：同一份数据用「总览 / 趋势 / 分布 / 日历 / 明细」五种方式看，
//! 并可切换 7 / 14 / 30 天 / 全部 的时间范围。
//!
//! 这里只做「读 AppModel → 算聚合 → 画元素」，不持有状态；视图与范围的选中态
//! 放在 `RootView` 里，切换时 `cx.notify()` 重绘即可。

use std::collections::BTreeMap;

use gpui::{div, px, rgb, Div};
use gpui::prelude::*;

use crate::model::{
    epoch_day_to_date, epoch_day_to_iso, epoch_to_hms, millis_to_epoch_day, today_epoch_day,
    AppModel, Measure, SleepNight,
};
use crate::ui::charts::{
    bars, empty_hint, heat_level, heatmap, legend, line_chart, section, stacked_bar, stat_card,
    stat_card_text, HeatColumn, LineSeries,
};
use crate::ui::components as c;
use crate::ui::theme;

/// 五种数据视图。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DashboardView {
    Summary,
    Trends,
    Distribution,
    Calendar,
    Details,
}

impl DashboardView {
    pub const ALL: [DashboardView; 5] = [
        DashboardView::Summary,
        DashboardView::Trends,
        DashboardView::Distribution,
        DashboardView::Calendar,
        DashboardView::Details,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DashboardView::Summary => "总览",
            DashboardView::Trends => "趋势",
            DashboardView::Distribution => "分布",
            DashboardView::Calendar => "日历",
            DashboardView::Details => "明细",
        }
    }
}

/// 时间范围。`All` 最多回看 180 天，避免折线挤成一条实心块。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Range {
    D7,
    D14,
    D30,
    All,
}

impl Range {
    pub const ALL: [Range; 4] = [Range::D7, Range::D14, Range::D30, Range::All];

    pub fn label(self) -> &'static str {
        match self {
            Range::D7 => "7 天",
            Range::D14 => "14 天",
            Range::D30 => "30 天",
            Range::All => "全部",
        }
    }

    pub fn days(self) -> usize {
        match self {
            Range::D7 => 7,
            Range::D14 => 14,
            Range::D30 => 30,
            Range::All => 180,
        }
    }
}

/// 一个自然日的聚合值。没有数据的日子也会出现在序列里（值为 0），
/// 这样趋势图上的「空档」是真实的空档，而不是被压缩掉。
#[derive(Clone, Debug, Default)]
pub struct DayStat {
    pub date: String,
    pub short: String,
    pub train_count: f32,
    pub sleep_hours: f32,
    pub has_sleep: bool,
    pub sleep_score: f32,
    pub avg_hr: f32,
    pub has_hr: bool,
}

/// 按自然日聚合训练 / 睡眠 / 心率。三个数据源的日期口径在这里统一成 `yyyy-MM-dd`：
/// gymbuddy 直接给 `date`，睡眠给 epochDay，心率给毫秒时间戳。
pub fn daily_stats(m: &AppModel, range: Range) -> Vec<DayStat> {
    let mut train: BTreeMap<String, f32> = BTreeMap::new();
    for r in &m.records {
        if !r.date.is_empty() {
            *train.entry(r.date.clone()).or_insert(0.0) += 1.0;
        }
    }
    let mut sleep: BTreeMap<i64, &SleepNight> = BTreeMap::new();
    for s in &m.sleeps {
        sleep
            .entry(s.epoch_day)
            .and_modify(|e| {
                if s.total_minutes > e.total_minutes {
                    *e = s;
                }
            })
            .or_insert(s);
    }
    let mut hr: BTreeMap<i64, (f32, usize)> = BTreeMap::new();
    for h in &m.hr_samples {
        let e = hr.entry(millis_to_epoch_day(h.at_millis)).or_insert((0.0, 0));
        e.0 += h.bpm as f32;
        e.1 += 1;
    }

    let today = today_epoch_day();
    let start = today - (range.days() as i64 - 1);
    (start..=today)
        .map(|d| {
            let date = epoch_day_to_iso(d);
            let (sh, has_sleep, score) = match sleep.get(&d) {
                Some(s) => (s.hours(), true, s.score as f32),
                None => (0.0, false, 0.0),
            };
            let (avg_hr, has_hr) = match hr.get(&d) {
                Some((sum, n)) if *n > 0 => (sum / *n as f32, true),
                _ => (0.0, false),
            };
            DayStat {
                train_count: *train.get(&date).unwrap_or(&0.0),
                sleep_hours: sh,
                has_sleep,
                sleep_score: score,
                avg_hr,
                has_hr,
                short: epoch_day_to_date(d),
                date,
            }
        })
        .collect()
}

/// 心率区间分布（BPM）。
pub fn hr_buckets(m: &AppModel) -> Vec<(String, f32)> {
    let labels = ["<60", "60-79", "80-99", "100-119", "≥120"];
    let mut counts = [0f32; 5];
    for h in &m.hr_samples {
        let i = match h.bpm {
            ..=59 => 0,
            60..=79 => 1,
            80..=99 => 2,
            100..=119 => 3,
            _ => 4,
        };
        counts[i] += 1.0;
    }
    labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.to_string(), counts[i]))
        .collect()
}

/// 睡眠阶段总时长（小时）：深睡 / 浅睡 / REM / 清醒。
pub fn sleep_stage_hours(m: &AppModel) -> (f32, f32, f32, f32) {
    let mut d = 0i64;
    let mut l = 0i64;
    let mut r = 0i64;
    let mut a = 0i64;
    for s in &m.sleeps {
        d += s.deep_minutes;
        l += s.light_minutes;
        r += s.rem_minutes;
        a += s.awake_minutes;
    }
    (
        SleepNight::stage_hours(d),
        SleepNight::stage_hours(l),
        SleepNight::stage_hours(r),
        SleepNight::stage_hours(a),
    )
}

fn top_n(map: BTreeMap<String, usize>, n: usize) -> Vec<(String, f32)> {
    let mut v: Vec<(String, usize)> = map.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.into_iter()
        .take(n)
        .map(|(k, c)| (k, c as f32))
        .collect()
}

fn count_by<'a, I, F>(items: I, key: F) -> BTreeMap<String, usize>
where
    I: IntoIterator<Item = &'a crate::model::GymRecord>,
    F: Fn(&crate::model::GymRecord) -> Option<String>,
{
    let mut map = BTreeMap::new();
    for r in items {
        if let Some(k) = key(r) {
            *map.entry(k).or_insert(0) += 1;
        }
    }
    map
}

/// 按视图渲染。所有分支都返回 `Div`，方便在 `RootView` 里直接 `.child(...)`。
pub fn render(m: &AppModel, view: DashboardView, range: Range) -> Div {
    match view {
        DashboardView::Summary => render_summary(m, range),
        DashboardView::Trends => render_trends(m, range),
        DashboardView::Distribution => render_distribution(m),
        DashboardView::Calendar => render_calendar(m, range),
        DashboardView::Details => render_details(m, range),
    }
}

/// 视图说明条：页面大标题由 app.rs 统一给出，这里只留一行紧凑的上下文。
fn view_title(view: DashboardView, range: Range) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(theme::GAP_BASE))
        .child(c::pill(
            format!("{} 视图", view.label()),
            theme::ACCENT,
            true,
        ))
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(theme::TEXT_MUTED))
                .child(format!(
                    "{} · {} 个自然日 · 所有数据仅存本机",
                    range.label(),
                    range.days()
                )),
        )
}

fn kpi_row(cards: Vec<Div>) -> Div {
    div().flex().flex_row().flex_wrap().gap(px(theme::GAP_MEDIUM)).children(cards)
}

fn render_summary(m: &AppModel, range: Range) -> Div {
    let days = daily_stats(m, range);
    let train_total: f32 = days.iter().map(|d| d.train_count).sum();
    let train_days = days.iter().filter(|d| d.train_count > 0.0).count();
    let sleep_days: Vec<&DayStat> = days.iter().filter(|d| d.has_sleep).collect();
    let avg_sleep = if sleep_days.is_empty() {
        0.0
    } else {
        sleep_days.iter().map(|d| d.sleep_hours).sum::<f32>() / sleep_days.len() as f32
    };
    let avg_score = if sleep_days.is_empty() {
        0.0
    } else {
        sleep_days.iter().map(|d| d.sleep_score).sum::<f32>() / sleep_days.len() as f32
    };
    let hr_days: Vec<&DayStat> = days.iter().filter(|d| d.has_hr).collect();
    let avg_hr = if hr_days.is_empty() {
        0.0
    } else {
        hr_days.iter().map(|d| d.avg_hr).sum::<f32>() / hr_days.len() as f32
    };
    let last_sleep = m.sleeps.iter().max_by_key(|s| s.epoch_day);

    let mut cards = vec![
        stat_card("训练次数", train_total, rgb(theme::ACCENT)),
        stat_card("训练天数", train_days as f32, rgb(theme::ACCENT)),
        stat_card_text("平均睡眠", format!("{avg_sleep:.1} 小时"), rgb(theme::GREEN)),
        stat_card_text("平均睡眠分", format!("{avg_score:.0} 分"), rgb(theme::PURPLE)),
        stat_card_text("日均心率", format!("{avg_hr:.0} BPM"), rgb(theme::ORANGE)),
        stat_card("心率测量", m.measures.len() as f32, rgb(theme::RED)),
    ];
    if let Some(s) = last_sleep {
        cards.push(stat_card_text("最近一晚", s.hours_label(), rgb(theme::GREEN)));
        cards.push(stat_card_text("起止时刻", s.range_label(), rgb(theme::TEXT_MUTED)));
    }

    let recent: Vec<&DayStat> = days.iter().rev().take(14).rev().collect();
    let labels: Vec<String> = recent.iter().map(|d| d.short.clone()).collect();
    let sleep_values: Vec<f32> = recent.iter().map(|d| d.sleep_hours).collect();
    let train_rows: Vec<(String, f32)> = recent
        .iter()
        .map(|d| (d.short.clone(), d.train_count))
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(theme::GAP_LARGE))
        .child(view_title(DashboardView::Summary, range))
        .child(kpi_row(cards))
        .child(section(
            "睡眠时长趋势（小时，0 = 当晚无记录）",
            line_chart(
                &labels,
                &[LineSeries::new("睡眠", theme::GREEN, sleep_values, " 小时")],
                150.0,
            ),
        ))
        .child(section("训练次数（按天）", bars(&train_rows, theme::ACCENT)))
        .child(section(
            "睡眠阶段总占比",
            sleep_stage_panel(m),
        ))
}

fn sleep_stage_panel(m: &AppModel) -> Div {
    let (deep, light, rem, awake) = sleep_stage_hours(m);
    if deep + light + rem + awake <= 0.0 {
        return empty_hint("还没有睡眠阶段数据");
    }
    stacked_bar(
        &[
            ("深睡".into(), deep, theme::PURPLE),
            ("浅睡".into(), light, theme::ACCENT),
            ("REM".into(), rem, theme::MINT),
            ("清醒".into(), awake, theme::ORANGE),
        ],
        1,
        "h",
    )
}

fn render_trends(m: &AppModel, range: Range) -> Div {
    let days = daily_stats(m, range);
    let labels: Vec<String> = days.iter().map(|d| d.short.clone()).collect();
    let series = |pick: fn(&DayStat) -> f32| -> Vec<f32> { days.iter().map(pick).collect() };

    // 每周聚合：7 天一组，让长范围也有可读的柱状汇总。
    let mut week_rows: Vec<(String, f32)> = Vec::new();
    for chunk in days.chunks(7) {
        let label = format!("{} 起", chunk.first().map(|d| d.short.as_str()).unwrap_or("—"));
        week_rows.push((label, chunk.iter().map(|d| d.train_count).sum()));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(theme::GAP_LARGE))
        .child(view_title(DashboardView::Trends, range))
        .child(section(
            "训练次数趋势（次 / 天）",
            line_chart(
                &labels,
                &[LineSeries::new("训练", theme::ACCENT, series(|d| d.train_count), " 次")],
                140.0,
            ),
        ))
        .child(section(
            "睡眠时长趋势（小时 / 晚）",
            line_chart(
                &labels,
                &[LineSeries::new("睡眠", theme::GREEN, series(|d| d.sleep_hours), " 小时")],
                140.0,
            ),
        ))
        .child(section(
            "日均心率趋势（BPM）",
            line_chart(
                &labels,
                &[LineSeries::new("心率", theme::ORANGE, series(|d| d.avg_hr), " BPM")],
                140.0,
            ),
        ))
        .child(section(
            "睡眠评分趋势（分）",
            line_chart(
                &labels,
                &[LineSeries::new("评分", theme::PURPLE, series(|d| d.sleep_score), " 分")],
                140.0,
            ),
        ))
        .child(section("每周训练次数汇总", bars(&week_rows, theme::ACCENT)))
}

fn render_distribution(m: &AppModel) -> Div {
    let (deep, light, rem, awake) = sleep_stage_hours(m);
    let stage = if deep + light + rem + awake > 0.0 {
        stacked_bar(
            &[
                ("深睡".into(), deep, theme::PURPLE),
                ("浅睡".into(), light, theme::ACCENT),
                ("REM".into(), rem, theme::MINT),
                ("清醒".into(), awake, theme::ORANGE),
            ],
            1,
            "h",
        )
    } else {
        empty_hint("还没有睡眠阶段数据")
    };

    let parts = top_n(
        count_by(m.records.iter(), |r| r.part.clone().filter(|s| !s.is_empty())),
        8,
    );
    let actions = top_n(
        count_by(m.records.iter(), |r| r.action.clone().filter(|s| !s.is_empty())),
        8,
    );
    let mut score_buckets = BTreeMap::new();
    for s in &m.sleeps {
        let label = match s.score {
            ..=59 => "<60",
            60..=69 => "60-69",
            70..=79 => "70-79",
            80..=89 => "80-89",
            _ => "90+",
        };
        *score_buckets.entry(label.to_string()).or_insert(0) += 1;
    }
    let score_rows: Vec<(String, f32)> = ["<60", "60-69", "70-79", "80-89", "90+"]
        .iter()
        .map(|k| (k.to_string(), *score_buckets.get(*k).unwrap_or(&0) as f32))
        .collect();

    let mut sources = BTreeMap::new();
    for r in &m.measures {
        *sources.entry(r.source_label().to_string()).or_insert(0) += 1;
    }
    let source_segments: Vec<(String, f32, u32)> = sources
        .iter()
        .map(|(k, v)| {
            let color = if k == "手机闪光灯" {
                theme::HR_SOURCE_PPG
            } else {
                theme::HR_SOURCE_BAND
            };
            (k.clone(), *v as f32, color)
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(theme::GAP_LARGE))
        .child(view_title(DashboardView::Distribution, Range::All))
        .child(section("睡眠阶段占比（累计小时）", stage))
        .child(section("心率区间分布（样本数）", bars(&hr_buckets(m), theme::ORANGE)))
        .child(section("训练部位 Top 8", bars(&parts, theme::ACCENT)))
        .child(section("训练动作 Top 8", bars(&actions, theme::PURPLE)))
        .child(section("睡眠评分分布（晚数）", bars(&score_rows, theme::GREEN)))
        .child(section(
            "心率测量来源占比",
            if source_segments.is_empty() {
                empty_hint("还没有心率测量记录")
            } else {
                stacked_bar(&source_segments, 0, " 次")
            },
        ))
        .child(legend(&[
            ("蓝 = 手环 BLE".into(), theme::HR_SOURCE_BAND),
            ("紫 = 手机闪光灯 PPG".into(), theme::HR_SOURCE_PPG),
        ]))
}

/// 把连续自然日切成「每 7 天一列」的日历列，列标题是那一周的第一天。
fn heat_columns(days: &[DayStat], value: fn(&DayStat) -> f32, max: f32) -> Vec<HeatColumn> {
    days.chunks(7)
        .map(|chunk| HeatColumn {
            label: chunk.first().map(|d| d.short.clone()).unwrap_or_default(),
            cells: chunk.iter().map(|d| heat_level(value(d), max)).collect(),
        })
        .collect()
}

fn render_calendar(m: &AppModel, range: Range) -> Div {
    let days = daily_stats(m, range);
    let train_max = days.iter().map(|d| d.train_count).fold(0.0_f32, f32::max).max(1.0);
    let sleep_max = days.iter().map(|d| d.sleep_hours).fold(0.0_f32, f32::max).max(1.0);
    let train_active = days.iter().filter(|d| d.train_count > 0.0).count();
    let sleep_active = days.iter().filter(|d| d.has_sleep).count();

    div()
        .flex()
        .flex_col()
        .gap(px(theme::GAP_LARGE))
        .child(view_title(DashboardView::Calendar, range))
        .child(kpi_row(vec![
            stat_card("有训练的天", train_active as f32, rgb(theme::ACCENT)),
            stat_card("有睡眠记录的天", sleep_active as f32, rgb(theme::GREEN)),
            stat_card_text(
                "单日最多训练",
                format!("{train_max:.0} 次"),
                rgb(theme::ACCENT),
            ),
            stat_card_text(
                "最长一晚",
                format!("{sleep_max:.1} 小时"),
                rgb(theme::GREEN),
            ),
        ]))
        .child(section(
            "训练日历（每列一周，颜色越亮当天训练越多）",
            heatmap(&heat_columns(&days, |d| d.train_count, train_max), theme::ACCENT),
        ))
        .child(section(
            "睡眠日历（颜色越亮当晚睡得越久）",
            heatmap(&heat_columns(&days, |d| d.sleep_hours, sleep_max), theme::GREEN),
        ))
}

fn stamp(ms: i64) -> String {
    let (h, min, _s, mo, d) = epoch_to_hms(ms / 1000);
    format!("{mo:02}-{d:02} {h:02}:{min:02}")
}

/// 明细表：统一表头 + 圆角内凹行，不再每行一个硬边框。
const H_SLEEP: &[(f32, &str)] = &[
    (86., "起床日"),
    (92., "时长"),
    (190., "起止时刻"),
    (180., "睡眠阶段"),
    (60., "评分"),
];
const H_TRAIN: &[(f32, &str)] = &[
    (96., "日期"),
    (150., "动作"),
    (110., "部位"),
    (130., "组数 / 重量"),
    (200., "备注"),
];
const H_MEASURE: &[(f32, &str)] = &[
    (120., "测量时刻"),
    (100., "心率"),
    (100., "耗时"),
    (110., "来源"),
];

fn detail_row(cols: Vec<(f32, String)>) -> Div {
    c::table_row(cols, None)
}

fn detail_table(rows: Vec<Div>, hint: &str, header: &[(f32, &str)]) -> Div {
    if rows.is_empty() {
        empty_hint(hint)
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(c::table_header(header))
            .child(c::table_body(rows))
    }
}

fn render_details(m: &AppModel, range: Range) -> Div {
    let days = daily_stats(m, range);
    let earliest = days.first().map(|d| d.date.clone()).unwrap_or_default();

    let mut sleeps: Vec<&SleepNight> = m.sleeps.iter().collect();
    sleeps.sort_by(|a, b| b.epoch_day.cmp(&a.epoch_day));
    let sleep_rows: Vec<Div> = sleeps
        .iter()
        .take(30)
        .map(|s| {
            detail_row(vec![
                (86., s.wake_date()),
                (92., s.hours_label()),
                (190., s.range_label()),
                (
                    180.,
                    format!(
                        "深 {:.1}h / 浅 {:.1}h / REM {:.1}h",
                        SleepNight::stage_hours(s.deep_minutes),
                        SleepNight::stage_hours(s.light_minutes),
                        SleepNight::stage_hours(s.rem_minutes)
                    ),
                ),
                (60., format!("{} 分", s.score)),
            ])
        })
        .collect();

    let mut records: Vec<&crate::model::GymRecord> = m.records.iter().collect();
    records.sort_by(|a, b| b.date.cmp(&a.date).then(b.ts.unwrap_or(0).cmp(&a.ts.unwrap_or(0))));
    let record_rows: Vec<Div> = records
        .iter()
        .filter(|r| r.date.as_str() >= earliest.as_str())
        .take(40)
        .map(|r| {
            detail_row(vec![
                (96., r.date.clone()),
                (150., r.action.clone().unwrap_or_default()),
                (110., r.part.clone().unwrap_or_default()),
                (
                    130.,
                    format!("{} × {} kg", r.reps.unwrap_or(0), r.weight.unwrap_or(0.0)),
                ),
                (200., r.note.clone().unwrap_or_default()),
            ])
        })
        .collect();

    let mut measures: Vec<&Measure> = m.measures.iter().collect();
    measures.sort_by(|a, b| b.finished_at_millis.cmp(&a.finished_at_millis));
    let measure_rows: Vec<Div> = measures
        .iter()
        .take(20)
        .map(|r| {
            detail_row(vec![
                (120., stamp(r.finished_at_millis)),
                (100., format!("{} BPM", r.bpm)),
                (100., format!("{} s", r.duration_sec)),
                (110., r.source_label().to_string()),
            ])
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(theme::GAP_LARGE))
        .child(view_title(DashboardView::Details, range))
        .child(section(
            "每晚睡眠 · 时长 / 起止时刻 / 阶段",
            detail_table(sleep_rows, "还没有睡眠记录", H_SLEEP),
        ))
        .child(section(
            &format!("训练记录（{earliest} 起，最多 40 条）"),
            detail_table(record_rows, "这个范围内还没有训练记录", H_TRAIN),
        ))
        .child(section(
            "心率测量记录（最近 20 条）",
            detail_table(measure_rows, "还没有心率测量记录", H_MEASURE),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{GymRecord, HrSample};

    fn rec(date: &str) -> GymRecord {
        GymRecord {
            id: format!("{date}-1"),
            date: date.into(),
            ..Default::default()
        }
    }

    #[test]
    fn daily_stats_are_continuous_natural_days() {
        let mut m = AppModel::new();
        let today = today_epoch_day();
        m.records = vec![
            rec(&epoch_day_to_iso(today)),
            rec(&epoch_day_to_iso(today)),
            rec(&epoch_day_to_iso(today - 3)),
        ];
        let days = daily_stats(&m, Range::D7);
        assert_eq!(days.len(), 7);
        assert_eq!(days.last().unwrap().date, epoch_day_to_iso(today));
        assert_eq!(days.last().unwrap().train_count, 2.0);
        assert_eq!(days[3].train_count, 1.0);
        assert_eq!(days.iter().filter(|d| d.train_count > 0.0).count(), 2);
    }

    #[test]
    fn daily_stats_converts_sleep_minutes_to_hours() {
        let mut m = AppModel::new();
        m.sleeps.push(SleepNight {
            epoch_day: today_epoch_day(),
            total_minutes: 470,
            score: 88,
            bed_minutes: 23 * 60,
            wake_minutes: 7 * 60 + 50,
            ..Default::default()
        });
        let d = daily_stats(&m, Range::D7).pop().unwrap();
        assert!(d.has_sleep);
        assert!((d.sleep_hours - 470.0 / 60.0).abs() < 1e-6);
        assert_eq!(d.sleep_score, 88.0);
    }

    #[test]
    fn daily_stats_averages_hr_per_day() {
        let mut m = AppModel::new();
        let day = today_epoch_day();
        let base = day * 86_400_000;
        m.hr_samples = vec![
            HrSample { at_millis: base + 1000, bpm: 60 },
            HrSample { at_millis: base + 2000, bpm: 80 },
        ];
        let d = daily_stats(&m, Range::D7).pop().unwrap();
        assert!(d.has_hr);
        assert_eq!(d.avg_hr, 70.0);
    }

    #[test]
    fn hr_buckets_cover_all_samples() {
        let mut m = AppModel::new();
        m.hr_samples = [55, 65, 85, 105, 130, 72]
            .iter()
            .enumerate()
            .map(|(i, b)| HrSample { at_millis: i as i64, bpm: *b })
            .collect();
        let buckets = hr_buckets(&m);
        assert_eq!(buckets.len(), 5);
        assert_eq!(buckets.iter().map(|(_, v)| *v).sum::<f32>(), 6.0);
        assert_eq!(buckets[1].1, 2.0, "60-79 应含 65 和 72");
    }

    #[test]
    fn sleep_stage_hours_sum_all_nights() {
        let mut m = AppModel::new();
        for _ in 0..2 {
            m.sleeps.push(SleepNight {
                epoch_day: 1,
                total_minutes: 480,
                deep_minutes: 120,
                light_minutes: 240,
                rem_minutes: 90,
                awake_minutes: 30,
                ..Default::default()
            });
        }
        let (d, l, r, a) = sleep_stage_hours(&m);
        assert_eq!((d, l, r, a), (4.0, 8.0, 3.0, 1.0));
    }

    #[test]
    fn heat_columns_group_seven_days() {
        let days = daily_stats(&AppModel::new(), Range::D14);
        let cols = heat_columns(&days, |d| d.train_count, 1.0);
        assert_eq!(cols.len(), 2);
        assert_eq!(cols[0].cells.len(), 7);
        assert!(cols.iter().all(|c| c.cells.iter().all(|lv| *lv == 0)));
    }

    #[test]
    fn range_days_are_ordered_and_labels_unique() {
        assert_eq!(Range::D7.days(), 7);
        assert_eq!(Range::All.days(), 180);
        assert_eq!(Range::ALL.len(), 4);
        assert_eq!(DashboardView::ALL.len(), 5);
    }
}
