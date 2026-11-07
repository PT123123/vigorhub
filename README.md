# 健康运动 (health-motion)

一个基于 **Rust + GPUI** 的 Windows 桌面应用，作为你手机上两款应用的数据「桌面中转站」：

- **手环应用**（`com.mibandhub.app`，如 Mi Band 类应用）
- **gymbuddy**（`com.pt123123.gymbuddy`，兼容旧包名 `com.gymbuddy` / `com.example.fitness`）

通过 **WiFi 无线 ADB** 把这两款应用的私有数据拉取到本机，归一化后落盘为本地 JSON，并在原生 GPUI 窗口里展示训练 / 睡眠 / 心率的汇总与图表。**数据只存你自己的电脑，不上传任何服务器。**

---

## 功能特性

- 📡 仅 WiFi 无线同步（无需数据线，首次仍需 USB 激活一次）
- 🏋️ 训练记录 / 笔记 / HIIT / 爬楼 汇总
- 😴 睡眠时长与评分趋势
- ❤️ 心率样本 / 测量与按小时平均
- 💾 本地持久化（再次打开自动回显上次数据）
- 📌 系统托盘常驻（右键菜单：显示窗口 / 隐藏窗口 / 立即同步 / 退出）
- 🚀 一键开机自启（写入注册表 `Run` 键，界面右上角开关控制）
- 🌐 局域网同步（LAN sync）：桌面常驻 HTTP 伴随服务器接收手机推送，同时可主动「拉取」手机数据；参考 LocalSend 的 UDP 组播发现 + Quire 的伴随服务器模型
- 🌙 深色主题：配色集中在 `src/ui/theme.rs`，Windows 原生标题栏也强制沉浸暗色
- 🎨 自带应用图标：exe / 任务栏 / 托盘 / 侧边栏共用同一套「心电波形」图案
- 🛠️ 提供 `just` 任务（`build` / `run` / `clean` / `test` / `icon` / `release` / `bump-version` / `deploy-workshop` / `run-workshop`），部署到版本化目录 `C:\workshop\health-motion-<版本>`
- 🧪 内置 25 个单元测试覆盖数据解析、去重合并、来源标注与局域网快照归并逻辑

---

## 工作原理

```
手机 (WiFi ADB, tcpip 5555)
   │  adb connect <ip>:5555
   │  adb exec-out run-as <pkg> cat <path>   （调试版应用可读自身私有数据，无需 root）
   ▼
本机 health-motion
   ├─ gymbuddy: 读取 files/fitness_data.json（JSON）
   └─ 手环:     读取 files/datastore/band.preferences_pb（Android DataStore = protobuf）
                其中历史数据为 CSV 字符串，手写 protobuf 解码器解析
   │
   ▼
归一化 → %LOCALAPPDATA%/health-motion/state.json → GPUI 仪表盘
```

---

## 局域网同步（LAN sync）

除了 WiFi ADB 直连手机之外，本应用还内置了一套**局域网发现 + 推送 / 拉取**机制，灵感来自两款开源项目：

- **LocalSend**——去中心化的局域网发现（UDP 组播广播自身、监听邻居），无需任何服务器即可在设备间点对点传输。
- **Quire**——桌面端作为「伴随服务器（companion server）」，手机应用把进度 / 数据推送到你自己跑的本地服务器，本地优先、不上云。

本应用把两者结合：**桌面端同时扮演「伴随服务器」和「发现 / 拉取客户端」两个角色**。

### 拓扑

```
手机 (手环 / gymbuddy 应用)               桌面 health-motion
   │  UDP 组播 224.0.0.167:53317           │
   │  ── 宣告自身 alias/指纹/端口 ──▶       │  监听 & 记录为「已发现设备」
   │  ◀── 桌面也广播自身 ──                │
   │                                        │
   │  ① 推送：POST /api/health-motion/v1/push ─▶  桌面接收 Snapshot → 归并
   │  ② 拉取：桌面 GET /api/health-motion/v1/snapshot ◀── 手机响应 Snapshot
```

