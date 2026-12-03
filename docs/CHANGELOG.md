# 变更记录

只记影响行为或结论的改动。真机验证的一手数字在 [VERIFICATION.md](VERIFICATION.md)，
未修的问题在 [KNOWN-ISSUES.md](KNOWN-ISSUES.md)。

## 2026-12-04

### 改动：仓库不再依赖 Python —— 图标生成改用 Rust，脚本改用 PowerShell

- 图标生成从 `tools/make_icon.py` 移到 `src/bin/make_icon.rs`（`cargo run --bin make_icon`）：
  渲染、PNG / DIB / ICO 编码全部用 Rust 实现（PNG 走 `flate2` 的 zlib 流，纯 Rust 后端、
  不需要 C 工具链）。**与原 Python 版逐像素完全一致**：16/24/32/48/64/128 的 DIB 条目与
  256 的 PNG 逐字节比对相同，`tray.rgba` 也字节相同；只有 PNG 的压缩字节不同
  （zlib 实现不同），视觉完全一样。
- 部署脚本 `tools/deploy_workshop.py` → `tools/deploy_workshop.ps1`（PowerShell），
  核验脚本 `tools/verify_icon.py` → `tools/verify_icon.ps1`：同样只读文件、不调系统 API，
  输出与原脚本一致（PE 资源目录解析、FileVersion 核对、PE 子系统核对、版本自增）。
- `justfile` 不再需要「挑一个能用的 Python 解释器」——Windows 上 `python` 常被 Microsoft
  Store 的应用执行别名占位，之前得绕一圈才跑得起来。现在机器上**没装 Python 也能完整走完
  发布链路**：图标 → bump → release 构建 → 部署 → 自检。
- 顺带修掉 `.gitignore` 里已无意义的 `__pycache__` / `*.pyc` 规则。
- 验证：`cargo test` 121 passed / 0 failed / 2 ignored（新增 6 条图标绘制与编码测试）。

### 修复：启动主界面不再弹出 cmd 黑框

- 根因：exe 没有声明 `#![windows_subsystem = "windows"]`，Rust 默认按**控制台子系统**链接。
  Windows 于是给每次启动（双击、开机自启的 `Run` 条目、托盘重启）都分配一个控制台，
  桌面上就多出一个黑框 cmd 窗口。
- `src/main.rs` 加上该属性：主程序不再持有控制台。
- 主程序没有控制台之后，从它启动的**控制台程序**（`netsh` / `powershell` / `adb`）会反过来
  **自己**开一个窗口——`adb` 每轮同步要跑好几次，闪得最凶。新增 `src/proc.rs`，
  统一给子进程加 `CREATE_NO_WINDOW`：只关窗口，管道与重定向照旧，行为不变。
- 顺带修「告警只往控制台打印、程序没有控制台就等于丢了」的问题：托盘创建失败、
  局域网服务启动失败、旧实例没退干净、桌面通知失败，现在都写进界面「同步日志」。
- 部署自检新增一条：exe 的 PE 子系统必须是 Windows GUI（值 2），不是就直接报错，
  防止以后又构建出「一启动就弹黑框」的产物。
- 顺带修两处会卡住发布链路的问题：
  - `justfile` 里的 `python` 调用改为自动挑选可用解释器（Windows 上 `python` 常被
    Microsoft Store 的「应用执行别名」占位，直接跑只会打印 "Python was not found"，
    `just deploy` 就卡在这一步）。
  - `report_push` 的测试之间共用进程级全局，并行跑会互相踩（一个测试的投递会把另一个
    测试正在断言的 `suppress_until` 清零，随机失败还会把全局锁搞成 poisoned）。
    现在用测试专用锁把这几个测试串起来。
- 验证：`cargo test` 115 passed / 0 failed / 2 ignored；部署到
  `C:\workshop\vigorhub-0.1.21\vigorhub.exe`，PE 子系统自检 = Windows GUI ✔，
  实机启动无控制台窗口（进程无 conhost 子进程），自启条目已重指到 0.1.21。

## 2026-11-19

### 新增：手机使用数据参与睡眠推算（起床 / 睡觉没在用手机）

