#![allow(dead_code)]
//! 「深空玻璃」设计系统 — 全局配色与视觉尺度。
//!
//! 设计语言：
//! - **底色近黑、略带蓝紫**（不是纯黑），靠四层表面递进而不是靠粗描边分层；
//! - **薄荷青 + 电光蓝**双主色：青绿是「健康 / 在线」的信号色，蓝是「数据 / 操作」色；
//! - 卡片一律大圆角 + 1px 极细描边，去掉旧版到处可见的硬边框小方块；
//! - 数据系列用低饱和但彼此可区分的色板，避免整屏荧光色。
//!
//! 所有界面颜色都从这里取（统一写 `rgb(theme::XXX)`）。旧常量名保留，
//! 这样 charts.rs / dashboard.rs 里的引用无需改动就能整体换新配色。
//! 色板里部分常量当前未被引用，属于设计系统预留，故整文件允许 dead_code。

// ---- 表面 ----
/// 窗口最底层，最深的墨蓝黑。
pub const ROOT: u32 = 0x090D16;
/// 侧边栏（比窗口底略亮一档）。
pub const SIDEBAR: u32 = 0x0B111D;
/// 顶栏。
pub const TOPBAR: u32 = 0x0C121F;
/// 卡片 / 面板 / 列表容器。
pub const CARD: u32 = 0x131C2B;
/// 悬停 / 选中行。
pub const CARD_HOVER: u32 = 0x1A273A;
/// 内凹容器：输入框、图表轨道、热力图空格。
pub const INPUT: u32 = 0x0E1623;
/// 浮起的第二层表面（分段控件底、徽章底）。
pub const ELEVATED: u32 = 0x182335;
/// 常规描边。
pub const BORDER: u32 = 0x223047;
/// 更弱的分隔线 / 网格线。
pub const STROKE: u32 = 0x1A2537;
/// 图表进度条轨道。
pub const TRACK: u32 = 0x1B2637;

// ---- 文字 ----
/// 主文字。
pub const TEXT: u32 = 0xEDF3FB;
/// 次要文字（标签、说明、时间戳）。
pub const TEXT_MUTED: u32 = 0x98A8BF;
/// 更弱的辅助文字（坐标轴、脚注）。
pub const TEXT_DIM: u32 = 0x62718A;
/// 彩色按钮 / 开关上的文字。
pub const BUTTON_TEXT: u32 = 0xFFFFFF;

// ---- 主色 ----
/// 电光蓝：操作、训练、选中。
pub const ACCENT: u32 = 0x5B8CFF;
/// 深蓝：实心主按钮底色（白字对比度更好）。
pub const ACCENT_DARK: u32 = 0x3A6BE0;
/// 蓝色淡底（选中态）。
pub const ACCENT_SOFT: u32 = 0x1B2C4E;
/// 薄荷青：在线 / 健康 / 强调信号，也是本套设计的识别色。
pub const MINT: u32 = 0x39D6B0;
pub const MINT_DARK: u32 = 0x22A88A;
/// 薄荷淡底。
pub const MINT_SOFT: u32 = 0x12332F;

// ---- 状态 / 数据系列 ----
/// 成功 / 已连接 / 已开启 / 睡眠。
pub const GREEN: u32 = 0x4ADE9B;
pub const GREEN_DARK: u32 = 0x2BA877;
/// 失败 / 停止 / 错误 / 心率。
pub const RED: u32 = 0xFF6E6B;
pub const RED_DARK: u32 = 0xD94F4F;
/// 警告 / 心率趋势。
pub const ORANGE: u32 = 0xF5B455;
/// 评分 / 手机闪光灯 PPG。
pub const PURPLE: u32 = 0xA78BFA;
/// 使用时长 / 屏幕时间。
pub const CYAN: u32 = 0x4CC9F0;
/// 点缀粉。
pub const PINK: u32 = 0xF27BA8;
/// 关闭态开关的中性灰。
pub const SLATE: u32 = 0x36445A;
pub const SLATE_DARK: u32 = 0x2B3749;

/// 心率来源：手环 BLE。
pub const HR_SOURCE_BAND: u32 = 0x5B8CFF;
/// 心率来源：手机闪光灯 PPG。
pub const HR_SOURCE_PPG: u32 = 0xA78BFA;

// ---- 语义别名：页面里按「数据含义」取色，不直接写十六进制 ----
pub const SERIES_TRAIN: u32 = ACCENT;
pub const SERIES_SLEEP: u32 = GREEN;
pub const SERIES_HR: u32 = ORANGE;
pub const SERIES_SCORE: u32 = PURPLE;
pub const SERIES_USAGE: u32 = CYAN;

// ---- 渐变端点 ----
/// 主按钮渐变（深蓝 → 中蓝，保证白字对比度）。
pub const BTN_FROM: u32 = 0x3057D6;
pub const BTN_TO: u32 = 0x3A8FE0;
/// 主按钮 hover 渐变。
pub const BTN_HOVER_FROM: u32 = 0x3B66E8;
pub const BTN_HOVER_TO: u32 = 0x4A9DEB;
/// 概览页 hero 卡片渐变（深蓝 → 墨青）。
pub const HERO_FROM: u32 = 0x152742;
pub const HERO_TO: u32 = 0x0F2A2B;

// ---- 视觉尺度（统一圆角与间距，避免每个页面各写一套）----
pub const R_CARD: f32 = 16.0;
pub const R_CONTROL: f32 = 10.0;
pub const R_PILL: f32 = 999.0;
pub const PAD_CARD: f32 = 20.0;
/// 通用元素内边距，用于避免内容靠近容器边缘
pub const PAD_ELEMENT: f32 = 12.0;
/// 组件间基础间距
pub const GAP_BASE: f32 = 8.0;
/// 中等间距，用于卡片/板块之间的间隔
pub const GAP_MEDIUM: f32 = 16.0;
/// 较大间距，用于主要版块之间的间隔
pub const GAP_LARGE: f32 = 24.0;
/// 边距，用于页面内容与窗口边缘的间隔
pub const PAD_PAGE: f32 = 28.0;
