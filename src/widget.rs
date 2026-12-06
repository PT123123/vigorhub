//! 桌面小组件（今日碎片 / 昨晚睡眠）——**独立进程**（`vigorhub-widget.exe`）。
//!
//! ## 进程分工（2026-12-06）
//! 主程序（vigorhub.exe）只管同步 / 托盘 / 主界面 / 数据落盘（state.json）；
//! 小组件进程只读 `state.json`，拥有自己的 D3D11/D2D 设备、窗口、拖动和位置
//! 持久化，不占主进程的 UI / 事件循环。数据流单向：主程序写盘 →
//! 本进程发现文件变化（mtime + 大小）→ 重绘。`widgets_enabled` 变 false 时
//! 进程自退；主程序退出时经 `widget_host` 回收子进程。
//!
//! ## 渲染形态（Rainmeter OnDesktop 的形态 + GPU 光栅）
//! - **桌面层级**：顶层 `WS_EX_LAYERED` 窗口，并设为桌面宿主 Progman 的
//!   **owned window**（`GWLP_HWNDPARENT`）。系统保证拥有窗口恒在 owner 之上：
//!   Win+D 把 Progman/DefView 抬到最上层时卡片自动跟随，**零延迟、不消失**——
//!   与 Rainmeter 皮肤观感一致（实测「先消失再重现」正是靠定时器重锚的锅）。
//!   本机（Win11 26200）实测：`HWND_BOTTOM` 会把顶层窗口沉到壁纸之下；而这类
//!   `TOOLWINDOW|NOACTIVATE` 分层窗口在 Win+D 后依然存活。GPU / 逐像素 alpha /
//!   桌面层级 / Win+D 四个目标只有这个组合能同时满足。
//!   兜底：每轮循环（空闲 200ms）用 `WindowFromPoint` 检查桌面层是否压住卡片，
//!   若压住（owner 约束失效的极端环境）就临时重锚——Windows 不为此类提升发
//!   任何可订阅的 WinEvent（实测仅有无关的 chrome/zed 事件，不能依赖）。
//! - **逐像素 alpha**：`UpdateLayeredWindow` 预乘 BGRA；DWM 只对顶层窗口做
//!   alpha 合成（DComp 子窗口 = 黑角/不透明；分层子窗口跨进程不合成）。
//! - **GPU 光栅化**：D3D11 + D2D 画进纹理 → staging 读回 → DIB → 分层呈现；
//!   DirectWrite 文字（微软雅黑 UI）。卡片只在数据变化/跨天/拖动停稳时重绘。
//!   注：D2D 普通纹理目标不能显式设 PREMULTIPLIED alpha（E_INVALIDARG），
//!   传 properties=None 时 D2D 仍正确写入预乘 alpha（实测角=0、体=96/255）。
//! - **拖动**：自实现（`SetCapture` + 手动 `SetWindowPos`），整卡可拖、鼠标
//!   事件不漏给桌面图标层（系统 HTCAPTION 会连带触发桌面框选）。
//!   标题小块是点击 → 按窗口标题唤醒主程序窗口（无 IPC 通道）。
//! - **位置持久化**：物理屏幕绝对坐标（`widget_pos.json` v4；v3 及更早回退默认）。
//! - **维护**（2 秒一次）：重新锚定宿主（explorer 重启会换新 Progman）、
//!   贴回桌面之上、窗口丢失则重建。
//!
//! 仅 Windows 有效；非 Windows 提供不报错的空实现（同 autostart.rs）。

