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
- 🧪 内置 18 个单元测试覆盖数据解析与去重逻辑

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

```bash
cargo build          # 产出 target/debug/health-motion.exe
cargo run            # 直接运行
cargo test           # 运行数据层单元测试
```

---

## 使用步骤

1. 启动应用。
2. 在顶部输入框填入手机 IP（如 `192.168.1.20`）；程序会记住上次填的地址。
3. 点击 **「连接并同步」**。
4. 切换左侧标签页查看：概览 / 训练 / 手环 / 日志。
5. 同步结果自动落盘，下次打开无需重新同步。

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
| `measure_history` | `bpm,finishedAtMillis,durationSec` |
| `device_name` / `device_mac` | 普通字符串 |

---

## 开发

```
src/
├── main.rs            # 入口：建窗口、绑定按键、回填 IP
├── model.rs           # 归一化数据模型与去重合并
├── adb.rs             # WiFi ADB 传输层（查找 / 连接 / 拉文件）
├── datastore.rs       # 手写 protobuf 解码器（PreferenceMap）
├── sources/
│   ├── gymbuddy.rs    # 解析 fitness_data.json
│   └── shouhuan.rs    # 解析手环 DataStore CSV
├── store.rs           # 本地 JSON 持久化
├── sync.rs            # 同步编排（连接→拉取→解析→合并）
└── ui/
    ├── app.rs         # 主界面（侧栏 / 顶栏 / 图表）
    └── text_input.rs  # 可复用单行输入框
```

运行 `cargo test` 可验证数据解析、去重合并与同步合并逻辑。

---

## 隐私说明

- 所有数据**仅保存在本机** `%LOCALAPPDATA%/health-motion/state.json`，不会上传、分享或转发。
- 代码仓库不包含任何真实健康数据（已被 `.gitignore` 排除），也不包含个人用户名 / 路径等硬编码信息（`adb.exe` 路径按当前用户环境变量推断）。

---

## 已知限制

- 日志与「最近同步」时间使用 UTC，对中国用户会比本地时间早 8 小时（后续可引入本地时区）。
- 需要读取**调试版** App 的私有数据；release 版可能无法通过 `run-as` 读取。
- 主要在 Windows 上测试；GPUI 为跨平台框架，但当前面向 Windows 桌面使用。
