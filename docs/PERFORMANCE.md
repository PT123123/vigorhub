# VigorHub 桌面组件性能基线

测量日期：2026-12-07。适用范围：桌面小组件（`vigorhub-widget.exe`）+ 主程序
（`vigorhub.exe`）的空闲资源占用、GPU 活动与 Win+D 过渡行为。

> 结论先行：组件是**独立进程**（排查占用时可以直接在任务管理器里看到它）；
> 空闲时不渲染（GPU≈0%）。桌面层级与 Rainmeter OnDesktop 同模型：卡片**不做
> owner 绑定**（避免切窗时被 Progman 联动抬升），由 `EVENT_SYSTEM_FOREGROUND`
> 事件驱动重排 z 带；Win+D 过渡期才开 0.9s 的 16ms 短时重排。
> 主程序开机自启默认走**托盘后台模式**（不建 GPUI 窗口，≈54 MB），
> 双击/托盘/点组件标题才按需建窗（≈119 MB），关闭界面即隐藏到托盘
> （进程、托盘与后台任务继续常驻，托盘「退出」才结束程序）。
> 组件进程的 5Hz 循环只做两件事：`state.json` 文件戳变化检查、卡片窗口存活检查。

## 测量环境

| 项 | 值 |
| --- | --- |
| OS | Windows 11 专业工作站版 10.0.26200（x64） |
| CPU | Intel Core Ultra 9 185H |
| GPU | Intel Arc(TM) Graphics（核显；另有 OrayIddDriver 虚拟显示器） |
| 显示器 | 主屏 2560 × 1440 @100%（96 DPI）；左屏 192 DPI（混合缩放） |
| 逻辑处理器 | 22（单核% → 整机% = 单核% / 22） |
| 数据规模 | `%LOCALAPPDATA%\vigorhub\state.json` ≈ 1.2 MB（约 1.15 MB，含多日使用/睡眠/心率） |
| 组件皮肤 | 2 块：今日碎片 220×212、昨晚睡眠 360×280 |

## 测量方法（可复现）

```powershell
# 1) 启动主程序（会拉起组件进程）
just run

# 2) 空闲 CPU / 内存 / 线程 / 句柄 / GPU 引擎占用（默认窗口 10 秒）
powershell -NoProfile -ExecutionPolicy Bypass -File tools/measure_widget_perf.ps1 -Seconds 10

# 3) Win+D 过渡期时间线（每 20ms 采样卡片命中/可见性/上层窗口）
powershell -NoProfile -ExecutionPolicy Bypass -File tools/probe_wind_latency.ps1

# 4) 启动延迟（先关闭全部实例；可指向 release/debug 任一 exe）
powershell -NoProfile -ExecutionPolicy Bypass -File tools/measure_widget_startup.ps1 -Exe "target\release\vigorhub.exe"
powershell -NoProfile -ExecutionPolicy Bypass -File tools/measure_widget_startup.ps1 -Exe "target\release\vigorhub-widget.exe"

# 5) 功能与回归验收（写文件后位置、真实拖动、真 Win+D、过渡期不被桌面层覆盖）
just test-widgets
```

口径说明：

- CPU 为 `Process.TotalProcessorTime` 在窗口内的增量，单位是 **单核百分比**
  （Ultra 9 185H 的逻辑处理器数见下表；占整机比例 = 单核% / 逻辑处理器数）。
- 内存同时给 Working Set（任务管理器“内存”）与 Private Bytes（提交的私有内存）。
- GPU 引擎占用来自性能计数器 `\GPU Engine(*)\Utilization Percentage`，按进程 PID
  汇总所有 engine 实例；空闲窗口内均为 0.0%（无重绘）。
- “空闲”指两块卡片可见、无拖动、`state.json` 在此期间没有变化。主程序若正在
  自动同步并在落盘，组件会按文件变化重绘一次（属于设计行为，非常驻开销）。

## 当前数据（Debug 构建，`cargo build` / `just run`）

