//! 桌面组件**引擎**（`vigorhub-widget.exe` 的独立进程实现）。
//!
//! ## 架构分层（对标 Rainmeter 的「程序 + 皮肤」，2026-12-07 重构）
//! - 本模块 = 引擎：进程/单实例、N 个卡片窗口、GPU 渲染设备、分层呈现、
//!   拖动与点击、按皮肤 id 的位置持久化、桌面层级、DPI、数据监视与生命周期。
//!   引擎**不知道任何具体皮肤的内容**，只遍历 [`crate::widget_skins::SKINS`]。
//! - [`crate::widget_skins`] = 皮肤层：每块卡片的尺寸/默认位置/标题点击区/
//!   绘制函数与视图模型。新增组件 = 写一个 `draw_xxx` + 注册一项 `SkinSpec`，
//!   引擎自动建窗/拖动/持久化。
//! - [`crate::widget_layout`] = 数据层：从 `AppModel` 聚合原始快照。
//!
//! ## 进程分工（2026-06 起）
//! 主程序（vigorhub.exe）只管同步 / 托盘 / 主界面 / 数据落盘（state.json）；
//! 小组件进程只读 `state.json`，拥有自己的 D3D11/D2D 设备、窗口、拖动和位置
//! 持久化，不占主进程的 UI / 事件循环。数据流单向：主程序写盘 →
//! 本进程发现文件变化（mtime + 大小）→ 重绘。`widgets_enabled` 变 false 时
//! 进程自退；主程序退出时经 `widget_host` 回收子进程。
//!
//! ## 渲染形态（Rainmeter OnDesktop 的形态 + GPU 光栅）
//! - **桌面层级（与 Rainmeter 同模型）**：顶层 `WS_EX_LAYERED` 窗口**不做
//!   owner 绑定**（owner 会让卡片随 Progman 的前台切换被联动抬升，表现为
//!   “切回窗口时卡片短暂盖在窗口上”）。层级由 **EVENT_SYSTEM_FOREGROUND**
//!   驱动：每次前台变化立刻把卡片重贴到「紧贴桌面之上、普通窗口之下」的
//!   z 带（几次 `SetWindowPos`）；检测到前台是桌面（Win+D）时，补一次 300ms
//!   重贴 + 一次 900ms 过渡收尾重贴（原来 16ms×~1s 的高频重贴会让半透明卡片
//!   透出桌面图标层的反复重排，肉眼看到组件闪几次）。
//!   重贴会把桌面锚点沉到最底，再把卡片插到「锚点之上紧邻的普通窗口」下面；
//!   旧版只挪锚点不挪卡片，Win+D 连按两次后卡片仍留在最上层。
//!   消息泵用 `MsgWaitForMultipleObjectsEx`：空闲阻塞、事件毫秒级唤醒，CPU≈0。
//!   本机（Win11 26200）实测：`HWND_BOTTOM` 会把顶层窗口沉到壁纸之下；而这类
//!   `TOOLWINDOW|NOACTIVATE` 分层窗口在 Win+D 后依然存活。GPU / 逐像素 alpha /
//!   桌面层级 / Win+D 四个目标只有这个组合能同时满足。
//! - **逐像素 alpha**：`UpdateLayeredWindow` 预乘 BGRA；DWM 只对顶层窗口做
//!   alpha 合成（DComp 子窗口 = 黑角/不透明；分层子窗口跨进程不合成）。
//! - **GPU 光栅化**：D3D11 + D2D 画进纹理 → staging 读回 → DIB → 分层呈现。
//!   文字不走运行时 DirectWrite：用构建期 DirectWrite 按 96dpi 原生预栅格化的
//!   字形图集（`glyph_atlas`）在 DIB 里 1:1 合成，省掉 dwrite.dll + 字体映射的
//!   ~60MB 私有内存开销，同时保留原生字形灰度质量（本机三屏均 96dpi）。
//!   卡片只在数据变化/跨天/拖动停稳时重绘。
//!   注：D2D 普通纹理目标不能显式设 PREMULTIPLIED alpha（E_INVALIDARG），
//!   传 properties=None 时 D2D 仍正确写入预乘 alpha（实测角=0、体=96/255）。
//! - **拖动**：自实现（`SetCapture` + 手动 `SetWindowPos`），整卡可拖、鼠标
//!   事件不漏给桌面图标层（系统 HTCAPTION 会连带触发桌面框选）。
//!   标题小块是点击 → 按窗口标题唤醒主程序窗口（无 IPC 通道）。
//! - **位置持久化**：物理屏幕绝对坐标，v5 起按皮肤 id 存
//!   （`widget_pos.json`：`{"v":5,"positions":{"fragment":[...]}}`；v4 自动迁移）。
//! - **维护**（2 秒一次）：重新锚定宿主（explorer 重启会换新 Progman）、
//!   窗口丢失则重建并一次性贴回桌面之上；正常运行时**不做任何 z 序修补**。
//!
//! 仅 Windows 有效；非 Windows 提供不报错的空实现（同 autostart.rs）。