- **角色 1 · 伴随服务器（Quire 式）**：桌面常驻监听本地 HTTP 端口（默认 `18765`）。手机发现桌面后，把数据快照 `POST /api/health-motion/v1/push` 推过来，桌面解析后归并进本地模型。
- **角色 2 · 发现 + 拉取客户端（LocalSend 式）**：桌面通过 UDP 组播 `224.0.0.167:53317` 广播自身并监听局域网内的手机宣告；用户在「局域网」标签页点击「拉取」，桌面主动向手机暴露的 `GET /api/health-motion/v1/snapshot` 拉取。

> 端口说明：HTTP 伴随服务器首选 `18765`，刻意避开 LocalSend 的 `53317`；`53317` 仅用于 UDP 发现组播。
> **端口被占用时程序会自动换端口**（详见下文「端口冲突的程序内处理」），不要求管理员权限、`netsh` 预留端口或任何脚本。

### 手机端需要实现的接口（契约）

要让手机侧的「手环应用」或「gymbuddy」接入本同步，手机端需要实现一组对称的 HTTP 端点：

| 方法 | 路径 | 用途 | 手机 / 桌面 |
| --- | --- | --- | --- |
| `GET` | `/api/health-motion/v1/info` | 返回自身 `DeviceInfo`（alias / device_type=`phone` / port / fingerprint） | 双方都实现 |
| `POST` | `/api/health-motion/v1/push` | 接收对方推送的 `Snapshot` JSON，应答 `{"ok":true}` | 桌面实现（收推送） |
| `GET` | `/api/health-motion/v1/snapshot` | 返回本机 `Snapshot` JSON（供对方「拉取」） | 手机实现（被拉取） |

`Snapshot` 的请求 / 响应体（JSON）结构：

```json
{
  "gym": {
    "records": [ { "id": "...", "date": "2024-01-01", "...": "..." } ],
    "notes": [ "..." ],
    "hiit_sessions": [ "..." ],
    "stair_sessions": [ "..." ]
  },
  "band": {
    "sleeps":      [ { "epoch_day": 1, "total_minutes": 480, "...": "..." } ],
    "hr_samples":  [ { "at_millis": 1, "bpm": 70 } ],
    "measures":    [ { "bpm": 80, "finished_at_millis": 1, "duration_sec": 30, "source": "band" },
                     { "bpm": 76, "finished_at_millis": 5, "duration_sec": 20, "source": "phone_ppg", "quality": 87 } ],
    "device_name": "Mi Band",
    "device_mac":  "AA:BB:CC:DD:EE:FF"
  }
}
```

- `gym` 与 `band` 任一可缺省（用 `#[serde(default)]` 处理），只推一种数据源也可以。
- 字段含义与「支持的数据结构」一节中 gymbuddy / 手环的字段一致；手机端按同样命名序列化即可无缝归并。
- **`measures[].source` 是逐条来源**：`"band"` = 手环 BLE 测量，`"phone_ppg"` = 手机摄像头 + 闪光灯 PPG 测量；后者另有可选 `quality`（0–100 信号质量）。`model::Measure` 里这两个字段是 `Option` + `serde(default)`，旧版手机端不带它们也能解析，不会静默丢整批数据。UI 的「心率测量记录」列表按来源分色（蓝=手环 / 紫=手机闪光灯）。
- 去重键从 `finished_at_millis` 改成 `finished_at_millis|source`：两条测量流恰好同一毫秒结束时不会互相吞掉。
- 桌面端收到推送 / 拉取后，会调用与 WiFi ADB 同步完全相同的去重合并逻辑（`merge_gymbuddy` / `merge_shouhuan`），所以两种来源的数据会自然合并、不会重复。

> **手机端接入现状**：手环应用（`shouhuan` 仓库）的 `relay/` 模块已按本契约实现 ——
> 切到「局域网中转」模式即启动随机端口的 `/info` + `/snapshot`、每 2 秒组播宣告自身，
> 并支持发现桌面后主动 POST 推送；gymbuddy 侧尚未接入。
> 2026-11-07 已在真机（小米 ***REMOVED*** / Android 15，同 WiFi）完成**桌面端实跑的端到端验证**：
> 双向组播发现、手机 `GET /info` + `GET /snapshot`、手机 `POST /push` → 桌面端
> `state.json` 归并落盘全部成功；一次推送 51861 字节（46 晚睡眠 / 1195 条心率 / 1 条测量），
> 设备名与 MAC 一并写入，字段名与 `ShouhuanData` 逐条对齐；连续推送两次条数不变（去重生效）。
> 早期阶段曾先用临时 mock hub 单独核对过协议契约。
> 字段名必须是 **snake_case**，且 `sleeps` / `hr_samples` / `measures` 三个数组
> **必须始终存在**（无数据给 `[]`）—— 桌面端 `ShouhuanData` 对它们没有 `serde(default)`，
> 缺键会让整段 Snapshot 解析失败，表现为静默丢数据。