/// 独立进程入口（`vigorhub-widget.exe` 的 main 调用）。
pub fn run_standalone() {
    imp::run_standalone();
}

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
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
        D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
    };
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
        DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL, DWRITE_WORD_WRAPPING_NO_WRAP,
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
        CREATESTRUCTW, GWLP_HWNDPARENT, GWLP_USERDATA, IDC_ARROW, MA_NOACTIVATE, MSG, PM_REMOVE,
        SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_CAPTURECHANGED,
        WM_CLOSE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOVE,
        WM_NCCREATE, WM_NCHITTEST, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    use crate::model::AppModel;
    use crate::widget_layout as wl;
    use crate::widget_layout::frame::{
        FRAG_POS, FRAG_RIGHT, FRAG_SIZE, SLEEP_POS, SLEEP_RIGHT, SLEEP_SIZE,
    };

    const WIDGET_CLASS_NAME: &str = "vigorhub_widget2";

    // ---- 进程内共享状态（单线程消息循环 + 主循环） -------------------------

    /// 小组件进程退出请求（主程序经 WM_CLOSE 置位，主循环看到后退出）。
    static QUIT: AtomicBool = AtomicBool::new(false);

    /// 卡片窗口是否已创建完成（创建过程中的 WM_MOVE 不写入持久化）。
    static PINNED: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

    /// 桌面层是否真的压在卡片上（普通应用盖住卡片是设计行为，不处理）。
    fn desktop_layer_on_top(hwnd: HWND) -> bool {
        use windows::Win32::Foundation::POINT as WPoint;
        use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, WindowFromPoint};
        unsafe {
            let mut rc = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rc);
            let pt = WPoint {
                x: (rc.left + rc.right) / 2,
                y: (rc.top + rc.bottom) / 2,
            };
            let hit = WindowFromPoint(pt);
            if hit.is_invalid() {
                return false;
            }
            let mut buf = [0u16; 64];
            let n = GetClassNameW(hit, &mut buf);
            if n <= 0 {
                return false;
            }
            let class = String::from_utf16_lossy(&buf[..n as usize]);
            matches!(
                class.as_str(),
                "SHELLDLL_DefView" | "Progman" | "WorkerW"
            )
        }
    }

    /// 拖动中的最新位置（屏幕坐标），停稳后落盘。
    static MOVED_FRAG: Mutex<Option<(i32, i32)>> = Mutex::new(None);
    static MOVED_SLEEP: Mutex<Option<(i32, i32)>> = Mutex::new(None);

    /// 命中测试几何（WndProc 用）：(w, h) per card index。
    static CARD_GEOM: Mutex<[(i32, i32); 2]> = Mutex::new([(0, 0), (0, 0)]);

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

    /// 卡片位置（**物理屏幕绝对坐标**，v4 语义；与显示器 DPI 无关、重启不漂）。
    #[derive(Serialize, Deserialize, Clone, Copy, Default)]
    struct WidgetPos {
        #[serde(default)]
        v: u32,
        fragment: (i32, i32),
        sleep: (i32, i32),
    }

    const POS_VERSION: u32 = 4;

    fn pos_path() -> std::path::PathBuf {
        crate::store::data_dir().join("widget_pos.json")
    }

    fn load_saved_pos() -> Option<WidgetPos> {
        let text = std::fs::read_to_string(pos_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn save_pos(pos: &WidgetPos) {
        let Ok(json) = serde_json::to_string_pretty(pos) else {
            return;
        };
        let _ = std::fs::write(pos_path(), json);
    }

    /// 目标位置：v4 存档（物理屏幕坐标）直接用；旧版本文件语义不同，回退默认。
    /// 位置是否落在某块真实显示器上（系统动画瞬态可能把窗口挪到显示器
    /// 之间的空隙坐标；这种垃圾值绝不能进持久化复原路径）。
    fn pos_on_monitor(x: i32, y: i32) -> bool {
        use windows::Win32::Foundation::POINT as WPoint;
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONULL};
        let pt = WPoint { x, y };
        let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONULL) };
        !mon.is_invalid()
    }

    fn target_pos() -> WidgetPos {
        let fallback = WidgetPos {
            v: POS_VERSION,
            fragment: FRAG_POS,
            sleep: SLEEP_POS,
        };
        let pos = match load_saved_pos() {
            Some(p) if p.v >= POS_VERSION
                && pos_on_monitor(p.fragment.0, p.fragment.1)
                && pos_on_monitor(p.sleep.0, p.sleep.1) =>
            {
                p
            }
            _ => fallback,
        };
        save_pos(&pos);
        pos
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
        dwrite: IDWriteFactory,
        screen_dc: HDC,
        formats: std::cell::RefCell<HashMap<i64, IDWriteTextFormat>>,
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
                // 透明目标必须灰度抗锯齿：ClearType 在预乘 alpha 目标上会把
                // alpha 通道写成噪点（2026-12-06 实测雪花噪点即此因）
                d2d_ctx.SetTextAntialiasMode(
                    windows::Win32::Graphics::Direct2D::D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                );

                // D2D 上下文按 96 设一次基准；每帧在 Card::present 里按该卡
                // 所在显示器的真实 DPI 重设（混合缩放屏两张卡比例可不相同）。
                d2d_ctx.SetDpi(96.0, 96.0);
                let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;

                Some(Gpu {
                    d3d_device,
                    d3d_ctx,
                    d2d_ctx,
                    _factory: factory,
                    dwrite,
                    screen_dc: GetDC(None),
                    formats: std::cell::RefCell::new(HashMap::new()),
                })
            }
        }

        /// 字体格式缓存。locale 不能传 NULL（CreateTextFormat 会 E_INVALIDARG，
        /// 表现为所有文字不渲染——2026-12-06 踩过），必须给具体 locale。
        fn text_format(&self, size_px: f32, bold: bool) -> Option<IDWriteTextFormat> {
            let key = (size_px as i64) << 1 | bold as i64;
            if let Some(f) = self.formats.borrow().get(&key) {
                return Some(f.clone());
            }
            unsafe {
                let family: Vec<u16> = wl::FONT_FAMILY
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let locale: Vec<u16> = "zh-cn\0".encode_utf16().collect();
                let weight = if bold {
                    DWRITE_FONT_WEIGHT_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                };
                let format = self
                    .dwrite
                    .CreateTextFormat(
                        PCWSTR(family.as_ptr()),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size_px,
                        PCWSTR(locale.as_ptr()),
                    )
                    .map_err(|e| eprintln!("text format fail: {e:?}"))
                    .ok()?;
                let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                self.formats.borrow_mut().insert(key, format.clone());
                Some(format)
            }
        }
    }

    // ================================================================ 卡片窗口

    struct Card {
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
            // 卡片尺寸按 96dpi 逻辑设计；本进程（manifest 声明 PMv2）窗口必须
            // 用物理像素创建——尺寸按目标点所在显示器的真实 DPI 换算；
            // 位置本身已是物理屏幕坐标（v4 持久化语义）。
            let s = scale_at(screen_pos.0, screen_pos.1);
            let (w_log, h_log) = if index == 0 { FRAG_SIZE } else { SLEEP_SIZE };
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
                let hwnd = match CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(class_name.as_ptr()),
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

                // 2) 让卡片成为桌面宿主（Progman）的 **owned window**：
                // 「显示桌面」把 Progman/DefView 抬到最上层时，系统保证拥有
                // 窗口始终在 owner 之上——卡片随桌面一起出现，无任何可感知
                // 延迟（连接收通知、轮询都省了；explorer 重启换宿主时由主循环
                // 的重建逻辑重新绑定）。
                if let Some(host) = find_desktop_anchor() {
                    SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, host);
                }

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
                let frame = FrameD2D {
                    ctx: &gpu.d2d_ctx,
                    gpu,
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

    /// D2D 绘制辅助（借用共享设备上下文）。
    struct FrameD2D<'a> {
        ctx: &'a ID2D1DeviceContext,
        gpu: &'a Gpu,
    }

    impl FrameD2D<'_> {
        fn brush(&self, rgba: [u8; 4]) -> Option<ID2D1SolidColorBrush> {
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

        fn fill_rounded(&self, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4]) {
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

        fn stroke_rounded(&self, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4], width: f32) {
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

        fn text(&self, x: f32, y: f32, s: &str, size: f32, bold: bool, rgba: [u8; 4]) {
            let Some(format) = self.gpu.text_format(size, bold) else {
                return;
            };
            let Some(brush) = self.brush(rgba) else {
                return;
            };
            unsafe {
                let wstr: Vec<u16> = s.encode_utf16().collect();
                let rect = D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + 400.0,
                    bottom: y + size * 2.0,
                };
                self.ctx.DrawText(
                    &wstr,
                    &format,
                    &rect,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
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
                let idx = (idx as usize).min(1);
                // lParam = 屏幕坐标；转客户区（物理像素）
                let mut pt = POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                let _ = ScreenToClient(hwnd, &mut pt);
                let (w, h) = CARD_GEOM.lock().unwrap()[idx];
                // 圆角矩形几何（物理像素）：圆角外 → 穿透；其余整卡收消息
                let s = win_scale(hwnd);
                let r = 12.0 * s;
                let x = pt.x as f32;
                let y = pt.y as f32;
                let (wf, hf) = (w as f32, h as f32);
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
                            let (lx, ly) = (fr.left, fr.top);
                            if idx == 0 {
                                *MOVED_FRAG.lock().unwrap() = Some((lx, ly));
                            } else {
                                *MOVED_SLEEP.lock().unwrap() = Some((lx, ly));
                            }
                        }
                        if !drag.moved && idx >= 0 {
                            // 没有拖动 = 点击：标题区域唤醒主窗口（物理像素换算）
                            let mut p = POINT::default();
                            let _ = GetCursorPos(&mut p);
                            let _ = ScreenToClient(hwnd, &mut p);
                            let s = win_scale(hwnd);
                            let title_w = (if idx == 0 { 75.0 } else { 90.0 }) * s;
                            if p.y >= 0
                                && (p.y as f32) < wl::frame::DRAG_H as f32 * s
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
            // Win+D 期间系统会按 DPI 变换把窗口重新定位（实测移到显示器之间
            // 的空隙，不属于任何显示器）。只拦「会被挪出所有显示器」的外部
            // 移动；落在一块真实显示器上的移动（用户/测试脚本）一律放行。
            windows::Win32::UI::WindowsAndMessaging::WM_WINDOWPOSCHANGING => {
                let wp = lparam.0 as *mut windows::Win32::UI::WindowsAndMessaging::WINDOWPOS;
                if !wp.is_null()
                    && PINNED[(idx.max(0) as usize).min(1)].load(Ordering::Relaxed)
                    && DRAG.lock().unwrap().map(|d| d.hwnd) != Some(hwnd)
                    && (unsafe { (*wp).flags }
                        & windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE)
                        .0
                        == 0 // SWP_NOMOVE 未置位 = 要挪
                {
                    let mut cur = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut cur);
                    let (cw, ch) = (cur.right - cur.left, cur.bottom - cur.top);
                    let (nx, ny) = unsafe { ((*wp).x, (*wp).y) };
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
                    if mon.is_invalid() {
                        eprintln!("widget: blocked off-monitor move to ({nx},{ny})");
                        unsafe {
                            (*wp).flags = (*wp).flags
                                | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE;
                        }
                    }
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_MOVE => {
                // 顶层窗口的 WM_MOVE lparam 是**物理**屏幕坐标；v4 持久化
                // 直接存物理坐标（跨显示器 DPI 都无歧义），无需换算。
                if idx >= 0 && PINNED[(idx as usize).min(1)].load(Ordering::Relaxed) {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    if idx == 0 {
                        *MOVED_FRAG.lock().unwrap() = Some((x, y));
                    } else {
                        *MOVED_SLEEP.lock().unwrap() = Some((x, y));
                    }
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

    struct CardPair {
        frag: Card,
        sleep: Card,
    }

    fn create_cards(gpu: &Gpu) -> Option<CardPair> {
        let pos = target_pos();
        // 命中测试几何按**物理像素**（与 WM_NCHITTEST 的客户坐标一致），
        // 两张卡按各自目标点所在显示器的 DPI 换算。
        let (sf, ss) = (
            scale_at(pos.fragment.0, pos.fragment.1),
            scale_at(pos.sleep.0, pos.sleep.1),
        );
        {
            let mut geom = CARD_GEOM.lock().unwrap();
            geom[0] = (
                (FRAG_SIZE.0 * sf).round() as i32,
                (FRAG_SIZE.1 * sf).round() as i32,
            );
            geom[1] = (
                (SLEEP_SIZE.0 * ss).round() as i32,
                (SLEEP_SIZE.1 * ss).round() as i32,
            );
        }
        let frag = Card::create(gpu, 0, pos.fragment)?;
        let sleep = Card::create(gpu, 1, pos.sleep)?;
        PINNED[0].store(true, Ordering::Relaxed);
        PINNED[1].store(true, Ordering::Relaxed);
        Some(CardPair { frag, sleep })
    }

    fn render_all(gpu: &Gpu, cards: &CardPair, snapshot: &wl::WidgetSnapshot) {
        render_fragment(gpu, &cards.frag, snapshot);
        render_sleep(gpu, &cards.sleep, snapshot);
    }

    fn render_fragment(gpu: &Gpu, card: &Card, snapshot: &wl::WidgetSnapshot) {
        let v = wl::fragment_view(snapshot);
        card.present(gpu, |f| {
            // 半透明深色玻璃（预乘 alpha 由分层窗口呈现）
            f.fill_rounded(0.0, 0.0, FRAG_SIZE.0, FRAG_SIZE.1, 12.0, [18, 28, 44, 96]);
            f.stroke_rounded(
                0.5,
                0.5,
                FRAG_SIZE.0 - 1.0,
                FRAG_SIZE.1 - 1.0,
                12.0,
                [255, 255, 255, 54],
                1.0,
            );
            f.text(14.0, 7.0, "今日碎片", 11.0, true, [244, 248, 255, 255]);
            f.text(
                wl::right_x(&v.updated, 8.0, FRAG_RIGHT) as f32,
                9.0,
                &v.updated,
                8.0,
                false,
                [158, 175, 198, 255],
            );
            f.text(14.0, 27.0, &v.days_label, 8.0, false, [196, 210, 228, 255]);
            for (i, rgba) in v.cells.iter().enumerate() {
                let (x, y) = wl::cell_xy(i);
                f.fill_rounded(x, y, wl::frame::CELL_SIZE, wl::frame::CELL_SIZE, 3.0, *rgba);
            }
            f.text(14.0, 191.0, &v.sleep_line, 9.0, false, [57, 214, 176, 255]);
        });
    }

    fn render_sleep(gpu: &Gpu, card: &Card, snapshot: &wl::WidgetSnapshot) {
        let v = wl::sleep_view(snapshot);
        card.present(gpu, |f| {
            f.fill_rounded(0.0, 0.0, SLEEP_SIZE.0, SLEEP_SIZE.1, 12.0, [18, 28, 44, 96]);
            f.stroke_rounded(
                0.5,
                0.5,
                SLEEP_SIZE.0 - 1.0,
                SLEEP_SIZE.1 - 1.0,
                12.0,
                [255, 255, 255, 54],
                1.0,
            );
            f.text(18.0, 11.0, "昨晚睡眠", 12.0, true, [244, 248, 255, 255]);
            f.text(
                wl::right_x(&v.range_label, 9.0, SLEEP_RIGHT) as f32,
                14.0,
                &v.range_label,
                9.0,
                false,
                [196, 210, 228, 255],
            );
            f.text(18.0, 34.0, &v.total_label, 30.0, true, [57, 214, 176, 255]);
            f.text(
                wl::right_x(&v.date_label, 9.0, SLEEP_RIGHT) as f32,
                88.0,
                &v.date_label,
                9.0,
                false,
                [158, 175, 198, 255],
            );
            let by = wl::frame::BAR_Y;
            let bx = wl::frame::BAR_X;
            f.fill_rounded(bx, by, v.deep_w, 10.0, 5.0, wl::STAGE_DEEP);
            f.fill_rounded(bx + v.deep_w, by, v.light_w, 10.0, 5.0, wl::STAGE_LIGHT);
            f.fill_rounded(bx + v.deep_w + v.light_w, by, v.rem_w, 10.0, 5.0, wl::STAGE_REM);
            f.text(18.0, 140.0, &v.deep_label, 10.0, true, wl::STAGE_DEEP);
            f.text(124.0, 140.0, &v.light_label, 10.0, true, wl::STAGE_LIGHT);
            f.text(230.0, 140.0, &v.rem_label, 10.0, true, wl::STAGE_REM);
            f.text(18.0, 168.0, "近 3 晚", 9.0, false, [158, 175, 198, 255]);
            for (i, row) in v.rows.iter().enumerate() {
                let y = 192.0 + 24.0 * i as f32;
                f.text(18.0, y, &row.date, 9.0, false, [196, 210, 228, 255]);
                f.fill_rounded(62.0, y + 6.0, row.bar_w, 7.0, 3.0, [91, 140, 255, 255]);
                f.text(166.0, y, &row.hours, 10.0, true, [244, 248, 255, 255]);
                f.text(
                    wl::right_x(&row.range, 8.0, SLEEP_RIGHT) as f32,
                    y,
                    &row.range,
                    8.0,
                    false,
                    [196, 210, 228, 255],
                );
            }
        });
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

    /// 把卡片放到「桌面正上方」：本机顶层窗口用 HWND_BOTTOM 会沉到壁纸
    /// 之下（不可见），正确姿势是把 Progman 排到卡片后面——卡片因此紧贴
    /// 桌面之上、被所有普通窗口覆盖，等价于 Rainmeter 的 OnDesktop。
    fn place_above_desktop(host: isize) {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        if host == 0 {
            return;
        }
        for h in find_card_hwnds() {
            unsafe {
                // insertAfter = card ⇒ Progman 被移到卡片之下（禁止移动/缩放）
                SetWindowPos(
                    host as HWND,
                    h as HWND,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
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
        let Some(anchor0) = find_desktop_anchor() else {
            eprintln!("widget: no desktop anchor (Progman) found");
            return;
        };
        let Some(cards) = create_cards(&gpu) else {
            eprintln!("widget: card create failed");
            return;
        };
        let mut cards: Option<CardPair> = Some(cards);
        let mut anchor = anchor0;
        unsafe {
            let h = cards.as_ref().unwrap().frag.hwnd;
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
            .map(|m| wl::WidgetSnapshot::grab(&m))
            .unwrap_or_default();
        render_all(&gpu, cards.as_ref().unwrap(), &snapshot);
        cards.as_ref().unwrap().frag.show();
        cards.as_ref().unwrap().sleep.show();
        // 立刻贴到桌面之上（否则新窗口会短暂盖住其他窗口）
        place_above_desktop(anchor);

        let mut last_stamp = state_stamp();
        let mut last_today = snapshot.today();
        let mut last_maint = Instant::now();
        let mut pos_dirty_at: Option<Instant> = None;

        loop {
            // 泵消息：命中测试 / 拖动 / WM_MOVE / WM_CLOSE 都靠它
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

            // 「显示桌面」（Win+D）时 explorer 会把桌面层（SHELLDLL_DefView 宿主）
            // 抬到所有窗口之上，卡片会被盖住。实测 Windows **不会**为此发出任何
            // 可订阅的 WinEvent（窗口没有真实重排，是 DWM 合成层的提升），所以
            // 只能在每轮消息循环（~20ms）里按窗口命中判断：桌面层一旦压住卡片
            // 就立即重锚——延迟 ≤1 帧，观感与 Rainmeter 一致。
            if let Some(c) = cards.as_ref() {
                if desktop_layer_on_top(c.frag.hwnd) || desktop_layer_on_top(c.sleep.hwnd) {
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
                        snapshot = wl::WidgetSnapshot::grab(&model);
                        if let Some(c) = cards.as_ref() {
                            render_all(&gpu, c, &snapshot);
                        }
                        last_today = snapshot.today();
                    }
                }
            }

            // 拖动位置落盘（停稳 700ms 后写一次）
            let dirty =
                MOVED_FRAG.lock().unwrap().is_some() || MOVED_SLEEP.lock().unwrap().is_some();
            if dirty && cards.is_some() {
                match pos_dirty_at {
                    Some(t) if t.elapsed() < Duration::from_millis(700) => {}
                    _ => {
                        let mut pos = load_saved_pos().unwrap_or(WidgetPos {
                            v: POS_VERSION,
                            ..Default::default()
                        });
                        pos.v = POS_VERSION;
                        if let Some((x, y)) = MOVED_FRAG.lock().unwrap().take() {
                            pos.fragment = (x, y);
                        }
                        if let Some((x, y)) = MOVED_SLEEP.lock().unwrap().take() {
                            pos.sleep = (x, y);
                        }
                        eprintln!(
                            "widget: persist frag=({},{}) sleep=({},{})",
                            pos.fragment.0,
                            pos.fragment.1,
                            pos.sleep.0,
                            pos.sleep.1
                        );
                        save_pos(&pos);
                        pos_dirty_at = None;
                    }
                }
            }

            // 跨天：56 格热力按「今天」滚动
            let today = wl::WidgetSnapshot {
                now_millis: local_now_millis(),
                ..Default::default()
            }
            .today();
            if today != last_today {
                last_today = today;
                snapshot.now_millis = local_now_millis();
                if let Some(c) = cards.as_ref() {
                    render_all(&gpu, c, &snapshot);
                }
            }

            // 维护（2 秒一次）：更新桌面锚点（explorer 重启会换新 Progman），
            // 把卡片重新贴到桌面之上；窗口若意外丢失则重建（正常不会发生）。
            // 2s 而非 10s：Win+D / 显示桌面会临时把 DefView 抬到卡片上面，
            // 用户回到桌面后期望立刻看到组件（实测 10s 太迟钝）。
            if last_maint.elapsed() >= Duration::from_secs(2) {
                last_maint = Instant::now();
                if let Some(new_anchor) = find_desktop_anchor() {
                    anchor = new_anchor;
                }
                if find_card_hwnds().len() != 2 {
                    cards = None;
                    if let Some(c) = create_cards(&gpu) {
                        render_all(&gpu, &c, &snapshot);
                        c.frag.show();
                        c.sleep.show();
                        cards = Some(c);
                    }
                }
                place_above_desktop(anchor);
            }

            // 拖动中高频泵消息保证跟手；空闲 5Hz 足够——Win+D 的瞬时可见性
            // 由 owned window（卡片恒在 Progman 之上）保证，不依赖轮询频率；
            // 这里的 z 检查只是兜底（owner 约束失效的极端环境）。
            let dragging = DRAG.lock().unwrap().is_some();
            std::thread::sleep(Duration::from_millis(if dragging { 16 } else { 200 }));
        }
    }
}

#[cfg(not(windows))]
mod imp {
    /// 非 Windows：小组件进程没有可渲染的系统 API，直接空跑退出。
    pub fn run_standalone() {}
}
