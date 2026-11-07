//! 深色主题配色：所有界面颜色集中在这里，UI 里统一写 `rgb(theme::XXX)`。
//!
//! 背景分四层（越靠前越亮）：窗口底 → 侧栏 / 顶栏 → 卡片 → 悬停。
//! 强调色与 `assets/app.ico` 的波形渐变（青绿 → 蓝）呼应。

/// 窗口底色，最深的蓝黑。
pub const ROOT: u32 = 0x0E131B;
/// 侧边栏。
pub const SIDEBAR: u32 = 0x121A26;
/// 顶栏。
pub const TOPBAR: u32 = 0x161F2D;
/// 卡片 / 列表行 / 输入框容器。
pub const CARD: u32 = 0x1A2433;
/// 悬停态。
pub const CARD_HOVER: u32 = 0x243347;
/// 输入框底色（比卡片再暗一档，形成内凹感）。
pub const INPUT: u32 = 0x111927;
/// 分隔线 / 卡片描边。
pub const BORDER: u32 = 0x2C3B52;

/// 主文字。
pub const TEXT: u32 = 0xE8EEF8;
/// 次要文字（标签、时间戳）。
pub const TEXT_MUTED: u32 = 0x9AA9BF;
/// 更弱的辅助文字。
pub const TEXT_DIM: u32 = 0x6E7F96;
/// 彩色按钮上的文字，保持纯白以保证对比度。
pub const BUTTON_TEXT: u32 = 0xFFFFFF;

/// 主强调色：蓝（与图标右侧一致）。
pub const ACCENT: u32 = 0x4F8CFF;
pub const ACCENT_DARK: u32 = 0x3D74DC;
/// 成功 / 已连接 / 已开启。
pub const GREEN: u32 = 0x3FB950;
pub const GREEN_DARK: u32 = 0x2E8B40;
/// 失败 / 停止 / 错误。
pub const RED: u32 = 0xF0544F;
pub const RED_DARK: u32 = 0xC93F3B;
/// 警告 / 心率。
pub const ORANGE: u32 = 0xE9A23B;
/// 笔记 / 评分。
pub const PURPLE: u32 = 0xA78BFA;
/// 心率来源：手环 BLE（与手机端 `HeartRateSource.BAND` 对应）。
pub const HR_SOURCE_BAND: u32 = 0x4F8CFF;
/// 心率来源：手机闪光灯 PPG（与手机端 `HeartRateSource.PHONE_PPG` 对应）。
pub const HR_SOURCE_PPG: u32 = 0xA78BFA;
/// 关闭态按钮的中性灰。
pub const SLATE: u32 = 0x475569;
pub const SLATE_DARK: u32 = 0x3A4658;
