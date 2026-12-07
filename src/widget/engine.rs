//! 引擎：小组件进程的主循环与生命周期。
//!
//! 引擎**不知道任何具体皮肤的内容**，只遍历 [`super::skins::SKINS`] 注册表：
//! 为每项 SkinSpec 建窗（窗口/消息由 [`super::platform`] 管）、在数据变化时
//! 把 [`super::layout::WidgetSnapshot`] 交给皮肤的 draw 函数（绘制由
//! [`super::render`] 执行）、按皮肤 id 持久化位置（[`super::persist`]）。
//!
//! ## 主循环模型（与 Rainmeter 同款）
//! `MsgWaitForMultipleObjectsEx` 空闲阻塞、事件毫秒级唤醒，CPU≈0。前台/最小化
//! 事件钩子只置位（platform 层），真正的 z 带重排在这里做：每次前台变化立刻
//! 把卡片重贴到「紧贴桌面之上、普通窗口之下」；Win+D 过渡期合并补一次
//! 300ms 重贴 + 900ms 过渡收尾（不再高频重贴，避免桌面图标层反复重排的闪烁）。
//! 维护（2 秒一次）：重新锚定宿主（explorer 重启会换新 Progman）、窗口丢失
//! 则重建并一次性贴回桌面之上；正常运行时**不做任何 z 序修补**。
//!
//! ## 数据监视
//! 主程序写盘 → 本进程发现文件变化（mtime + 大小）→ 重绘。
//! `widgets_enabled` 变 false 时进程自退。

use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;

use super::layout::WidgetSnapshot;
use super::persist::{load_pos_store, save_pos};
use super::platform;
use super::render::{Card, Gpu};
use super::skins::{self};

/// 本地当前时间的 UTC 毫秒。
fn local_now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 数据文件戳（mtime 纳秒 + 大小），用来发现主程序落盘。
fn state_stamp() -> Option<(u128, u64)> {
    let meta = std::fs::metadata(crate::store::state_path()).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((mtime, meta.len()))
}

/// 读 state.json → AppModel。只在文件变化时调用（900KB 全量反序列化可接受）。
fn load_model() -> Option<crate::model::AppModel> {
    let text = std::fs::read_to_string(crate::store::state_path()).ok()?;
    serde_json::from_str::<crate::model::AppModel>(&text).ok()
}

/// 为全部皮肤建卡片窗口 + 渲染目标。
fn create_cards(gpu: &Gpu, store: &super::persist::WidgetPosStore) -> Vec<Card> {
    let mut cards: Vec<Card> = Vec::new();
    for (index, spec) in skins::SKINS.iter().enumerate() {
        let pos = store
            .positions
            .get(spec.id)
            .copied()
            .unwrap_or(spec.default_pos);
        // 尺寸/位置按皮肤定义（96dpi 逻辑）；窗口必须用物理像素创建——
        // 按目标点所在显示器的真实 DPI 换算。位置本身已是物理屏幕坐标
        // （v5 持久化语义）。
        let s = platform::scale_at(pos.0, pos.1);
        let (w_log, h_log) = spec.size;
        let (w, h) = ((w_log * s).round() as i32, (h_log * s).round() as i32);
        let Some(hwnd) = platform::create_card_window(index, spec.title, pos, w, h) else {
            eprintln!("engine: card {index} ({}) window create failed", spec.id);
            continue;
        };
        match Card::new(gpu, index, hwnd, w, h) {
            Some(card) => cards.push(card),
            None => eprintln!("engine: card {index} ({}) render target failed", spec.id),
        }
    }
    cards
}

/// 引擎只做调度：皮肤自己决定画什么（`SkinSpec::draw`）。
fn render_all(gpu: &Gpu, cards: &[Card], snapshot: &WidgetSnapshot) {
    for card in cards {
        let spec = &skins::SKINS[card.index()];
        card.present(gpu, |f| (spec.draw)(f, snapshot, spec.size));
    }
}

