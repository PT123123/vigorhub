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
    /// 桌面小组件显隐开关（`bool` = 是否显示）。
    Widgets(bool),
    Quit,
}

static TRAY_TX: Mutex<Option<async_channel::Sender<TrayCommand>>> = Mutex::new(None);

/// 保存命令发送端（由主线程的 dispatch 任务在启动时调用）。
pub fn set_sender(tx: async_channel::Sender<TrayCommand>) {
    *TRAY_TX.lock().unwrap() = Some(tx);
}

/// 从任意线程请求一个命令（隐藏 IPC 窗口等非托盘来源使用）。
/// 返回是否有接收端（主循环尚未就绪时为 false）。
pub fn request(cmd: TrayCommand) -> bool {
    match TRAY_TX.lock().unwrap().clone() {
        Some(tx) => tx.try_send(cmd).is_ok(),
        None => false,
    }
}

/// 创建托盘图标与菜单，并注册全局菜单事件处理器。
pub fn create_tray() -> anyhow::Result<()> {
    // 深空玻璃界面配暗色托盘菜单：Win32 原生菜单默认跟系统亮色，白菜单突兀。
    // tray-icon 的托盘菜单走裸 TrackPopupMenu（muda 的 MenuTheme 只覆盖窗口菜单），
    // 所以用 Win10 1809+ 的 uxtheme 未公开序号 API 强制本进程菜单暗色；
    // 序号是 Win32 圈多年稳定惯例（ysc3839/win32-darkmode 等），取不到函数就
    // 静默回退系统默认，不影响功能。
    imp::force_dark_menus();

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
    // 桌面小组件开关：文字不反映当前状态（状态在设置页），点击按当前值翻转。
    let widgets = mk("widgets", "桌面组件 显示/隐藏");
    let quit = mk("quit", "退出");
    let menu = Menu::with_items(&[
        &show,
        &hide,
        &sync,
        &widgets,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .expect("构建托盘菜单");

    let tray = TrayIconBuilder::new()
        .with_tooltip("VigorHub")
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
            // 方向由小组件线程自己的状态镜像决定，菜单文字就不必动态刷新了。
            "widgets" => Some(TrayCommand::Widgets(!crate::widget_host::is_enabled())),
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

#[cfg(windows)]
mod imp {
    /// uxtheme 未公开序号：让本进程 Win32 菜单（托盘右键）用暗色主题绘制。
    /// SetPreferredAppMode(ForceDark) + FlushMenuThemes，Win10 1809+ / Win11 均有效。
    pub fn force_dark_menus() {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        type SetPreferredAppMode = unsafe extern "system" fn(mode: i32) -> i32;
        type FlushMenuThemes = unsafe extern "system" fn();
        const FORCE_DARK: i32 = 2; // Default=0 AllowDark=1 ForceDark=2 ForceLight=3

        unsafe {
            let name: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
            let h = GetModuleHandleW(name.as_ptr());
            if h.is_null() {
                return;
            }
            // GetProcAddress 按序号取函数：第二个参数传「低 16 位为序号」的指针值。
            let set_mode: Option<SetPreferredAppMode> =
                std::mem::transmute(GetProcAddress(h, 135usize as *const u8));
            let flush: Option<FlushMenuThemes> =
                std::mem::transmute(GetProcAddress(h, 136usize as *const u8));
            if let Some(set_mode) = set_mode {
                set_mode(FORCE_DARK);
            }
            if let Some(flush) = flush {
                flush();
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn force_dark_menus() {}
}

/// 托盘图标与 exe 图标用同一套图案：深色圆角方块 + 明亮心电波形。
/// 像素由 `src/bin/make_icon.rs` 预先生成为 32x32 原始 RGBA，构建期直接编进二进制，
/// 运行时不依赖外部文件，也不用在 Rust 里把图形再画一遍。
fn make_icon() -> anyhow::Result<Icon> {
    const SIZE: u32 = 32;
    const RGBA: &[u8] = include_bytes!("../assets/tray.rgba");
    debug_assert_eq!(RGBA.len(), (SIZE * SIZE * 4) as usize);
    Ok(Icon::from_rgba(RGBA.to_vec(), SIZE, SIZE)?)
}