### 发现机制与降级

- 桌面优先绑定 `0.0.0.0:53317` 并 `join_multicast_v4` 加入组播组（接口地址通过「连 8.8.8.8 读取本机出站 IP」的技巧取得）。
- **绑定时显式开启 `SO_REUSEADDR`**：Rust 标准库的 `UdpSocket::bind` 在 Windows 上默认不共享端口，只要本机跑着 LocalSend 就会报 `WSAEADDRINUSE (10048)`，组播接收彻底失效。用 `socket2` 开启复用后可与 LocalSend 同机共存。
- **发送时显式设置 `IP_MULTICAST_IF`**：Windows 对组播有独立路由表，多网卡机器（尤其装了 WSL2、带 `172.25.x.x` 虚拟网卡）默认可能把宣告从虚拟网卡发出，手机所在的 WiFi 网段根本收不到。现已把出口钉到默认路由网卡（本机实测 `***REMOVED***`）。
- `fingerprint` 按「主机名 + 用户名」派生并进程内缓存，跨重启稳定；否则同一台电脑会被手机反复当成新设备，桌面端也认不出自己的宣告。
- 若组播端口仍无法绑定，会**退化为仅广播自身**（仍可宣告，但收不到手机的组播宣告）；此时可在「局域网」标签页手动填入手机的 IP:端口 后点「拉取」。
- 发现到的设备按 `fingerprint` 去重，每 2 秒刷新一次 `last_seen`。

### 端口冲突的程序内处理

Windows 的动态端口范围可能被改成从 `1024` 起（本机即如此），于是任何进程都可能把
`18765` 当成出站连接的**本地临时端口**占住。此时 `bind` 会报 `WSAEADDRINUSE (10048)`，
旧版实现直接放弃，局域网服务整个不可用。现在全部在 Rust 进程内解决，不依赖 `netsh`
预留端口、改默认端口或任何部署脚本：

1. `src/lan.rs::bind_http_server` 按「持久化端口 → 向后最多 15 个」逐个尝试绑定；
   都占满就绑 `0.0.0.0:0` 让系统挑一个空闲端口。
2. 用 `tiny_http::Server::server_addr()` 读回**实际端口**写入 `ACTIVE_PORT`；
   组播宣告、`GET /info` 响应、界面显示都读它，不会再出现「宣告 18765、实际监听 18766」
   这种手机连错端口的情况。手机端本来就解析宣告里的 `port`，无需改动。
3. `ServerStarted(实际端口)` 事件把端口回写模型并落盘，下次启动直接以它为首选；
   顺延时日志会记一条 `warn` 说明换到了哪个端口。全部失败则 `ServerFailed` 把开关回退成「关」。
4. 服务未启动时**不广播**桌面宣告（避免手机推给一个没人听的端口），但组播接收仍常驻，
   所以「拉取」手机数据不受影响。
5. 快速「停止 → 启动」用 `SERVER_SLOT` 令牌保证旧线程立刻释放端口退出，不会两个服务并存。
6. 应用退出（`on_app_quit`）时调用 `lan::shutdown()`，停 HTTP 服务与发现线程、清空端口记录。