// ================================================================ 独立进程入口

/// 小组件进程入口：自己的单实例、GPU 设备、窗口与数据监视循环。
pub fn run_standalone() {
    if !platform::acquire_single_instance() {
        return;
    }

    let Some(gpu) = Gpu::new() else {
        eprintln!("widget: GPU init failed");
        return;
    };
    if !platform::register_class() {
        eprintln!("widget: class register failed");
        return;
    }
    platform::install_foreground_watch();
    let Some(anchor0) = platform::find_desktop_anchor() else {
        eprintln!("widget: no desktop anchor (Progman) found");
        return;
    };
    let store = load_pos_store();
    let mut cards: Vec<Card> = create_cards(&gpu, &store);
    if cards.is_empty() {
        eprintln!("widget: no card created");
        return;
    }
    platform::set_ready();
    let mut anchor = anchor0;
    unsafe {
        let h = cards[0].hwnd();
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(h, &mut rc);
        eprintln!(
            "widget: win_dpi={} rect=({},{})-({},{})",
            platform::window_dpi(h),
            rc.left,
            rc.top,
            rc.right,
            rc.bottom
        );
    }

    // 初次数据：读当前 state.json；读不到就渲染空态（主程序还没起过）
    let mut snapshot = load_model()
        .map(|m| WidgetSnapshot::grab(&m))
        .unwrap_or_default();
    render_all(&gpu, &cards, &snapshot);
    for card in &cards {
        platform::show_window(card.hwnd());
    }
    // 立刻贴到桌面之上（否则新窗口会短暂盖住其他窗口）
    platform::place_above_desktop(anchor);

    let mut last_stamp = state_stamp();
    let mut last_today = snapshot.today();
    let mut last_maint = Instant::now();
    // Win+D 过渡期只补一次重贴：MIN/FG 两个事件合并到同一个时间点，
    // 避免原来 16ms 高频 SetWindowPos 造成的图标层重排/组件闪烁。
    let mut deferred_reband_at: Option<Instant> = None;
    let mut shell_transition_until: Option<Instant> = None;

    loop {
        // 泵消息：命中测试 / 拖动 / WM_MOVE / WM_CLOSE / WinEvent 回调都靠它
        platform::pump_messages();
        if platform::quit_requested() {
            break;
        }

        // 有窗口开始最小化（Win+D 的早期信号）：立即重贴一次，
        // 并和前台事件合并安排一次 300ms 后补贴。
        if platform::take_min_event() {
            if let Some(new_anchor) = platform::find_desktop_anchor() {
                anchor = new_anchor;
            }
            platform::place_above_desktop(anchor);
            deferred_reband_at = Some(Instant::now() + Duration::from_millis(300));
            shell_transition_until = Some(Instant::now() + Duration::from_millis(900));
        }

        // 前台变化（切窗 / Win+D / 激活桌面）：与 Rainmeter 同模型——
        // 不做 owner 绑定，而是在这里立刻把卡片重新贴回「紧贴桌面之上、
        // 位于所有普通窗口之下」的 z 带。一次 SetWindowPos，无轮询。
        if platform::take_fg_event() {
            if let Some(new_anchor) = platform::find_desktop_anchor() {
                anchor = new_anchor;
            }
            platform::place_above_desktop(anchor);
            // Win+D 有两个方向：显示桌面（前台变桌面）和恢复窗口（前台变回
            // 普通应用）。两个方向 shell 都可能在我们重贴之后再把卡片抬一次，
            // 所以统一补一次 300ms 重贴，不再用 foreground_is_desktop 过滤。
            deferred_reband_at = Some(Instant::now() + Duration::from_millis(300));
            shell_transition_until = Some(Instant::now() + Duration::from_millis(900));
        }
        if let Some(until) = shell_transition_until {
            if Instant::now() >= until {
                shell_transition_until = None;
                platform::clear_shell_transition();
                // Win+D 还原动画末尾，系统可能再把卡片抬回顶层。
                // 过渡结束时补一次真正的 z 带归位（只此一次，非高频，不会闪）。
                if let Some(new_anchor) = platform::find_desktop_anchor() {
                    anchor = new_anchor;
                }
                platform::place_above_desktop(anchor);
            }
        }
        if let Some(at) = deferred_reband_at {
            if Instant::now() >= at {
                deferred_reband_at = None;
                if let Some(new_anchor) = platform::find_desktop_anchor() {
                    anchor = new_anchor;
                }
                platform::place_above_desktop(anchor);
            }
        }

        // ---- 数据监视：主程序每次落盘（同步/设置变更）这里就会重绘 ----
        if let Some(stamp) = state_stamp() {
            if Some(stamp) != last_stamp {
                last_stamp = Some(stamp);
                if let Some(model) = load_model() {
                    if !model.widgets_enabled {
                        // 用户在设置页/托盘关掉了组件：进程自退（主程序也会杀我们）
                        break;
                    }
                    snapshot = WidgetSnapshot::grab(&model);
                    if !cards.is_empty() {
                        render_all(&gpu, &cards, &snapshot);
                    }
                    last_today = snapshot.today();
                }
            }
        }

        // 拖动位置落盘：按皮肤 id 存，引擎与具体皮肤无关
        let moved = platform::take_moved();
        if !moved.is_empty() && !cards.is_empty() {
            let mut store = load_pos_store();
            let mut parts: Vec<String> = Vec::new();
            for (idx, (x, y)) in moved {
                if let Some(spec) = skins::SKINS.get(idx) {
                    store.positions.insert(spec.id.to_string(), (x, y));
                    parts.push(format!("{}={},{}", spec.id, x, y));
                }
            }
            eprintln!("widget: persist {}", parts.join(" "));
            save_pos(&store);
        } else if !moved.is_empty() {
            // 没有卡片可归属：放回队列，等维护循环重建窗口后再落盘
            platform::return_moved(moved);
        }

        // 跨天：56 格热力按「今天」滚动
        let today = WidgetSnapshot {
            now_millis: local_now_millis(),
            ..Default::default()
        }
        .today();
        if today != last_today {
            last_today = today;
            snapshot.now_millis = local_now_millis();
            if !cards.is_empty() {
                render_all(&gpu, &cards, &snapshot);
            }
        }

        // 维护（2 秒一次）：桌面宿主若换了（explorer 重启）则更新锚点；
        // 卡片窗口若意外丢失（例如被系统销毁）则重建并一次性
        // 贴回桌面之上；Win+D 的 z 序跟随已由前台事件 + 一次性补贴处理，
        // 这里不再做周期性修补。
        if last_maint.elapsed() >= Duration::from_secs(2) {
            last_maint = Instant::now();
            if let Some(new_anchor) = platform::find_desktop_anchor() {
                anchor = new_anchor;
            }
            if platform::card_window_count() != skins::SKINS.len() {
                cards.clear(); // 销毁旧窗口（Drop：DestroyWindow + 释放 DIB/DC）
                let store = load_pos_store();
                let new_cards = create_cards(&gpu, &store);
                if !new_cards.is_empty() {
                    render_all(&gpu, &new_cards, &snapshot);
                    for card in &new_cards {
                        platform::show_window(card.hwnd());
                    }
                    platform::place_above_desktop(anchor);
                }
                cards = new_cards;
            }
        }

        // 拖动中高频泵消息保证跟手；空闲用 MsgWait 阻塞等待——
        // 有消息（含 WinEvent 回调）立即唤醒，超时 200ms 兜底数据监视。
        // 这样前台事件到 z 重排的延迟是毫秒级，且空闲 CPU ≈ 0。
        let timeout = if platform::is_dragging() || deferred_reband_at.is_some() {
            16
        } else {
            200
        };
        platform::wait_message(timeout);
    }
}