| 进程 | 空闲 CPU（单核%） | Working Set | Private Bytes | 线程 | 句柄 | GPU 引擎 |
| --- | --- | --- | --- | --- | --- | --- |
| `vigorhub.exe`（主程序，GPUI 界面） | ≈ 9.2% | ≈ 132.2 MB | ≈ 93.0 MB | 50 | 491 | ≈ 0.2% |
| `vigorhub-widget.exe`（组件引擎） | ≈ 6.9% | ≈ 65.5 MB | ≈ 49.2 MB | 28 | 243 | 0.0% |

## 当前数据（Release 构建，`just release` / 部署产物）

| 进程 | 空闲 CPU（单核%） | Working Set | Private Bytes | 线程 | 句柄 | GPU 引擎 |
| --- | --- | --- | --- | --- | --- | --- |
| `vigorhub.exe`（主程序，GPUI 界面） | ≈ 3.0% | ≈ 118.3 MB | ≈ 96.8 MB | 46 | 378 | 0.0% |
| `vigorhub-widget.exe`（组件引擎） | ≈ 1.4% | ≈ 60.0 MB | ≈ 46.4 MB | 30 | 230 | ≈ 0.1% |

## 托盘后台模式（开机自启默认，2026-12-07 起）

主程序带 `--autostart`（开机自启的 Run 值自动写入）启动时**不创建 GPUI 主窗口**：
托盘、局域网同步、AW 轮询、状态报告、桌面组件全部照常运行；只有用户真正要看
界面时（再次双击 exe / 托盘「显示」/ 点击组件标题）才按需建窗（隐藏 IPC 窗口
唤醒已有实例，不会起第二个进程）。

| `vigorhub.exe` 状态 | 空闲 CPU（单核%） | Working Set | Private Bytes |
| --- | --- | --- | --- |
| 托盘后台（无窗口） | ≈ 0.4% | ≈ 54.5 MB | ≈ 37.7 MB |
| 打开主界面（GPUI/wgpu） | ≈ 3.0% | ≈ 119.4 MB | ≈ 95.9 MB |

- 相比“启动就开窗”的旧行为（118 MB），后台常驻内存约 **-64 MB（-54%）**。
- 打开界面后内存回到 ~119 MB（GPUI/wgpu 的设备与交换链开销，无法在框架内
  进一步压缩）；关闭主窗口只**隐藏到托盘**，进程与托盘继续常驻，
  从托盘「显示窗口」/再次双击 exe 原样唤回（2026-12-10 起）。
- Debug 构建的无窗口基线约 61 MB（对比开窗 130 MB），同比例下降。
- 设计取舍：不做 Slint 重写。Slint（软件渲染）可能把开窗内存降到几十 MB，
  但需要重写 2200 行界面与图表绘制，收益只体现在“正在看界面”的时段；
  托盘后台模式已经把“不常开界面”的主要诉求解决。


换算到整机（22 逻辑处理器）：组件进程空闲约 **0.06%** 总 CPU，主程序约 **0.14%**。

说明：

- Debug 构建带溢出检查、无优化，CPU 是**上界**；release 的组件进程 CPU
  从 6.9% 降到 1.4%（单核口径），主要因为去掉了调试版代码与调试运行时开销。
- 组件进程 1.4% 单核 CPU 来自 5Hz 文件戳检查 + 窗口消息泵；数据变化时才会
  执行一帧 D3D11→D2D 光栅。空闲 GPU 引擎占用 ≈ 0%（截图中 0.1% 是采样窗口内
  主程序落盘触发的单帧重绘，不是常驻占用）。
- 主程序内存包含 GPUI/wgpu 运行时；组件进程只加载 D3D11/D2D/DirectWrite 与
  1.2 MB 快照反序列化所需的内存。

## 启动延迟（从启动 exe 到两块卡片可见）

| 场景 | Debug | Release |
| --- | --- | --- |
| `vigorhub.exe` 启动 → 主界面 + 两块卡片出现 | 3.77 s / 3.81 s | 4.40 s（冷启动）/ 2.47 s（热启动） |
| 单独启动 `vigorhub-widget.exe` → 两块卡片出现（主程序已在跑） | 0.49 s / 0.87 s | 0.56 s / 0.66 s |

