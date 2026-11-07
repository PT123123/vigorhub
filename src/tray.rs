//! 系统托盘：在 Windows 通知区显示图标，右键菜单提供「显示/隐藏窗口」「立即同步」「退出」。
//!
//! 关键约束：GPUI 的 [`gpui::AsyncApp`] 内部是 `Rc`/`Weak`，**不实现 `Send`/`Sync`**，不能跨线程持有。
//! 因此托盘菜单事件（在 tray-icon 内部线程触发）只通过 [`async_channel`] 把命令发往主线程，
//! 由主线程的 dispatch 任务（见 `main.rs`）在 GPUI 主循环里安全地操作窗口。

use std::sync::Mutex;

use tray_icon::menu::{Menu, MenuEvent, MenuItemBuilder, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};

/// 托盘菜单命令：托盘线程发出，主线程消费。
#[derive(Clone, Copy)]
pub enum TrayCommand {
    Show,
    Hide,
    Sync,
    Quit,
}

static TRAY_TX: Mutex<Option<async_channel::Sender<TrayCommand>>> = Mutex::new(None);

/// 保存命令发送端（由主线程的 dispatch 任务在启动时调用）。
pub fn set_sender(tx: async_channel::Sender<TrayCommand>) {
    *TRAY_TX.lock().unwrap() = Some(tx);
}

/// 创建托盘图标与菜单，并注册全局菜单事件处理器。
pub fn create_tray() -> anyhow::Result<()> {
    let icon = make_icon()?;
    let mk = |id: &str, text: &str| {
        MenuItemBuilder::new()
            .id(tray_icon::menu::MenuId::new(id))
            .text(text)
            .enabled(true)
            .build()
    };
    let show = mk("show", "显示窗口");
    let hide = mk("hide", "隐藏窗口");
    let sync = mk("sync", "立即同步");
    let quit = mk("quit", "退出");
    let menu = Menu::with_items(&[
        &show,
        &hide,
        &sync,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .expect("构建托盘菜单");

    let tray = TrayIconBuilder::new()
        .with_tooltip("健康运动")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .build()?;

    // 全局菜单事件在 tray 内部线程触发；这里只把命令发往主线程的 dispatch 任务，
    // 避免跨线程直接触碰 GPUI。闭包不捕获任何非 Send 状态，满足 Send + Sync。
    MenuEvent::set_event_handler(Some(|event: MenuEvent| {
        let id: &str = event.id.as_ref();
        let cmd = match id {
            "show" => Some(TrayCommand::Show),
            "hide" => Some(TrayCommand::Hide),
            "sync" => Some(TrayCommand::Sync),
            "quit" => Some(TrayCommand::Quit),
            _ => None,
        };
        if let Some(cmd) = cmd {
            if let Some(tx) = TRAY_TX.lock().unwrap().as_ref() {
                let _ = tx.send(cmd);
            }
        }
    }));

    // TrayIcon 含 Rc，不能放进要求 Sync 的静态变量；应用在运行期一直需要托盘，
    // 直接泄漏它（进程退出时系统会自动回收通知区图标）。
    std::mem::forget(tray);
    Ok(())
}

/// 退出时注销菜单事件处理器（托盘图标已通过 `mem::forget` 泄漏，进程退出系统会自动回收）。
pub fn remove_tray() {
    MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
}

/// 用代码生成一张 32x32 的圆形蓝色图标，避免依赖外部资源文件。
fn make_icon() -> anyhow::Result<Icon> {
    let size: u32 = 32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let cx = (size - 1) as f32 / 2.0;
    let cy = (size - 1) as f32 / 2.0;
    let r = 14.0;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let i = ((y * size + x) * 4) as usize;
            if (dx * dx + dy * dy) <= r * r {
                rgba[i] = 47; // #2f6fed
                rgba[i + 1] = 111;
                rgba[i + 2] = 237;
                rgba[i + 3] = 255;
            } else {
                rgba[i + 3] = 0; // 透明
            }
        }
    }
    Ok(Icon::from_rgba(rgba, size, size)?)
}