- 手机 ActivityWatch 只有 `currentwindow` 桶，没有桌面那种 `afkstatus`，所以睡眠推算
  改为看手机应用使用事件之间的**夜间空档**：最后一次用手机 ≈ 入睡、早上第一次用手机 ≈ 起床，
  这段间隔就是「睡觉没在用手机的时间」。
- 每轮对手机端点额外回看 36 小时（游标增量只有最近几分钟，算不出整晚）；只认起点在
  18:00 后/凌晨 5:00 前、终点在 4:00–14:00、时长 3–16 小时的间隔，避免把白天手机
  放兜里的长间隔误判成睡眠；2 分钟内的应用切换缝隙会合并。
- `ScreenDay` 新增 `kind`（`afk` / `phone-idle`）；同一天两者都有时优先手机空档，
  电脑熄屏作兜底。旧 `state.json` 没有该键，空串按 `afk` 处理。
- 概览钟面内圈蓝弧现在会画手机推算区间，悬停显示如「手机未用 23:10 → 07:00 · 8.0 小时」。
- 验证：`cargo test` 116 passed / 0 failed / 2 ignored（新增 5 条手机空档与优先级测试）。

### 新增：用 ActivityWatch 屏幕活动推算入睡 / 醒来时间

- 手环睡眠不一定准，概览页的钟面现在会叠加一层屏幕推算：
  取当天最长的一段「人不在电脑前」（AW `afkstatus` 的 afk 段，3–16 小时），
  开始 ≈ 入睡、结束 ≈ 醒来；不限定钟点，适配非「晚上睡」的作息。
- 本机桌面 `aw-server`（`127.0.0.1:5600`）作为独立来源 `desktop-screen` 读取，
  只补屏幕熄灭区间，不重复累加使用时长（使用数据仍由 aw-qtui 全量推送）。
- 手环区间是薄荷色扇形；屏幕推算区间是同钟面内圈的蓝色细弧，悬停可分别看到两组时刻。
- 手环缺失的那晚，屏幕推算直接作为主扇形显示并标注「屏幕推算」。
- 模型新增 `ScreenDay`（某天最长的屏幕熄灭区间），按天合并只留最长的一段，
  重复拉取幂等；`afkstatus` 每轮都是全量读取，历史数据无需额外回补。

### 修复：防火墙按端口放行，换版本不再反复要 UAC

- 根因：版本化部署每次换 exe 路径，Windows 防火墙按程序路径的放行规则不继承，
  新版本监听 `18765` / UDP `53317` 时会再次弹「允许访问」，确认时需要管理员权限。
- 新增 `src/firewall.rs`：按端口写两条入站规则（TCP `18765-18780`、UDP `53317`，
  `profile=any`），与 exe 路径无关；加一次之后所有后续版本共用。
- 「设置」页新增「防火墙放行」一行：显示是否已放行，未放行时可点「放行（仅一次）」，
  用 `Start-Process -Verb RunAs` 拉起自身 `--install-firewall-rules` 特权实例，
  只跑 netsh 后退出（不启动界面、不碰数据）；不会在启动时自动弹 UAC。
- 启动检测到未放行时只在日志里提示一次，避免骚扰。

### 改版：概览页只保留图像

- 睡眠放最上面：最近几晚每晚一个 24 小时钟面，睡眠区间用薄荷色阴影扇形画出，
  跨天自动绕经午夜；不再用条形图，也不写评分与「近 N 天」。
  鼠标悬停时钟面高亮，并显示具体的入睡 → 醒来时刻与时长（平时不占视觉）。
- 新增训练部位日历（最近 26 周，每列一周）：胸 / 背 / 腿 / 腹 / 肩各一色，
  当天练过就按主要部位涂色，多部位时按 胸 > 背 > 腿 > 腹 > 肩 取第一个。
  顶部标月份、左侧标星期，格子里直接写日期，练过的那天颜色底 + 深色数字。
- 新增「上次训练」一行：各部位上次训练是「今天 / 昨天 / N 天前」。
- 主页去掉每晚睡眠明细表、训练 / 睡眠条形图与全部累计数字；明细仍在
  「手环数据」页与「数据图表 → 明细」视图里。