/// 独立进程入口（`vigorhub-widget.exe` 的 main 调用）。
pub fn run_standalone() {
    imp::run_standalone();
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use serde::{Deserialize, Serialize};

    use windows::core::{Interface, PCWSTR};
    use windows::Win32::Foundation::{
        COLORREF, ERROR_ALREADY_EXISTS, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
    };
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1Image,
        ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
    };
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::IDXGISurface;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ScreenToClient,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
        HBITMAP, HDC, HGDIOBJ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
        GetWindowLongPtrW, GetWindowRect, LoadCursorW, PeekMessageW, RegisterClassW,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow,
        MsgWaitForMultipleObjectsEx, MSG_WAIT_FOR_MULTIPLE_OBJECTS_EX_FLAGS, QS_ALLINPUT,
        CREATESTRUCTW, GWLP_USERDATA, IDC_ARROW, MA_NOACTIVATE, MSG, PM_REMOVE,
        SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_CAPTURECHANGED,
        WM_CLOSE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOVE,
        WM_NCCREATE, WM_NCHITTEST, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    use crate::glyph_atlas::GlyphAtlas;
    use crate::model::AppModel;
    use crate::widget_layout::WidgetSnapshot;
    use crate::widget_skins::{self as ws, DRAG_H};

    const WIDGET_CLASS_NAME: &str = "vigorhub_widget2";

    // ---- 进程内共享状态（单线程消息循环 + 主循环） -------------------------

    /// 小组件进程退出请求（主程序经 WM_CLOSE 置位，主循环看到后退出）。
    static QUIT: AtomicBool = AtomicBool::new(false);

    /// 全部卡片窗口是否已创建完成（创建过程中的 WM_MOVE 不写入持久化）。
    static READY: AtomicBool = AtomicBool::new(false);

    /// 前台窗口变化标记（EVENT_SYSTEM_FOREGROUND：切窗、Win+D、桌面激活）。
    /// 钩子回调只置位；真正的 z 带重排在主循环里做（与 Rainmeter 同模型）。
    static FG_EVENT: AtomicBool = AtomicBool::new(false);

    /// 有窗口开始最小化（EVENT_SYSTEM_MINIMIZESTART）。Win+D 在动画一开始
    /// 就给所有窗口发最小化；这个事件比前台事件早得多，用来提前进入
    /// “过渡期高频重贴”，避免显示桌面动画中途把 Progman 抬到卡片上面。
    static MIN_EVENT: AtomicBool = AtomicBool::new(false);

    /// Win+D / 显示桌面动画期间：系统会把顶层窗口按动画轨迹物理挪动，
    /// 这既造成肉眼闪动，又会通过 WM_MOVE 污染位置持久化。
    /// 这期间拦掉一切外部移动（用户拖动除外），由主循环在动画结束后清零。
    static SHELL_TRANSITION: AtomicBool = AtomicBool::new(false);

    /// 安装前台窗口监听。采用与 Rainmeter 相同的思路：桌面组件不做 owner
    /// 绑定（owner 会让卡片随 Progman 在前台切换时被联动抬升，表现为
    /// “切回窗口时卡片短暂盖在上面”）；改为在每次前台变化时立即把卡片
    /// 重新贴到桌面锚点之上，过程只花一次 SetWindowPos。
    fn install_foreground_watch() {
        use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
            WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
        };
        unsafe extern "system" fn on_shell_event(
            _hook: HWINEVENTHOOK,
            event: u32,
            _hwnd: windows_sys::Win32::Foundation::HWND,
            idobject: i32,
            _idchild: i32,
            _thread: u32,
            _time: u32,
        ) {
            if idobject != 0 {
                return;
            }
            if event == EVENT_SYSTEM_FOREGROUND {
                FG_EVENT.store(true, Ordering::Relaxed);
                SHELL_TRANSITION.store(true, Ordering::Relaxed);
            } else if event == EVENT_SYSTEM_MINIMIZESTART {
                MIN_EVENT.store(true, Ordering::Relaxed);
                SHELL_TRANSITION.store(true, Ordering::Relaxed);
            }
        }
        unsafe {
            // 句柄持有到进程结束即可；out-of-context 回调在主循环泵消息时送达。
            let _fg_hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                std::ptr::null_mut(),
                Some(on_shell_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            // Win+D 的早期信号（所有窗口被要求最小化）。
            let _min_hook = SetWinEventHook(
                EVENT_SYSTEM_MINIMIZESTART,
                EVENT_SYSTEM_MINIMIZEEND,
                std::ptr::null_mut(),
                Some(on_shell_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
        }
    }

    /// 当前前台窗口是不是桌面层（Win+D / 点击桌面后的状态）。
    fn foreground_is_desktop() -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_invalid() {
                return false;
            }
            let mut buf = [0u16; 64];
            let n = GetClassNameW(hwnd, &mut buf);
            if n <= 0 {
                return false;
            }
            let class = String::from_utf16_lossy(&buf[..n as usize]);
            matches!(class.as_str(), "Progman" | "WorkerW" | "SHELLDLL_DefView")
        }
    }

    /// 拖动/移动后待落盘的位置：(皮肤索引, 物理屏幕坐标)。
    /// 引擎不关心具体是哪块皮肤——按 `SKINS[index].id` 写入持久化。
    static MOVED: Mutex<Vec<(usize, (i32, i32))>> = Mutex::new(Vec::new());

    /// 某屏幕坐标所在显示器的真实 DPI 缩放（Per-Monitor-V2）。
    /// 只用物理坐标问系统（MonitorFromPoint + GetDpiForMonitor 的有效 DPI），
    /// 不依赖进程的虚拟化状态，跨混合缩放显示器都准确。
    fn scale_at(x: i32, y: i32) -> f32 {
        use windows::Win32::Foundation::POINT as WPoint;
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MONITOR_DPI_TYPE};
        let pt = WPoint { x, y };
        let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY) };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = unsafe { GetDpiForMonitor(mon, MONITOR_DPI_TYPE(0) /* MDT_EFFECTIVE_DPI */, &mut dx, &mut dy) };
        dx as f32 / 96.0
    }

    /// 卡片窗口所在显示器的缩放（渲染/命中/持久化换算都用它）。
    fn win_scale(hwnd: HWND) -> f32 {
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        let d = unsafe { GetDpiForWindow(hwnd) };
        if d >= 96 {
            d as f32 / 96.0
        } else {
            1.0
        }
    }

    #[derive(Clone, Copy)]
    struct DragState {
        hwnd: HWND,
        start_screen: (i32, i32),
        start_win: (i32, i32),
        moved: bool,
    }
    unsafe impl Send for DragState {}

    static DRAG: Mutex<Option<DragState>> = Mutex::new(None);

    // ================================================================ 位置持久化

    /// 位置存档（**物理屏幕绝对坐标**）。v5 起按皮肤 id 存，引擎不绑定具体皮肤：
    /// ```json
    /// { "v": 5, "positions": { "fragment": [1203, 383], "sleep": [1880, 70] } }
    /// ```
    /// v4 及更早是固定 `fragment`/`sleep` 两个字段，读取时自动迁移。
    #[derive(Serialize, Deserialize, Clone, Default)]
    struct WidgetPosStore {
        #[serde(default)]
        v: u32,
        #[serde(default)]
        positions: std::collections::HashMap<String, (i32, i32)>,
        /// v4 兼容字段（读旧档用；写出时省略）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fragment: Option<(i32, i32)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sleep: Option<(i32, i32)>,
    }

    const POS_VERSION: u32 = 5;

    fn pos_path() -> std::path::PathBuf {
        crate::store::data_dir().join("widget_pos.json")
    }

    /// 位置是否落在某块真实显示器上（系统瞬态可能产生屏外垃圾坐标；
    /// 这种值绝不能进持久化复原路径）。
    fn pos_on_monitor(x: i32, y: i32) -> bool {
        use windows::Win32::Foundation::POINT as WPoint;
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONULL};
        let pt = WPoint { x, y };
        let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONULL) };
        !mon.is_invalid()
    }

    /// 归一化：v4→v5 迁移；补齐缺失皮肤（默认位置）；无效坐标回退默认。
    /// `valid` 可注入，便于单测（真实路径传 [`pos_on_monitor`]）。
    fn normalize_store(
        mut store: WidgetPosStore,
        valid: impl Fn(i32, i32) -> bool,
    ) -> WidgetPosStore {
        // 仅 v4 的遗留字段语义与当前一致（物理屏幕坐标）；v3 及更早不可靠，回退默认。
        if store.v == 4 {
            if let Some(p) = store.fragment.take() {
                store.positions.entry("fragment".to_string()).or_insert(p);
            }
            if let Some(p) = store.sleep.take() {
                store.positions.entry("sleep".to_string()).or_insert(p);
            }
            store.v = POS_VERSION;
        }
        for spec in ws::SKINS {
            let keep = store
                .positions
                .get(spec.id)
                .copied()
                .filter(|&(x, y)| valid(x, y));
            store
                .positions
                .insert(spec.id.to_string(), keep.unwrap_or(spec.default_pos));
        }
        store.fragment = None;
        store.sleep = None;
        store
    }

    fn load_pos_store() -> WidgetPosStore {
        let parsed: WidgetPosStore = std::fs::read_to_string(pos_path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let store = normalize_store(parsed, pos_on_monitor);
        let Ok(json) = serde_json::to_string_pretty(&store) else {
            return store.clone();
        };
        let _ = std::fs::write(pos_path(), json);
        store
    }

    fn save_pos(store: &WidgetPosStore) {
        let Ok(json) = serde_json::to_string_pretty(store) else {
            return;
        };
        let _ = std::fs::write(pos_path(), json);
    }


    // ================================================================ 数据来源（state.json）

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
    fn load_model() -> Option<AppModel> {
        let text = std::fs::read_to_string(crate::store::state_path()).ok()?;
        serde_json::from_str::<AppModel>(&text).ok()
    }

    // ================================================================ GPU 渲染器

    struct Gpu {
        d3d_device: ID3D11Device,
        d3d_ctx: ID3D11DeviceContext,
        d2d_ctx: ID2D1DeviceContext,
        _factory: ID2D1Factory1,
        screen_dc: HDC,
        /// 构建期预栅格化字形图集。运行时不加载 dwrite.dll / 字体文件，
        /// 这是私有内存从 ~106MB 降到 ~30MB 的关键。
        atlas: GlyphAtlas,
    }

    impl Gpu {
        fn new() -> Option<Gpu> {
            unsafe {
                let mut device: Option<ID3D11Device> = None;
                let mut ctx: Option<ID3D11DeviceContext> = None;
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut ctx),
                )
                .ok()?;
                let d3d_device = device?;
                let d3d_ctx = ctx?;
                let dxgi: windows::Win32::Graphics::Dxgi::IDXGIDevice = d3d_device.cast().ok()?;

                let factory: ID2D1Factory1 =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
                let d2d_device = factory.CreateDevice(&dxgi).ok()?;
                let d2d_ctx = d2d_device
                    .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                    .ok()?;
                d2d_ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

                // D2D 上下文按 96 设一次基准；每帧在 Card::present 里按该卡
                // 所在显示器的真实 DPI 重设（混合缩放屏两张卡比例可不相同）。
                d2d_ctx.SetDpi(96.0, 96.0);
                let atlas = GlyphAtlas::load()?;

                Some(Gpu {
                    d3d_device,
                    d3d_ctx,
                    d2d_ctx,
                    _factory: factory,
                    screen_dc: GetDC(None),
                    atlas,
                })
            }
        }
    }

    // ================================================================ 卡片窗口

    struct Card {
        /// 该卡对应的皮肤注册表索引（`SKINS[index]`）。
        index: usize,
        hwnd: HWND,
        w: i32,
        h: i32,
        tex: ID3D11Texture2D,
        staging: ID3D11Texture2D,
        d2d_bitmap: ID2D1Bitmap1,
        dib: HBITMAP,
        mem_dc: HDC,
        old_bmp: HGDIOBJ,
        dib_bits: *mut u8,
    }
    unsafe impl Send for Card {}

    impl Card {
        fn create(gpu: &Gpu, index: usize, screen_pos: (i32, i32)) -> Option<Card> {
            // 尺寸/位置按皮肤定义（96dpi 逻辑）；本进程（manifest 声明 PMv2）
            // 窗口必须用物理像素创建——按目标点所在显示器的真实 DPI 换算。
            // 位置本身已是物理屏幕坐标（v5 持久化语义）。
            let spec = &ws::SKINS[index];
            let s = scale_at(screen_pos.0, screen_pos.1);
            let (w_log, h_log) = spec.size;
            let w = (w_log * s).round() as i32;
            let h = (h_log * s).round() as i32;
            let (px, py) = screen_pos;
            unsafe {
                // 1) 顶层分层窗口（屏幕坐标；Z 序由 place_above_desktop 维护）
                let module_hinstance = windows::Win32::Foundation::HINSTANCE(
                    GetModuleHandleW(None)
                        .map(|m| m.0)
                        .unwrap_or(std::ptr::null_mut()),
                );
                let class_name: Vec<u16> = format!("{WIDGET_CLASS_NAME}\0").encode_utf16().collect();
                // 窗口标题用皮肤名字（调试/悬停提示时可读；类名仍是统一的引擎类）
                let window_title: Vec<u16> =
                    format!("{}\0", spec.title).encode_utf16().collect();
                let hwnd = match CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(window_title.as_ptr()),
                    windows::Win32::UI::WindowsAndMessaging::WS_POPUP,
                    px,
                    py,
                    w,
                    h,
                    None,
                    None,
                    Some(module_hinstance),
                    Some(index as *const core::ffi::c_void),
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        eprintln!("card {index}: window create failed: {e:?}");
                        return None;
                    }
                };

                // 2) 不做 owner 绑定（Rainmeter 的 OnDesktop 也不做）：
                //    owner 关系会随着 Progman 的前台切换把卡片一起抬升，
                //    表现为切回窗口时卡片短暂盖在窗口上。桌面层级改由
                //    主循环里的「前台事件 → 重新贴到桌面锚点之上」维护。

                // 2) GPU 渲染目标纹理（RGBA，D2D 目标）+ 读回 staging
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w as u32,
                    Height: h as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut tex: Option<ID3D11Texture2D> = None;
                if let Err(e) = gpu
                    .d3d_device
                    .CreateTexture2D(&desc, None, Some(&mut tex))
                {
                    eprintln!("card {index}: texture create failed: {e:?}");
                    return None;
                }
                let Some(tex) = tex else {
                    eprintln!("card {index}: texture null");
                    return None;
                };
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    ..desc
                };
                let mut staging: Option<ID3D11Texture2D> = None;
                if let Err(e) = gpu
                    .d3d_device
                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                {
                    eprintln!("card {index}: staging create failed: {e:?}");
                    return None;
                }
                let Some(staging) = staging else {
                    eprintln!("card {index}: staging null");
                    return None;
                };

                let surface: IDXGISurface = match tex.cast() {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("card {index}: surface cast failed: {e:?}");
                        return None;
                    }
                };
                // D2D 普通纹理目标不能显式设 PREMULTIPLIED（E_INVALIDARG），
                // properties=None 时 alpha 仍正确（实测：圆角=0、卡体=96）。
                let d2d_bitmap = match gpu.d2d_ctx.CreateBitmapFromDxgiSurface(&surface, None) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("card {index}: d2d bitmap failed: {e:?}");
                        return None;
                    }
                };

                // 3) 分层窗口呈现用的 DIB（BGRA 预乘）
                let mem_dc = CreateCompatibleDC(Some(gpu.screen_dc));
                let bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h, // top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
                let dib =
                    match CreateDIBSection(Some(mem_dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
                        Ok(d) => d,
                        Err(e) => {
                            eprintln!("card {index}: DIB create failed: {e:?}");
                            return None;
                        }
                    };
                if bits.is_null() {
                    eprintln!("card {index}: DIB bits null");
                    return None;
                }
                let old_bmp = SelectObject(mem_dc, HGDIOBJ(dib.0));

                Some(Card {
                    index,
                    hwnd,
                    w,
                    h,
                    tex,
                    staging,
                    d2d_bitmap,
                    dib,
                    mem_dc,
                    old_bmp,
                    dib_bits: bits as *mut u8,
                })
            }
        }

        fn show(&self) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }

        /// 渲染一帧：D2D 画到 GPU 纹理 → 拷 staging 读回 → 写入 DIB →
        /// UpdateLayeredWindow 呈现（预乘 alpha）。
        fn present(&self, gpu: &Gpu, draw: impl FnOnce(&FrameD2D)) {
            unsafe {
                // 绘制坐标按「96dpi 逻辑」设计；按本卡窗口的真实 DPI 映射到
                // 物理像素（同一 D2D 上下文服务两张卡，各自可能不同缩放）。
                let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(self.hwnd).max(96) as f32;
                gpu.d2d_ctx.SetDpi(dpi, dpi);
                let Ok(img) = self.d2d_bitmap.cast::<ID2D1Image>() else {
                    return;
                };
                gpu.d2d_ctx.SetTarget(Some(&img));
                gpu.d2d_ctx.BeginDraw();
                gpu.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
                // 文字先入队：D2D 只画背景/条形等图形，字形在 DIB 里用预栅格化
                // 图集合成（见下方 blit），全程不碰 DirectWrite。
                let texts = RefCell::new(Vec::new());
                let frame = FrameD2D {
                    ctx: &gpu.d2d_ctx,
                    texts: &texts,
                };
                draw(&frame);
                let _ = gpu.d2d_ctx.EndDraw(None, None);
                gpu.d2d_ctx.SetTarget(None);

                // 读回：纹理 → staging → CPU
                gpu.d3d_ctx.CopyResource(&self.staging, &self.tex);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                if gpu
                    .d3d_ctx
                    .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .is_ok()
                {
                    self.copy_rows(mapped.pData, mapped.RowPitch as usize);
                    gpu.d3d_ctx.Unmap(&self.staging, 0);
                }

                // CPU 字形合成：按本卡 DPI 把 96dpi 逻辑坐标换算成物理像素，
                // source-over 混合进预乘 BGRA 的 DIB（UpdateLayeredWindow 直接读它）。
                let pixels = std::slice::from_raw_parts_mut(
                    self.dib_bits,
                    self.w as usize * self.h as usize * 4,
                );
                let scale = dpi / 96.0;
                for t in texts.into_inner() {
                    gpu.atlas.blit(
                        pixels,
                        self.w as usize,
                        self.h as usize,
                        t.x,
                        t.y,
                        &t.s,
                        t.size,
                        t.bold,
                        t.rgba,
                        scale,
                    );
                }

                // 分层窗口呈现（位置已由创建/拖动管理）
                let size = SIZE {
                    cx: self.w,
                    cy: self.h,
                };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: 0, // AC_SRC_OVER
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: 1, // AC_SRC_ALPHA
                };
                if let Err(e) = UpdateLayeredWindow(
                    self.hwnd,
                    Some(gpu.screen_dc),
                    None,
                    Some(&size),
                    Some(self.mem_dc),
                    Some(&src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                ) {
                    eprintln!("card present: UpdateLayeredWindow failed: {e:?}");
                }
            }
        }

        /// 把 staging 平面拷进 DIB。GPU 纹理是 RGBA，分层 DIB 要 BGRA：换 R/B。
        unsafe fn copy_rows(&self, data: *mut core::ffi::c_void, pitch: usize) {
            if data.is_null() {
                return;
            }
            let src = data as *const u8;
            let dst = self.dib_bits;
            for y in 0..self.h as usize {
                for x in 0..self.w as usize {
                    let si = y * pitch + x * 4;
                    let di = y * (self.w as usize) * 4 + x * 4;
                    unsafe {
                        *dst.add(di) = *src.add(si + 2); // B
                        *dst.add(di + 1) = *src.add(si + 1); // G
                        *dst.add(di + 2) = *src.add(si); // R
                        *dst.add(di + 3) = *src.add(si + 3); // A
                    }
                }
            }
        }
    }

    impl Drop for Card {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.mem_dc, self.old_bmp);
                let _ = DeleteObject(HGDIOBJ(self.dib.0));
                let _ = DeleteDC(self.mem_dc);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }

    /// 一帧内延后合成的文字。D2D 只画背景几何，字形在 DIB 里用图集贴。
    pub(crate) struct QueuedText {
        pub x: f32,
        pub y: f32,
        pub s: String,
        pub size: f32,
        pub bold: bool,
        pub rgba: [u8; 4],
    }

    /// D2D 绘制辅助（借用共享设备上下文）。
    pub(crate) struct FrameD2D<'a> {
        ctx: &'a ID2D1DeviceContext,
        texts: &'a RefCell<Vec<QueuedText>>,
    }

    impl FrameD2D<'_> {
        pub(crate) fn brush(&self, rgba: [u8; 4]) -> Option<ID2D1SolidColorBrush> {
            unsafe {
                self.ctx
                    .CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: rgba[0] as f32 / 255.0,
                            g: rgba[1] as f32 / 255.0,
                            b: rgba[2] as f32 / 255.0,
                            a: rgba[3] as f32 / 255.0,
                        },
                        None,
                    )
                    .ok()
            }
        }

        pub(crate) fn fill_rounded(&self, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4]) {
            let Some(brush) = self.brush(rgba) else {
                return;
            };
            unsafe {
                self.ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x,
                            top: y,
                            right: x + w,
                            bottom: y + h,
                        },
                        radiusX: r,
                        radiusY: r,
                    },
                    &brush,
                );
            }
        }

        pub(crate) fn stroke_rounded(&self, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4], width: f32) {
            let Some(brush) = self.brush(rgba) else {
                return;
            };
            unsafe {
                self.ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x,
                            top: y,
                            right: x + w,
                            bottom: y + h,
                        },
                        radiusX: r,
                        radiusY: r,
                    },
                    &brush,
                    width,
                    None,
                );
            }
        }

        pub(crate) fn text(&self, x: f32, y: f32, s: &str, size: f32, bold: bool, rgba: [u8; 4]) {
            self.texts.borrow_mut().push(QueuedText {
                x,
                y,
                s: s.to_string(),
                size,
                bold,
                rgba,
            });
        }
    }

    // ================================================================ WndProc

    unsafe extern "system" fn widget_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = lparam.0 as *const CREATESTRUCTW;
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                unsafe { (*cs).lpCreateParams } as isize,
            );
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let idx = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        match msg {
            WM_NCHITTEST => {
                if idx < 0 {
                    return LRESULT(-1); // HTTRANSPARENT
                }
                let idx = idx as usize;
                let Some(spec) = ws::SKINS.get(idx) else {
                    return LRESULT(-1);
                };
                // lParam = 屏幕坐标；转客户区（物理像素）
                let mut pt = POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                let _ = ScreenToClient(hwnd, &mut pt);
                // 几何由皮肤定义 + 本窗 DPI 推出（物理像素），引擎不再维护索引表
                let s = win_scale(hwnd);
                let (wf, hf) = (spec.size.0 * s, spec.size.1 * s);
                let r = 12.0 * s;
                let x = pt.x as f32;
                let y = pt.y as f32;
                let inside = if x < r && y < r {
                    (x - r).powi(2) + (y - r).powi(2) <= r * r
                } else if x > wf - r && y < r {
                    (x - (wf - r)).powi(2) + (y - r).powi(2) <= r * r
                } else if x < r && y > hf - r {
                    (x - r).powi(2) + (y - (hf - r)).powi(2) <= r * r
                } else if x > wf - r && y > hf - r {
                    (x - (wf - r)).powi(2) + (y - (hf - r)).powi(2) <= r * r
                } else {
                    x >= 0.0 && y >= 0.0 && x < wf && y < hf
                };
                if inside {
                    LRESULT(1) // HTCLIENT
                } else {
                    LRESULT(-1) // HTTRANSPARENT
                }
            }
            WM_LBUTTONDOWN => {
                if idx >= 0 {
                    // WM_MOUSE 消息的 lParam 是**客户区坐标**：ClientToScreen
                    // 换算成按下时刻的屏幕坐标（拖动位移的基准点）。
                    let mut pt = POINT {
                        x: (lparam.0 & 0xFFFF) as i16 as i32,
                        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                    };
                    let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt);
                    let mut wr = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut wr);
                    *DRAG.lock().unwrap() = Some(DragState {
                        hwnd,
                        start_screen: (pt.x, pt.y),
                        start_win: (wr.left, wr.top),
                        moved: false,
                    });
                    let _ = SetCapture(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                // 手动拖动：按住时随鼠标移动窗口（鼠标事件绝不漏给桌面图标层）。
                //
                // 注意：SetWindowPos 会**同步重入 wndproc**（WM_WINDOWPOSCHANGING
                // 分支也要拿 DRAG 锁）——绝不能在持有 DRAG 锁时移动窗口，否则
                // 同线程重入非重入 Mutex 直接死锁（实测：拖一下就整个线程冻死）。
                // 做法：拷出状态 → 放锁 → 移动 → 再短暂加锁回写。
                let drag_now = *DRAG.lock().unwrap(); // Copy；锁在本句末释放
                if let Some(mut drag) = drag_now {
                    if drag.hwnd == hwnd && (wparam.0 & 0x0001) != 0 {
                        let mut pt = POINT {
                            x: (lparam.0 & 0xFFFF) as i16 as i32,
                            y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                        };
                        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt);
                        let (dx, dy) = (pt.x - drag.start_screen.0, pt.y - drag.start_screen.1);
                        if dx.abs() > 3 || dy.abs() > 3 {
                            drag.moved = true;
                        }
                        if drag.moved {
                            let _ = SetWindowPos(
                                hwnd,
                                None,
                                drag.start_win.0 + dx,
                                drag.start_win.1 + dy,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                            );
                        }
                        *DRAG.lock().unwrap() = Some(drag);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let drag = DRAG.lock().unwrap().take();
                if let Some(drag) = drag {
                    if drag.hwnd == hwnd {
                        let _ = ReleaseCapture();
                        // 以拖动结束时的真实窗口矩形为准写入位置缓存（逻辑坐标）。
                        // WM_MOVE 序列在系统动画/中间态下可能留下临时坐标，
                        // 主动查询 GetWindowRect 是最可靠的兜底（测试实测踩过）。
                        if drag.moved && idx >= 0 {
                            let mut fr = RECT::default();
                            let _ = GetWindowRect(hwnd, &mut fr);
                            let mut q = MOVED.lock().unwrap();
                            q.retain(|(i, _)| *i != idx as usize);
                            q.push((idx as usize, (fr.left, fr.top)));
                        }
                        if !drag.moved && idx >= 0 {
                            // 没有拖动 = 点击：标题区域唤醒主窗口（物理像素换算）
                            let mut p = POINT::default();
                            let _ = GetCursorPos(&mut p);
                            let _ = ScreenToClient(hwnd, &mut p);
                            let s = win_scale(hwnd);
                            let title_w = ws::SKINS
                                .get(idx as usize)
                                .map(|sp| sp.title_click_w)
                                .unwrap_or(0.0)
                                * s;
                            if p.y >= 0
                                && (p.y as f32) < DRAG_H * s
                                && p.x >= 0
                                && (p.x as f32) <= title_w
                            {
                                show_main_window();
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                let _ = DRAG.lock().unwrap().take();
                LRESULT(0)
            }
            // 主程序请求退出（widget_host::kill_strays 发 WM_CLOSE）
            WM_CLOSE => {
                QUIT.store(true, Ordering::Relaxed);
                LRESULT(0)
            }
            // 「显示桌面 / Win+D」会向窗口发最小化命令：拒绝，位置就不会被动。
            windows::Win32::UI::WindowsAndMessaging::WM_SYSCOMMAND
                if (wparam.0 & 0xFFF0) == 0xF020 => // SC_MINIMIZE
            {
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            // 拦截非用户驱动的外部移动：① Win+D / 桌面动画期间一律拦
            // （否则卡片会被动画轨迹物理挪走并闪动）；② 平时只拦会被挪出
            // 所有显示器的位置（实测动画会把窗口塞进显示器间隙）。
            windows::Win32::UI::WindowsAndMessaging::WM_WINDOWPOSCHANGING => {
                let wp = lparam.0 as *mut windows::Win32::UI::WindowsAndMessaging::WINDOWPOS;
                if !wp.is_null()
                    && READY.load(Ordering::Relaxed)
                    && DRAG.lock().unwrap().map(|d| d.hwnd) != Some(hwnd)
                    && (unsafe { (*wp).flags }
                        & windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE)
                        .0
                        == 0 // SWP_NOMOVE 未置位 = 要挪
                {
                    let mut block = SHELL_TRANSITION.load(Ordering::Relaxed);
                    let (nx, ny) = unsafe { ((*wp).x, (*wp).y) };
                    if !block {
                        let mut cur = RECT::default();
                        let _ = GetWindowRect(hwnd, &mut cur);
                        let (cw, ch) = (cur.right - cur.left, cur.bottom - cur.top);
                        let rc = RECT {
                            left: nx,
                            top: ny,
                            right: nx + cw,
                            bottom: ny + ch,
                        };
                        let mon = unsafe {
                            windows::Win32::Graphics::Gdi::MonitorFromRect(
                                &rc,
                                windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONULL,
                            )
                        };
                        block = mon.is_invalid();
                    }
                    if block {
                        eprintln!("widget: blocked external move to ({nx},{ny})");
                        unsafe {
                            (*wp).flags = (*wp).flags
                                | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE;
                        }
                    }
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_MOVE => {
                // 只有用户拖动才记录位置。系统动画/Win+D 也会发 WM_MOVE，
                // 若不过滤会把动画中间坐标写进 widget_pos.json（实测踩过）。
                // 拖动结束时的最终位置由 WM_LBUTTONUP 统一写入。
                if idx >= 0
                    && READY.load(Ordering::Relaxed)
                    && DRAG.lock().unwrap().map(|d| d.hwnd) == Some(hwnd)
                {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let mut q = MOVED.lock().unwrap();
                    q.retain(|(i, _)| *i != idx as usize);
                    q.push((idx as usize, (x, y)));
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn register_widget_class() -> bool {
        unsafe {
            let class_name: Vec<u16> = format!("{WIDGET_CLASS_NAME}\0").encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(widget_wndproc),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hInstance: windows::Win32::Foundation::HINSTANCE(
                    GetModuleHandleW(None)
                        .map(|m| m.0)
                        .unwrap_or(std::ptr::null_mut()),
                ),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&wc) != 0
        }
    }

    // ================================================================ 卡片集合与渲染

    fn create_cards(gpu: &Gpu, store: &WidgetPosStore) -> Vec<Card> {
        let mut cards: Vec<Card> = Vec::new();
        for (index, spec) in ws::SKINS.iter().enumerate() {
            let pos = store
                .positions
                .get(spec.id)
                .copied()
                .unwrap_or(spec.default_pos);
            if let Some(card) = Card::create(gpu, index, pos) {
                cards.push(card);
            } else {
                eprintln!("widget: card {index} ({}) create failed", spec.id);
            }
        }
        cards
    }

    /// 引擎只做调度：皮肤自己决定画什么（`SkinSpec::draw`）。
    fn render_all(gpu: &Gpu, cards: &[Card], snapshot: &WidgetSnapshot) {
        for card in cards {
            let spec = &ws::SKINS[card.index];
            card.present(gpu, |f| (spec.draw)(f, snapshot, spec.size));
        }
    }

    // ================================================================ 桌面锚点

    /// 桌面层 Z 锚点：找 Progman（有 SHELLDLL_DefView 子窗口的顶层窗口）。
    /// 卡片是顶层分层窗口，只需要把 Progman 排到卡片后面来获得
    /// 「紧贴桌面之上、被普通窗口覆盖」的层级。
    fn find_desktop_anchor() -> Option<isize> {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, FindWindowExW, FindWindowW};

        fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        }

        unsafe {
            let mut shell_layer: HWND = std::ptr::null_mut();
            unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> i32 {
                let out = unsafe { &mut *(lparam as *mut HWND) };
                let name = "SHELLDLL_DefView\0".encode_utf16().collect::<Vec<u16>>();
                let dv = FindWindowExW(hwnd, std::ptr::null_mut(), name.as_ptr(), std::ptr::null());
                if !dv.is_null() {
                    *out = hwnd;
                    return 0;
                }
                1
            }
            EnumWindows(Some(collect), &mut shell_layer as *mut HWND as isize);
            let progman = if shell_layer.is_null() {
                let name = wide("Progman");
                FindWindowW(name.as_ptr(), std::ptr::null())
            } else {
                shell_layer
            };
            if progman.is_null() {
                return None;
            }
            Some(progman as isize)
        }
    }

    fn find_card_hwnds() -> Vec<isize> {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::System::Threading::GetCurrentProcessId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowThreadProcessId,
        };
        let mut out: Vec<isize> = Vec::new();
        unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> i32 {
            let out = unsafe { &mut *(lparam as *mut Vec<isize>) };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid != 0 && pid == unsafe { GetCurrentProcessId() } {
                let mut buf = [0u16; 32];
                let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
                if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == WIDGET_CLASS_NAME {
                    out.push(hwnd as isize);
                }
            }
            1
        }
        unsafe {
            EnumWindows(Some(collect), &mut out as *mut Vec<isize> as isize);
        }
        out
    }

    /// 把卡片放到「桌面正上方」：先确保桌面锚点是顶层窗口里最底的那个，
    /// 再把每张卡片插到「锚点之上紧邻的普通窗口」下面。
    ///
    /// 旧实现只做 `SetWindowPos(host, card)`（把锚点挪到卡片下面），
    /// 隐含假设卡片本来就在普通窗口之下。Win+D 连按两次时，系统还原窗口
    /// 会把无 owner、又拒绝最小化的卡片留在最上层；此时只挪锚点完全不改变
    /// 卡片相对普通窗口的 z 序，表现为组件盖在恢复后的最大化窗口上。
    fn place_above_desktop(host: isize) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindow, SetWindowPos, GW_HWNDNEXT, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE,
        };
        if host == 0 {
            return;
        }
        let host = host as HWND;
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        unsafe {
            // 锚点必须处在顶层窗口最底部。Win+D 还原时系统可能临时抬升它，
            // 若不先沉底，GetWindow(host, GW_HWNDNEXT) 拿到的就不是
            // 「最底层的普通窗口」，卡片仍会落在别的窗口上面。
            SetWindowPos(host, HWND_BOTTOM, 0, 0, 0, 0, flags);
            // 锚点之上紧邻的窗口 = z 序最底层的普通窗口。
            // insertAfter = 它 ⇒ 卡片被排到它之下：紧贴桌面之上、被窗口覆盖。
            // 本机顶层卡片用 HWND_BOTTOM 会沉到壁纸之下（不可见），
            // 所以只能借锚点定位。
            let first_normal = GetWindow(host, GW_HWNDNEXT);
            for h in find_card_hwnds() {
                let h = h as HWND;
                if !first_normal.is_null() && first_normal != h {
                    SetWindowPos(h, first_normal, 0, 0, 0, 0, flags);
                }
                // 锚点再排到卡片之下（双保险，保证桌面层始终在最底）。
                SetWindowPos(host, h, 0, 0, 0, 0, flags);
            }
        }
    }

    fn local_now_millis() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    /// 点标题时唤醒主程序的 VigorHub 窗口（跨进程，不需要任何 IPC 通道：
    /// 按窗口标题找到 GPUI 主窗，还原并置前）。
    fn show_main_window() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowW, SetForegroundWindow, ShowWindowAsync, SW_RESTORE,
        };
        unsafe {
            let mut title: Vec<u16> = crate::WINDOW_TITLE.encode_utf16().collect();
            title.push(0);
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            } else {
                // 主程序可能处于「托盘后台」模式（没有窗口）：走 IPC 请求建窗。
                let _ = crate::ipc_host::request_show();
            }
        }
    }

    // ================================================================ 独立进程入口

    /// 小组件进程入口：自己的单实例、GPU 设备、窗口与数据监视循环。
    pub fn run_standalone() {
        // ---- 单实例：命名互斥体（进程退出自动释放，崩溃不会挡下次启动）----
        unsafe {
            let name: Vec<u16> = "Local\\vigorhub_widget_singleton"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            match CreateMutexW(None, false, PCWSTR(name.as_ptr())) {
                Ok(h) => {
                    if windows::Win32::Foundation::GetLastError() == ERROR_ALREADY_EXISTS {
                        let _ = windows::Win32::Foundation::CloseHandle(h);
                        return;
                    }
                    // 句柄故意泄漏到进程结束：持有它 = 本实例存活
                }
                Err(_) => return,
            }
        }


        let Some(gpu) = Gpu::new() else {
            eprintln!("widget: GPU init failed");
            return;
        };
        if !register_widget_class() {
            eprintln!("widget: class register failed");
            return;
        }
        install_foreground_watch();
        let Some(anchor0) = find_desktop_anchor() else {
            eprintln!("widget: no desktop anchor (Progman) found");
            return;
        };
        let store = load_pos_store();
        let mut cards: Vec<Card> = create_cards(&gpu, &store);
        if cards.is_empty() {
            eprintln!("widget: no card created");
            return;
        }
        READY.store(true, Ordering::Relaxed);
        let mut anchor = anchor0;
        unsafe {
            let h = cards[0].hwnd;
            let mut rc = RECT::default();
            let _ = GetWindowRect(h, &mut rc);
            eprintln!(
                "widget: win_dpi={} rect=({},{})-({},{})",
                windows::Win32::UI::HiDpi::GetDpiForWindow(h),
                rc.left, rc.top, rc.right, rc.bottom
            );
        }

        // 初次数据：读当前 state.json；读不到就渲染空态（主程序还没起过）
        let mut snapshot = load_model()
            .map(|m| WidgetSnapshot::grab(&m))
            .unwrap_or_default();
        render_all(&gpu, &cards, &snapshot);
        for card in &cards {
            card.show();
        }
        // 立刻贴到桌面之上（否则新窗口会短暂盖住其他窗口）
        place_above_desktop(anchor);

        let mut last_stamp = state_stamp();
        let mut last_today = snapshot.today();
        let mut last_maint = Instant::now();
        let mut pos_dirty_at: Option<Instant> = None;
        // Win+D 过渡期只补一次重贴：MIN/FG 两个事件合并到同一个时间点，
        // 避免原来 16ms 高频 SetWindowPos 造成的图标层重排/组件闪烁。
        let mut deferred_reband_at: Option<Instant> = None;
        let mut shell_transition_until: Option<Instant> = None;

        loop {
            // 泵消息：命中测试 / 拖动 / WM_MOVE / WM_CLOSE / WinEvent 回调都靠它
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if QUIT.load(Ordering::Relaxed) {
                break;
            }

            // 有窗口开始最小化（Win+D 的早期信号）：立即重贴一次，
            // 并和前台事件合并安排一次 300ms 后补贴。
            if MIN_EVENT.swap(false, Ordering::Relaxed) {
                if let Some(new_anchor) = find_desktop_anchor() {
                    anchor = new_anchor;
                }
                place_above_desktop(anchor);
                deferred_reband_at = Some(Instant::now() + Duration::from_millis(300));
                shell_transition_until = Some(Instant::now() + Duration::from_millis(900));
            }

            // 前台变化（切窗 / Win+D / 激活桌面）：与 Rainmeter 同模型——
            // 不做 owner 绑定，而是在这里立刻把卡片重新贴回「紧贴桌面之上、
            // 位于所有普通窗口之下」的 z 带。一次 SetWindowPos，无轮询。
            if FG_EVENT.swap(false, Ordering::Relaxed) {
                if let Some(new_anchor) = find_desktop_anchor() {
                    anchor = new_anchor;
                }
                place_above_desktop(anchor);
                // 桌面动画期间 shell 可能再把桌面层抬一次；只补一次即可。
                // 切到普通应用不补（卡片本就在应用之下）。
                if foreground_is_desktop() {
                    deferred_reband_at = Some(Instant::now() + Duration::from_millis(300));
                }
                shell_transition_until = Some(Instant::now() + Duration::from_millis(900));
            }
            if let Some(until) = shell_transition_until {
                if Instant::now() >= until {
                    shell_transition_until = None;
                    SHELL_TRANSITION.store(false, Ordering::Relaxed);
                    // Win+D 还原动画末尾，系统可能再把卡片抬回顶层。
                    // 过渡结束时补一次真正的 z 带归位（只此一次，非高频，不会闪）。
                    if let Some(new_anchor) = find_desktop_anchor() {
                        anchor = new_anchor;
                    }
                    place_above_desktop(anchor);
                }
            }
            if let Some(at) = deferred_reband_at {
                if Instant::now() >= at {
                    deferred_reband_at = None;
                    if let Some(new_anchor) = find_desktop_anchor() {
                        anchor = new_anchor;
                    }
                    place_above_desktop(anchor);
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

            // 拖动位置落盘（停稳 700ms 后写一次）：按皮肤 id 存，引擎与具体皮肤无关
            let dirty = !MOVED.lock().unwrap().is_empty();
            if dirty && !cards.is_empty() {
                match pos_dirty_at {
                    Some(t) if t.elapsed() < Duration::from_millis(700) => {}
                    _ => {
                        let mut store = load_pos_store();
                        let pending: Vec<(usize, (i32, i32))> =
                            MOVED.lock().unwrap().drain(..).collect();
                        let mut parts: Vec<String> = Vec::new();
                        for (idx, (x, y)) in pending {
                            if let Some(spec) = ws::SKINS.get(idx) {
                                store.positions.insert(spec.id.to_string(), (x, y));
                                parts.push(format!("{}={},{}", spec.id, x, y));
                            }
                        }
                        eprintln!("widget: persist {}", parts.join(" "));
                        save_pos(&store);
                        pos_dirty_at = None;
                    }
                }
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
                if let Some(new_anchor) = find_desktop_anchor() {
                    anchor = new_anchor;
                }
                if find_card_hwnds().len() != ws::SKINS.len() {
                    cards.clear(); // 销毁旧窗口（Drop：DestroyWindow + 释放 DIB/DC）
                    let store = load_pos_store();
                    let new_cards = create_cards(&gpu, &store);
                    if !new_cards.is_empty() {
                        render_all(&gpu, &new_cards, &snapshot);
                        for card in &new_cards {
                            card.show();
                        }
                        place_above_desktop(anchor);
                    }
                    cards = new_cards;
                }
            }

            // 拖动中高频泵消息保证跟手；空闲用 MsgWait 阻塞等待——
            // 有消息（含 WinEvent 回调）立即唤醒，超时 200ms 兜底数据监视。
            // 这样前台事件到 z 重排的延迟是毫秒级，且空闲 CPU ≈ 0。
            let dragging = DRAG.lock().unwrap().is_some();
            let timeout = if dragging {
                16
            } else if deferred_reband_at.is_some() {
                16
            } else {
                200
            };
            unsafe {
                let _ = MsgWaitForMultipleObjectsEx(
                    None,
                    timeout,
                    QS_ALLINPUT,
                    MSG_WAIT_FOR_MULTIPLE_OBJECTS_EX_FLAGS(0),
                );
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn store_from(json: &str) -> WidgetPosStore {
            serde_json::from_str(json).unwrap()
        }

        fn default_of(id: &str) -> (i32, i32) {
            crate::widget_skins::SKINS
                .iter()
                .find(|s| s.id == id)
                .map(|s| s.default_pos)
                .unwrap()
        }

        #[test]
        fn v4_archive_migrates_to_id_map() {
            let s = store_from(r#"{"v":4,"fragment":[1203,383],"sleep":[1880,70]}"#);
            let n = normalize_store(s, |_, _| true);
            assert_eq!(n.v, 5);
            assert_eq!(n.positions.get("fragment"), Some(&(1203, 383)));
            assert_eq!(n.positions.get("sleep"), Some(&(1880, 70)));
            // 兼容字段用完即弃，不会回写
            assert!(n.fragment.is_none() && n.sleep.is_none());
        }

        #[test]
        fn v3_archive_is_not_migrated() {
            // v3 的坐标语义与 v4/v5 不同（曾出现混合 DPI 垃圾值），不可信 → 默认
            let s = store_from(r#"{"v":3,"fragment":[-1800,1300],"sleep":[10,20]}"#);
            let n = normalize_store(s, |_, _| true);
            assert_eq!(n.positions.get("fragment"), Some(&default_of("fragment")));
            assert_eq!(n.positions.get("sleep"), Some(&default_of("sleep")));
        }

        #[test]
        fn missing_positions_fall_back_to_skin_defaults() {
            let s = store_from(r#"{"v":5,"positions":{"fragment":[10,10]}}"#);
            let n = normalize_store(s, |_, _| true);
            assert_eq!(n.positions.get("fragment"), Some(&(10, 10)));
            for spec in crate::widget_skins::SKINS {
                assert!(n.positions.contains_key(spec.id), "missing key {}", spec.id);
            }
            assert_eq!(n.positions.get("sleep"), Some(&default_of("sleep")));
        }

        #[test]
        fn invalid_position_is_replaced_and_legacy_fields_are_not_written() {
            let s = store_from(r#"{"v":5,"positions":{"fragment":[-99999,0],"sleep":[1880,70]}}"#);
            let n = normalize_store(s, |x, _| x > -5000);
            assert_eq!(n.positions.get("fragment"), Some(&default_of("fragment")));
            assert_eq!(n.positions.get("sleep"), Some(&(1880, 70)));
            let v: serde_json::Value = serde_json::to_value(&n).unwrap();
            assert_eq!(v["v"], 5);
            assert!(v.get("fragment").is_none());
            assert!(v.get("sleep").is_none());
        }
    }
}

#[cfg(windows)]
pub(crate) use imp::FrameD2D;

#[cfg(not(windows))]
mod imp {
    /// 非 Windows：小组件进程没有可渲染的系统 API，直接空跑退出。
    pub fn run_standalone() {}
}