- 主程序启动时间主要由 GPUI/wgpu 初始化 + 数据加载（state.json 1.2 MB）决定；
  组件进程在 spawn 后约 0.5–0.9 s 内完成 D3D11/D2D/DirectWrite 初始化与首帧呈现。
- 冷/热启动差异来自系统文件缓存；括号内为两次测量值，报告区间即可。

## Win+D 过渡行为

真实 Win+D 热键（`keybd_event` 注入）下，每 20ms 采样卡片中心命中窗口：

- 桌面层（`SHELLDLL_DefView` / `Progman` / `WorkerW`）压过卡片的时间通常为
  **0–30ms**，极少数落在 shell 显示桌面动画自身的合成帧里（最长约 120–150ms，
  与动画同帧，非稳定态延迟）；`EVENT_SYSTEM_MINIMIZESTART` 会把过渡期重贴
  提前到动画一开始，避免几十~几百 ms 的可见空档；
- 位置完全不变（Win+D 是最小化而非移动窗口）；
- 结构约束：卡片的 owner 必须为空（owner-coupled 会让卡片在切回窗口时
  随 Progman 短暂抬升，这就是“切回窗口卡在上面几百毫秒”的根因）；
- **连按两次 Win+D**（显示桌面 → 恢复窗口）后卡片必须仍在普通窗口之下。
  根因有两层：① 旧版只把桌面锚点挪到卡片后面，不挪卡片本身；② 首次修复
  把 `GetWindow` 方向写成了 `GW_HWNDNEXT`（锚点下面/壁纸层），且重贴前没把
  已被抬升的卡片先沉底清场。现在流程是：全部卡片 + 锚点先 `HWND_BOTTOM`
  清场 → `GW_HWNDPREV` 取锚点之上紧邻的普通窗口当边界 → 卡片依次插到边界
  之下、锚点垫底。FG_EVENT 的 300ms 补贴不再按「前台是否桌面」过滤（恢复
  窗口方向也要补），900ms 过渡收尾再补一次。

对应回归断言（`just test-widgets`）：
`cards are not owner-coupled to the desktop`、
`desktop layer covers card only briefly during Win+D`（≤6 个 20ms 采样帧）、
`card hit-testable after Win+D transition`。

## 资源模型（为什么空闲开销低）

- **按需建窗**：开机自启不带主窗口启动，GPUI/wgpu 的窗口设备只在用户真正打开
  界面时占用；后台模式仍保留托盘/同步/组件（内存约 54 MB）。
- **按需渲染**：组件进程只在 `state.json` 的 mtime+size 变化、跨天（热力格滚动）、
  拖动停稳（重绘一帧）时执行 D3D11→D2D→DirectWrite 光栅并 `UpdateLayeredWindow`；
  没有动画循环、没有固定的 60fps 刷新。
- **z 序只在事件/过渡期维护**：前台变化由 `EVENT_SYSTEM_FOREGROUND` 唤醒
  （`MsgWaitForMultipleObjectsEx` 阻塞空闲，事件毫秒级响应）；普通切换只做
  一次 `SetWindowPos`；只有检测到“前台=桌面”时，才在随后 0.9s 内每 16ms
  重贴一次（覆盖 shell 动画的二次抬升）。平时没有定时器、没有常驻轮询。
- **数据单向**：主程序写 `state.json`，组件进程只读；两者无 IPC 频道、无共享
  渲染资源，主程序退出/崩溃不影响组件进程的渲染循环（组件由 `widget_host` 回收）。

## 复测与对比注意

- 换机器、换 Windows 版本、改用 release 构建或数据量变化时请重新跑上面的命令。
- 100/125/150/200% 混合缩放屏下，卡片按所在显示器真实 DPI 建窗/渲染；尺寸断言
  需按物理像素换算（`tools/test_widgets.ps1` 在 96 DPI 主屏上直接断言）。
- `state.json` 越大，文件变化触发的单次反序列化越久（当前 1.2 MB 可忽略；
  实测重绘一帧在数毫秒级）。