### 新增：「设置」页集中管理所有后台开关

- 侧栏新增「系统 → 设置」页：自动同步 / 局域网伴随服务 / 开机自启 /
  状态报告自动推送，每项一个总开关，关掉后落盘、重启仍保持关闭。
- 开关复用原有动作（`lan::set_auto_sync` / `lan::stop_server` /
  `autostart::disable` / `report_push::set_enabled`），没有另起一套状态；
  设置页只做入口，不改变各功能页原有行为。
- 补齐内嵌资源注册：`icons/report.svg` 此前未注册、状态报告页图标会加载失败；
  同时新增 `icons/settings.svg`。
- 修复 `src/report.rs` 缺失 `epoch_day_to_date` import 导致的编译错误，
  并去掉未使用的 `end_iso`，`cargo check` 恢复零警告。
- 验证：`cargo test` 107 passed / 0 failed / 2 ignored。

### 新增：状态报告推送（默认每 5 天一次，电脑 + 手机同时提醒）

- 新增 `src/report.rs`：把窗口内的睡眠 / 运动 / 心率 / 屏幕使用汇总成一份
  `StatusReport`（含一句结论与多行正文），纯函数、可单测。
- 新增 `src/report_push.rs`：后台调度线程每分钟判断一次是否到期，**默认间隔 5 天**
  （界面可改 3 / 5 / 7 / 14 天）；到点由主线程用最新数据生成报告并投递。
- 新增 `src/notify.rs`：Windows 侧弹系统 toast，用系统自带 PowerShell 调 WinRT
  （AUMID 借用已注册的 `Microsoft.Windows.PowerShell`，免注册 AppUserModelID），
  失败退回系统气泡提示。**不引入任何新依赖**。
- 新增跨端端点：`POST /api/health-motion/v1/report`（桌面 → 手机，收报告并弹通知）
  与 `GET /api/health-motion/v1/report`（桌面被拉取）。`health-motion` 是协议名，
  沿用旧值不改。
- **回执必须 echo `report_id`** 才算送达：只看 HTTP 200 会把「手机没实现该端点」
  误判成已送达，报告就再也不重投了。
- 手机不在线不会丢报告：没送达就留在待投队列，每小时重试一次直到送达；
  `report_pending_delivery` 落盘，进程中途被杀也能在下次启动补投。
- 界面新增「状态报告」页：间隔选择、开关、上次/下次推送时间、投递结果、
  报告正文、历史列表、「立即推送一次」。
- 验证：桌面端 106 项测试全过（含起本地 HTTP 服务冒充手机的端到端投递用例：
  报文能原样解析回同一份报告、回执能被正确认成已送达）；Windows toast 在本机
  真机弹出成功（`cargo test real_toast -- --ignored`）。
- 手机端（手环管家 / shouhuan）：`LanRelayServer` 支持 POST 并新增
  `relay/HttpRequestParser`（纯 Kotlin，可上 JVM 单测）+ `relay/StatusReportNotifier`
  （通知渠道、权限检查、按 `report_id` 去重）。JVM 门 12 项全过（新增 5 项解析测试）。

## 2026-11-09

### 装机：hub 0.1.5、aw-qtui 0.1.44、手环管家 2.1.1（vc20），lanpub 发布（19:24–19:36）