开机自启的路径校正同样在程序内：版本化部署换目录后，`src/autostart.rs::refresh_if_stale`
在启动时把仍指向旧 `C:\workshop\health-motion-<旧版本>\` 的 `Run` 条目重指到当前 exe；
不会主动开启自启，也不会改动指向其它位置的自定义路径。

> 手机端「手填桌面 IP」的回退路径仍默认 `18765`。如果桌面因端口冲突换到了别的端口，
> 优先让手机通过组播自动发现（会拿到真实端口），或按界面显示的实际端口手动填写。

### ⚠️ Windows 防火墙

桌面 HTTP 服务（`18765`）和 UDP 组播（`53317`）默认会被 Windows Defender 防火墙拦截，导致手机连不上或发现不到。首次使用时请允许入站：

- 方法一（推荐）：弹窗出现时勾选「专用网络」允许 `health-motion.exe`。
- 方法二（手动）：在「Windows Defender 防火墙 → 高级设置 → 入站规则」新建规则，允许 UDP `53317` 与 TCP（首选 `18765`，若端口自动顺延则按界面显示的实际端口），或直接允许 `health-motion.exe` 全部入站（推荐，端口变了也不用改规则）。

> 仅需在**桌面所在电脑**放行入站；手机端作为客户端 / 推送方通常不需要额外放行。手机与桌面需处于**同一 WiFi / 子网**。

---

## 使用前准备

1. **安装 Android Platform-Tools**（含 `adb`），并把其 `platform-tools` 目录加入系统 `PATH`；或保持默认安装位置，程序会自动在常见路径查找 `adb.exe`。
2. **手机开启「无线调试」**（开发者选项内）。
3. **首次用 USB 激活**（仅需一次）：
   ```bash
   adb tcpip 5555
   ```
   之后拔掉线也能 WiFi 连接。
4. 记下手机的 WiFi IP（设置 → 关于手机 → 状态 → IP 地址）。

> 应用需要读取的是**调试版** App 的私有数据。如果是从应用商店安装的 release 版，可能无法通过 `run-as` 读取（程序会给出明确错误提示）。

---

## 构建与运行

需要 Rust 工具链（建议 stable）与 Windows + 显卡驱动（GPUI 走 wgpu/DirectX）。

项目使用 [`just`](https://github.com/casey/just) 作为任务运行器（类 `make`）：

```bash
just build              # 构建（debug）→ target/debug/health-motion.exe
just run                # 构建并运行
just test               # 运行数据层单元测试
just clean              # 清理 target/
just icon               # 重新生成应用图标（app.ico / tray.rgba / icon-256.png）
just release            # 优化构建 → target/release/health-motion.exe
just bump-version       # 把 Cargo.toml 的 patch 版本号 +1
just deploy-workshop    # PATCH +1 → release 构建 → 部署到 C:\workshop\health-motion-<版本>
just run-workshop       # 启动 C:\workshop 下版本号最新的那份（不重新构建）
```

也可以直接用 cargo：

```bash
cargo build
cargo run
cargo test
```

### deploy-workshop

与其他 Windows 应用（`slidetrace` / `aura` / `flowtary` / `taskinformer`）保持同一套约定：

1. **构建前**先推进 `Cargo.toml` 的 patch 版本号（`0.1.0 → 0.1.1`）——版本号是编译期常量，
   被 `winresource` 写进 PE 的 `FileVersion`。若「先构建、再 bump、再拷贝」，目录名会与
   exe 内嵌版本对不上，回头分不清哪个目录是哪个构建。
2. `cargo build --release`（`Cargo.lock` 里根包版本由 cargo 自行更新，不能用 `--locked`）。
3. 拷贝到 `C:\workshop\health-motion-<版本>\health-motion.exe`，随后自检：
   - exe 内嵌 `FileVersion` 必须等于目录名版本（纯读 PE 资源，不启动进程）；
   - exe 的 mtime 必须晚于 `Cargo.toml`，防止「压根没重新构建」就照旧拷贝。

二进制放在版本化目录，用户数据仍写在 `%LOCALAPPDATA%\health-motion\state.json`，
两者互不影响，替换构建不会动到数据。`C:\workshop` 已存在且当前用户可写，无需管理员权限。

部署脚本**只负责发布二进制与自检**，不碰注册表、不改端口、不调 `netsh`。版本化目录换路径后
的开机自启校正由程序启动时自己完成（见上文「端口冲突的程序内处理」）。

---

## 使用步骤

1. 启动应用。
2. 在顶部输入框填入手机 IP（如 `192.168.1.20`）；程序会记住上次填的地址。
3. 点击 **「连接并同步」**。
4. 切换左侧标签页查看：概览 / 训练 / 手环 / 日志 / **局域网**。
5. **局域网**标签页：点击「启动局域网服务」开启伴随服务器与发现；同一 WiFi 下的手机会出现在「已发现设备」列表中，点「拉取」即可主动拉取，或等待手机侧推送。若发现不到，可手动填入手机 IP:端口 后拉取。
6. 同步结果自动落盘，下次打开无需重新同步。

---

## 系统托盘与开机自启

- **托盘图标**：应用启动后在 Windows 通知区显示「深色圆角方块 + 心电波形」图标（与 exe 图标同一套图案，像素由 `assets/tray.rgba` 编译进二进制）。右键菜单包含：
  - **显示窗口 / 隐藏窗口**：切换主窗口（隐藏即最小化到任务栏）。
  - **立即同步**：无需打开窗口即可触发一次同步。
  - **退出**：真正退出应用并移除托盘图标。
- **开机自启**：界面右上角的 **「开机自启：开/关」** 按钮，点击即在注册表
  `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run` 下写入 / 删除
  `health-motion` 条目（值为当前 exe 完整路径）。开关状态在启动时按注册表实际值回显，
  避免界面与系统设置不一致。部署到新的版本化目录后，程序**启动时自己**检测该条目：若已开启
  且指向旧的 `C:\workshop\...` 路径，就重指到当前 exe（日志会记一条 `ok`）；不会主动开启
  自启，也不会改动指向其它位置的自定义路径。这一步不需要部署脚本或外部命令。

---

## 深色主题与应用图标

![应用图标](assets/icon-256.png)

**深色主题**：所有界面颜色集中在 `src/ui/theme.rs`（统一写 `rgb(theme::XXX)`），按
「窗口底 → 侧栏 / 顶栏 → 卡片 → 悬停」四层递进；状态色、图表色、输入框、日志都做了暗色适配。
GPUI 在 Windows 上按系统外观绘制原生标题栏，因此额外用 `src/dark_titlebar.rs` 调用
`DwmSetWindowAttribute(DWMWA_USE_IMMERSIVE_DARK_MODE)` 强制暗色，浅色系统下也不会顶一条亮标题栏。

**图标分三条独立链路，别混在一起**：

| 位置 | 资源 | 生效方式 | 谁在读 |
| --- | --- | --- | --- |
| exe 文件本身 | `assets/app.ico` | `build.rs` + `winresource` 编进 PE 资源 | 资源管理器、任务管理器、任务栏、Alt-Tab |
| 系统托盘 | `assets/tray.rgba`（32×32 原始 RGBA） | `include_bytes!` 编进二进制 | 运行时通知区 |
| 界面侧边栏 | `assets/icons/*.svg` | `src/ui/assets.rs` 内嵌为 GPUI `AssetSource` | 窗口里的 logo 与 5 个标签页 |

- `assets/app.ico` 由 `tools/make_icon.py` 用**纯 Python 标准库**绘制（不需要 Pillow）：深色圆角方块 + 青绿→蓝渐变心电波形，导出 16 / 24 / 32 / 48 / 64 / 128 / 256 七个尺寸（小尺寸 DIB、256 PNG）。
- 改图案后跑 `just icon`（或 `python tools/make_icon.py`）重新生成；`just release` / `just deploy-workshop` 会在构建前自动刷新，避免「改了绘制脚本、exe 里却还是旧图标」。
- exe 图标是**构建期静态资源**，运行期 API 改不了它。核验是否真内嵌：`python tools/verify_icon.py`（纯解析 PE 资源目录，列出 `RT_GROUP_ICON` / `RT_ICON` 条目与尺寸）。
- 侧边栏 SVG 由 GPUI 渲染成 alpha 遮罩后用 `text_color` 上色，选中态可直接换色；SVG 里画什么颜色无所谓，只取形状。

---

## 数据存储

- 位置：`%LOCALAPPDATA%/health-motion/state.json`
- 内容为归一化后的全部数据（JSON），**仅存于本机**。
- 该文件已被 `.gitignore` 排除，不会进入版本库。

---

## 支持的数据结构

### gymbuddy（`fitness_data.json`）
包裹在 `{ "app", "ts", "keys": { ... } }` 中：

| 模块 | 内容 |
| --- | --- |
| `fitness_records_v5.records` | 训练记录（动作 / 部位 / 组数 / 重量 / 休息 / 备注） |
| `fitness_notes_v1` | 笔记 |
| `fitness_hiit_v2.sessions` | HIIT 课程 |
| `fitness_stair_v2.sessions` | 爬楼 |

### 手环（DataStore protobuf，值为 CSV 字符串）
| 键 | 列 |
| --- | --- |
| `sleep_history` | `epochDay,totalMinutes,score,bedMinutes,wakeMinutes,deepMinutes,lightMinutes,remMinutes,awakeMinutes` |
| `heart_rate_series` | `atMillis,bpm` |
| `measure_history` | `bpm,finishedAtMillis,durationSec`（手环 BLE，**固定 3 列，别加列**） |
| `ppg_measure_history` | `bpm,finishedAtMillis,durationSec,quality`（手机闪光灯 PPG，独立 key） |
| `device_name` / `device_mac` | 普通字符串 |

> PPG 记录刻意另开一个 key：`measure_history` 的列数是跨端契约，给它追加一列来源
> 会让旧版解析把新记录整行丢掉。桌面端 `sources/shouhuan.rs` 读两个 key 后合并成
> 一条带 `source` 的时间线，UI 再逐条标注。

---

## 开发

```
src/
├── main.rs            # 入口：建窗口、初始化托盘、回填 IP 与自启状态
├── model.rs           # 归一化数据模型与去重合并
├── adb.rs             # WiFi ADB 传输层（查找 / 连接 / 拉文件）
├── datastore.rs       # 手写 protobuf 解码器（PreferenceMap）
├── autostart.rs       # 开机自启（注册表 Run 键读写，Windows only）
├── tray.rs            # 系统托盘（图标 / 菜单 / 跨线程调度主窗口）
├── lan.rs             # 局域网同步（UDP 组播发现 + HTTP 伴随服务器 + 拉取客户端）
├── sources/
│   ├── gymbuddy.rs    # 解析 fitness_data.json
│   └── shouhuan.rs    # 解析手环 DataStore CSV
├── store.rs           # 本地 JSON 持久化
├── sync.rs            # 同步编排（连接→拉取→解析→合并）
└── ui/
    ├── app.rs         # 主界面（侧栏 / 顶栏 / 图表 / 自启开关）
    ├── theme.rs       # 深色配色常量
    ├── assets.rs      # 内嵌 SVG 图标资源
    └── text_input.rs  # 可复用单行输入框
```
tools/
├── make_icon.py       # 生成 app.ico / tray.rgba / icon-256.png（纯标准库）
├── verify_icon.py     # 解析 PE 资源目录，核验 exe 内嵌图标
└── deploy_workshop.py # 版本自增 / 版本化部署 / PE 版本核对（只发布二进制）
build.rs                 # 构建期把 app.ico 与版本号写进 exe 资源
justfile                 # 任务运行器：build/run/clean/test/icon/release/bump-version/deploy-workshop/run-workshop

运行 `cargo test` 可验证数据解析、去重合并、同步合并与局域网快照归并逻辑。

---

## 隐私说明

- 所有数据**仅保存在本机** `%LOCALAPPDATA%/health-motion/state.json`，不会上传、分享或转发。
- 代码仓库不包含任何真实健康数据（已被 `.gitignore` 排除），也不包含个人用户名 / 路径等硬编码信息（`adb.exe` 路径按当前用户环境变量推断）。

---

## 已知限制

- 日志与「最近同步」时间使用 UTC，对中国用户会比本地时间早 8 小时（后续可引入本地时区）。
- 需要读取**调试版** App 的私有数据；release 版可能无法通过 `run-as` 读取。
- 主要在 Windows 上测试；GPUI 为跨平台框架，但当前面向 Windows 桌面使用。
- **托盘「隐藏窗口」** 调用的是 GPUI 的「最小化」（`minimize_window`），窗口仍会停留在任务栏；GPUI 0.2.2 未暴露真正隐藏窗口的 API，故未做「关闭即最小化到托盘」。
- `deploy-workshop` 每次会递增 patch 版本号并提交到版本化目录；旧目录不会自动清理，长期频繁部署会累积多份 exe。