- `health-motion` 0.1.5 装到 `C:\workshop\health-motion-0.1.5\`，PID 176144，`:18765`，
  84 测试全过（1 ignored）。
- `aw-qtui` 0.1.44 装到 `c:\workshop\aw-qtui-0.1.44\`，PID 31716，对等端口 `:37644`，
  48 项 peer-selftest 全过；单实例交接成功。exe 的 VERSIONINFO 仍是 0.0.0，
  版本只认目录 + CMake + 产物时间。
- 手环管家 2.1.1 / vc20 覆盖安装到 OPPO：`0.0.0.0:34437` 监听、`relay-discovery`
  组播锁、每 2 秒 `phone` 宣告、hub 每 61 秒拉取，四条外部行为都是 LAN 态。
  升级后没在 logcat 里留下 mock→lan 迁移那一行（装包触发的自动拉起可能已跑过迁移，
  `logcat -c` 晚于它），所以只声明「升级后处于 LAN 态」，迁移分支仍由 7 个 JVM 测试覆盖。
- lanpub：`repo/com.mibandhub.app_20.apk`（15540861 字节，sha256 `703ac7b8…419eeb`，
  与 `dist/shouhuan.apk` 相同）；全仓库 22 个包 / 101 个构建，索引自检通过。
- 仍未做：清小米那条 `aw_cursors` 并删对应 usage 行后重拉已丢的 185 行（小米 ADB 没连上）。

### 验证：同步稳态复查与冷启动速度基准（18:41）

只读复查，不改代码、不重启窗口、不点手机 UI、不写 `state.json`。
当前只有「手环管家」一个 LAN 源（gymbuddy 自本地 18:03 起停止宣告），
数据条数与第四轮逐项相同；持久日志 193 次 `pull:192.168.x.x` + 7 次 push
全 ok、0 warn / 0 error，稳态节拍 57–61 秒。`adb devices` 里连上的
`***REMOVED***` 与 `***REMOVED***` 都不在组播宣告里，不影响 LAN 发现——
LAN 只认组播，`connected=false` 描述的只是 ADB 补充链路。

冷启动速度实测（独立脚本复刻启动路径，4 轮）：等首条宣告 0.51–1.17 秒、
全量快照 0.59–1.18 秒，**协议层首次同步 1.41–2.31 秒（均值 1.80）**；加上 hub 内
3 秒轮询，真实冷启动上界约 2–5 秒，与 OPPO 那轮真机「4 秒」吻合。
组播宣告周期 2.05 秒、单次传输秒级，与 LocalSend 同量级，**链路不慢**；
差别在后台 60 秒限频 + 3 秒轮询 + 离线重连不重置 `LAST_AUTO_PULL`，
属设计取舍不是性能缺陷。由此新增两条未修问题：
[KNOWN-ISSUES 第 14 条](KNOWN-ISSUES.md)（上线不立刻重拉，附两条可选优化，未获确认未动代码）、
第 15 条（200 条环形缓冲冲掉启动记录）。
一手数字、原始输出与复现脚本见
[evidence/2026-11-09-sync-timing/](evidence/2026-11-09-sync-timing/)，
过程见 [VERIFICATION.md 第五轮](VERIFICATION.md)。

### 修复：手机 AW 首轮只读一页就推进游标，导致永久丢数据

`src/aw.rs` 的 `EVENTS_LIMIT = 5000` 注释写的是「每个桶单次拉取的事件上限」，
但 aw-server 的 `limit` 只截**最新的一页**。手机 `aw-watcher-android-test` 桶有 50688 条事件，
近 30 天 11147 条，旧代码只读最新 5000 条却把游标推到 `events.iter().map(|e| e.id).max()`，
页外事件以后永远满足 `ev.id <= cursor`，再也拉不回来。真机对账：

| 项 | 手机真值 | hub 实得 | 差 |
| --- | --- | --- | --- |
| 行数 | 441 | 256 | 缺 185 |
| 天数 | 28 | 23 | 缺 5 天 |
| 秒数 | 258712 | 200318 | 缺 58394（16.2 小时） |

改法：

- 新增 `collect_pages` / `fetch_events_back_to` / `fetch_events_page`：按 `end`
  **闭区间**往回翻页，翻到游标（增量）或回溯边界（首轮 30 天）为止。
  `end` 的闭区间语义是实测的（aw-server-rust v0.14：传某条的 timestamp，那条自己也会回来）；
- 同毫秒并列事件按 `id` 去重。实测手机桶有 532 个重复 timestamp（最多 3 条并列）：
  用 `end - 1ms` 跳过会丢兄弟事件，不去重会把它们累加两次（`merge_usage` 是累加）；
- 撞页数上限（40 页 / 20 万条）或翻不动时返回 `complete=false`，调用方出一条 warn，
  点名来源、桶、读回条数——不静默当成同步完了；
- AFK 桶用同一套翻页，否则更早的 AFK 段缺席会让那段窗口事件裁不掉、时长被高估。

同时修掉「探测失败静默跳过」：手机没打开 ActivityWatch 时 5600 不监听
（`startServerTask` 全仓只有 `MainActivity.kt:169` 一个调用点），以前设备直接不入列、
日志里一个字都没有；现在 `phone_endpoint_result` 返回一条点名序列号、
说明原因并让用户去打开 App 的 warn。

新增 6 道纯函数/真机门（全量 **78 → 84 passed / 0 failed / 1 ignored**）：
`paging_reads_every_event_back_to_the_cursor`、`first_pull_pages_back_to_the_lookback_boundary`、
`same_millisecond_siblings_survive_the_inclusive_end_bound`、
`page_cap_reports_incomplete_instead_of_silently_truncating`、
`stalled_page_reports_incomplete_and_does_not_duplicate`、
`events_url_keeps_submillisecond_precision_and_escapes_plus`。
另加 `#[ignore]` 真机门 `real_device_paged_pull_covers_the_whole_lookback_window`：
真代码打真手机，硬门是「分页读回的近 30 天事件数 == 服务器真值」，本轮 11147 / 11147 GREEN，
单页 mutant 5000 RED。真机复拉 `pull_endpoint` 得 394 行 / 28 天 / 71.8 小时。

control + 两个单行 mutant（`0..max_pages`→`0..1`；`if seen.insert`→`if true || …`）
三臂结果：84/0 绿、79/5 红在预期 5 条、80/4 红（tie 用例报 `[4,5,5,6,7,7,8,8,9,10]` 双计）。
**修好的代码没装机**，已丢的 185 行要装机后清游标 + 清该来源 usage 行再重拉才能回来
（只清游标会双计）。详见
[evidence/2026-11-09-all-apps/paging-gate.txt](evidence/2026-11-09-all-apps/paging-gate.txt)。

### 验证：全 app 复测（含手机 ActivityWatch 首次跑通、gymbuddy 旧包名）

小米 23054RA19C 上四个相关包全部过了一遍。新增覆盖：`dev.pt123123.awandroid`
（手机 AW，链路跑通，同时暴露上面那个分页缺陷）、`com.gymbuddy`（vc149 旧包名，
没有 lansync 代码，监听表里确实没有它的端口）。手环管家复验 51877 B / 46 晚 / 1195 条心率 / 1 条测量。
gymbuddy 推送仍未验成，原因是「空库 + release + 非导出组件」三条一起堵死，不是链路；
`am start` 非导出 Activity 被 MIUI 拒（uid 2000），照原文记在
[KNOWN-ISSUES 第 2 条](KNOWN-ISSUES.md)。组播抓包确认三个设备都在正常宣告；
启动时见过一次 `sendto EPERM`，干净冷启动 14 秒内 0 次，判为瞬态不记缺陷。
详见 [evidence/2026-11-09-all-apps/](evidence/2026-11-09-all-apps/)。

### 新增：ActivityWatch 主机作为局域网数据源被发现并拉取

桌面端原来只把「非 desktop」的组播宣告当数据源，而 aw-qtui 只有推送半边
（`POST /push`），没有伴随服务、没有组播、没有设备身份。结果是：AW 数据能不能过来，
完全取决于 aw-qtui 里那个手填地址推没推成功；桌面端的「已发现设备」列表里看不到它，
顶栏「立即同步」和后台 60 秒自动拉取也都绕过它。

aw-qtui 那边补上了对称的另一半（`src/vigorhubpeer.h/.cpp`：`QTcpServer` 暴露
`/info` + `/snapshot`，`QUdpSocket` 每 2 秒往 `224.0.0.167:53317` 宣告）。桌面端这边配套改了三处：

- `DeviceInfo.device_type` 的取值注释从 `"desktop" | "phone"` 扩到 `"desktop" | "phone" | "aw"`。
  **`aw` 不能写成 `desktop`**：`peer_from_announce` 会把 `desktop` 宣告整条丢掉，因为另一台
  hub 的 `/snapshot` 明确回 `{"ok":false,"error":"snapshot not provided by desktop"}`，
  互拉只会每 60 秒刷一条失败日志。`aw` 是真的提供快照的数据源，所以放行。
- 发现过滤从 `run_discovery` 里的内联判断抽成纯函数 `peer_from_announce(text, src_ip)`，
  这样「哪些宣告该收、哪些该丢」能被单测直接打，而不是只能靠真起组播线程撞。
  排除条件没变（`desktop` + 自己的指纹），行为逐字节等价。
- 设备列表那一列原来直接打印协议值（`phone` / `aw`），改成 `Peer::device_type_label()`
  给人话：手机 / 电脑使用 / 健康运动；未知类型原样返回，以后加新种类至少看得见它自称什么。

**同机传输的关键约束**：aw-qtui 常常就跑在本机，源 IP 也是 `127.0.0.1`，唯一能把它和 hub
自己分开的是指纹。两边都用「主机名 + 用户名」FNV-1a 派生，所以命名空间前缀必须不同
（hub `health-motion|`，aw-qtui `aw-qtui|`），否则 hub 会把本机 AW 当成自己的环回宣告丢掉，
这条路直接断在发现阶段。契约由 `aw_fingerprint_namespace_differs_from_hub` 钉住，
aw-qtui 那一半由它的 `tools/vigorhubpeer_selftest.cpp` 独立算一遍 hub 口径来钉。

新增 8 道门（全量 **75 passed / 0 failed**）：

- `aw_announce_is_discovered_as_pullable_peer` / `phone_announce_is_still_discovered`：数据源要收。
- `desktop_announce_is_ignored_because_it_serves_no_snapshot` / `own_fingerprint_announce_is_ignored`
  / `malformed_announce_is_ignored`：该丢的仍丢。
- `aw_fingerprint_namespace_differs_from_hub`：同机同用户下两个指纹必须不相等。
- `pull_once_ingests_aw_snapshot_from_companion`：真起 `tiny_http` 服务冒充 AW 伴随服务，
  走真正的 `pull_once` 把快照拉回来，断言事件来源是 `pull:127.0.0.1`、使用聚合与游标都落进模型。
  这条覆盖的正是「桌面端主动拉本机/局域网 ActivityWatch 数据」那条路。
- `peer_device_type_label_is_human_readable_and_keeps_unknown_types`。

顺带修了一个自己引入的测试隔离缺陷：新测试和已有的 `push_event_carries_peer_ip` 都要
`set_sender` 换进程级全局 `LAN_TX`，并行跑时后者把前者的通道换掉，`try_recv` 拿到 `Closed`
（第一次跑 74 passed / 1 failed）。两条测试现在共用 `SENDER_LOCK` 串行化。

### 验证：aw-qtui 对等半边的门做完，并清掉我自己造成的数据污染

aw-qtui 侧 `just peer-selftest` 现在 **48 条 PASS / fail=0 / skip=0**（真起 TCP 服务、
真发真收组播，不是 mock），control + 两个 mutant 三臂 `GATE_PASS`：
逐字节相同的源码副本仍绿；把 `listen(QHostAddress::Any, 0)` 改成 `LocalHost` 的一行 mutant
红在 `listener is bound to Any` 与 `restart still binds Any`；把指纹种子改回 `health-motion|`
的一行 mutant 红在 `fingerprint differs from hub namespace`。两个 mutant 都红在预期那一条上。

三处夹具修正：

- **进程内非回环探测降级成 `[INFO]` 诊断**。自测进程连本机自己的 WLAN IPv4 会 5 秒超时
  （`state=0`），一度被当成「只绑了回环」的缺陷。决定性反证是运行中的真实 hub 自己的
  持久日志里有 `已合并来自 pull:192.168.x.x`——它跨进程从同一个地址拉到了自测起的对端。
  现在硬门改成 `peer.bindAddress() == QHostAddress::Any`（读 `listen()` 之后的真实 socket
  状态，不受防火墙影响），并另配一个只绑 `LocalHost` 的 `QTcpServer` 当 control，
  证明探测夹具本身是好的。
- **组播按指纹认领**。`53317` 是共享组，hub 与 LocalSend 都往这里宣告。第一版夹具拿
  「收到的第一个数据报」当自己的，量到的是别人的身份，5 条全红；改成按自己的指纹过滤、
  外来报文只计数之后才绿（本轮 `own=1 foreign=2`）。
- **真网络段改挂空 provider**。第一版在真起的服务上挂了假快照
  （`day=20000` / `app="自测"` / 游标 `{"bucket":"b","last_id":3}`），宣告一发，
  同机真实 hub 就发现并按 60 秒节拍真的来拉，把假游标并进了 `state.json`。
  使用聚合没脏（`day=20000` 被 `prune_usage` 的 180 天裁剪挡掉，前后都是 121 行、
  来源只有 `desktop`）。现在真网络各段一律用 `{"aw":{"app_usage":[],"cursors":[]}}`，
  假数据的逐字节断言只留在不联网的纯函数 `routeRequest` 段。

残留清理：hub 在跑时每 60 秒从内存重写盘，直接改盘会被覆盖，所以先备份、按 PID 停 165344、
用精确锚点删掉那一个数组元素（断言锚点只命中 1 次、其余每个顶层字段 JSON 相等、
游标条数正好少 1、回读与写入逐字节相等），再以 PID 170400 重启。重启后经过 4 轮以上
真实归并，`b` 没有回来。另一条 `{"bucket":"probe","last_id":1}` 在 OPPO 那轮的
baseline 与 final 里都存在，是本轮之前就有的，没动。

构建产物身份从字节回读：`build/awqtui.exe`（2548224 字节 / 14:34:43）里
`aw-qtui|`（UTF-16LE）在、`health-motion|` 不在，`/api/health-motion/v1/snapshot` 与
`224.0.0.167`（UTF-8）都在。`build-verify/` 那份是 2026-09-23 的旧产物，
`CMakeCache.txt` 记的源目录还是仓库搬家前的位置，构建会直接失败（**包装退出码仍报 0**），
本轮没动它，改用当前路径的 `build/`。

**两端都还没装机**，运行的仍是旧构建；装机要先点头，且 aw-qtui 版本号必须跟着 bump。
详见 [evidence/2026-11-09-aw-peer/](evidence/2026-11-09-aw-peer/)。

### 验证：小米 23054RA19C 上把手环上传跑通（MOCK 残留修复后复验，改动在 shouhuan 仓库）

KNOWN-ISSUES 第 1 条修完之后在真机上复验。装的是同号 debug 构建（vc19 / 2.1.0 没动），
本机构建产物与机内 `base.apk` 的 sha256 逐字符相等（`30dfeb49…808d`，23079509 字节）。

- 这台机器存的本来就是 `lan`：冷启动前 239 字节 prefs 无版本键，启动后 267 字节、
  `relay_schema_version=1`，其余每个键一个字节没动，也没有迁移日志（迁移只在原值是
  `mock` 时才打）。所以这一格证明不了翻转本身。
- 翻转另造一臂：拿这份**真实的** 239 字节只改 `relay_mode` 为 `mock`（240 字节，
  写入后回读 sha256 相等），冷启动后 logcat 打出
  `历史遗留的模拟中转已迁移为局域网中转（schema=1）`、伴随服务起在 `:38311`，
  prefs 变 267 字节且与自然迁移后的那份 `cmp` 逐字节相同。**这是注入夹具，不是天然遗留设备。**
- 一次性对照臂：`mock` + `schema=1`（268 字节）冷启动后 prefs 一个字节没动、无迁移日志、
  无服务启动日志，桌面 curl 该端口 `http_code=000` / 退出码 7。随后原样写回，现场恢复。
- 上传：手机每次冷启动自报端口都变（44103 → 38311 → 40497），桌面靠组播重新认端口，
  三次换端口后都拉到了。手机 `/snapshot` 51877 字节，睡眠 46 / 心率 1195 / 测量 1
  与桌面 `state.json` 逐项相等，06:35–06:50 共 14 次成功拉取条数一条没涨。

JVM 门 `RelayMockToLanMigrationTest` 7 条走生产读取路径 `relayConfigFrom`；
control 副本逐字节相同仍 7/0，一行 mutant 红在 3 条预期用例上 → `GATE_PASS`。

没覆盖：App 级主动推送（全部成功记录都是 `pull:`，没有一条 `push:`）；
蓝牙权限 `granted=false` 所以没有新采集；MIUI 后台冻结未测。
详见 [evidence/2026-11-09-xiaomi/](evidence/2026-11-09-xiaomi/)。

### 修复：push 日志带来源地址

`src/lan.rs::handle_request` 原来把推送来源硬编成 `"push"`。本机 aw-qtui relay 也从
127.0.0.1 推同一个端点，于是「手机上传」和「桌面 AW 上传」在日志里完全同形。
本次 OPPO 实测就是靠 5 分钟节拍反推才把当天 6 条 push 分开的——这不该是排查手段。

改成 `push_source(req.remote_addr())` → `push:<对端IP>`，与拉取侧已有的 `pull:<IP>` 对称；
拿不到对端地址时回落成 `"push"`。日志文案随之变成 `已合并来自 push:192.168.x.x 的数据`。

新增两道门：

- `push_source_labels_peer_ip`：纯函数，手机 IP / 本机 relay IP / `None` 三种输入。
- `push_event_carries_peer_ip`：起真 `tiny_http` 服务 + 真 TCP 客户端，走一遍
  `handle_request`，断言通道里收到的 `SnapshotReceived.source` 带 IP。

门做过 control + mutant 两臂：逐字节相同的副本 3 绿；只把 304 行改回 `source: "push".into()`，
红的恰好是 `push_event_carries_peer_ip`（`left:"push" / right:"push:127.0.0.1"`），另两条仍绿。
证据与收尾踩到的共享 `target` 坑都在
[evidence/2026-11-09-oppo/mutant-gate.txt](evidence/2026-11-09-oppo/mutant-gate.txt)。

全量测试 **67 passed / 0 failed**（`cargo clean -p health-motion` 后重编，
产物 mtime `2026-11-09 12:59:27 +0800`、sha256 `aec8c7b9…68c6`）。

### 文档：接入现状按实测改写

- 新增 `docs/VERIFICATION.md`：OPPO PHZ110 上的验证矩阵、逐项条数对照、字段级回读、
  手机→桌面重放、ColorOS 冻结两臂、LocalSend 同绑 53317 共存、复现命令与证据清单。
- 新增 `docs/KNOWN-ISSUES.md`：9 条问题按「手机 App 侧 / 桌面端 / 环境限制 / 文档」分组，
  每条带一手证据、根因与建议修法。主要阻塞项是手环 App 的 MOCK 模式跨升级残留（在 `shouhuan` 仓库）。
- `README.md` 的「手机端接入现状」段落重写：原文写「两端都已按本契约接入」「默认 LAN 模式，
  冷启动即启动」，实测证明这在存过 `"mock"` 的老设备上不成立；2026-11-07 小米那次验证
  也不能替其他设备背书。同时把过期的单元测试数（27 行写 62、439 行写 52）统一改成 67。

### 隐私：原始取证数据隔离

`docs/evidence/**/raw/` 加进 `.gitignore`。完整健康快照、桌面 `state.json`、
无障碍树原件都移到 `raw/`，只留本地；入库的是脱敏后的条数与诊断输出
（BLE MAC、本机用户路径、WifiScoreCard base64 串已替换）。
15 MB 的装机 APK 不入库，换成 `mibandhub-apk-dex.txt`（sha256 + 字节数 + dex 命中数）。

### 本轮没有动的

手环 MOCK 迁移、自动拉取失败的静默分支、日志 UTC 时间戳——都在 `KNOWN-ISSUES.md` 里记着，
前两条要改手机仓库或涉及界面行为，第三条会改变已有日志的可比性，都没有顺手改。
也没有重新构建装机任何 APK，没有提交或推送。