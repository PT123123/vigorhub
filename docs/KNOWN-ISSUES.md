# 已知问题与限制

按「谁能修」分组。每条都带实测证据，证据文件在 [evidence/](evidence/)，
验证过程见 [VERIFICATION.md](VERIFICATION.md)。

## 手机 App 侧（需要在对应仓库改 + 重新装机）

### 1. 手环 App 的「模拟中转」跨升级残留，默认 LAN 对老设备无效 —— 已修

**状态：已在 `shouhuan` 仓库修复并装机验证（2026-11-09）。**

原缺陷在 `shouhuan/app/src/main/java/com/mibandhub/app/relay/RelayPrefs.kt`：

```kotlin
mode = if (p[Keys.MODE] == "mock") RelayMode.MOCK else RelayMode.LAN,
```

「默认 LAN」只在 DataStore 里**没存过这个键**时成立。任何早期跑过模拟中转的设备，
`"mock"` 会一直继承下去，升级多少次都不会变。后果是 `RelayRepository.onConfigChanged()`
走进 `else` 分支调 `LanRelayServer.stop()`：不监听、不宣告、不触网，
桌面端既发现不了它也拉不到它，而 App 界面上一切看着正常（总开关还是开的）。

OPPO PHZ110 就是这个情况（`firstInstallTime=2026-01-01`，现装 2.1.0/vc19）。
三条独立证据：uid 10502 无任何 TCP 监听、`dumpsys wifi` 无 `relay-discovery` 组播锁、
logcat 无 `LanRelayServer` 输出；无障碍读屏确认界面停在「当前为模拟中转」、
节点指纹 `MOCK·F0:9A:3C:…:D1`。装机 APK 的 classes3.dex 里 relay 类命中 29 处，
所以不是没打包进去。

**修法**：加 `relay_schema_version` 版本键 + 一条 `DataMigration`
（`RelayMockToLanMigration`，`RELAY_SCHEMA_VERSION = 1`）。版本键落后时跑一次，
把 `relay_mode` 写成 `lan` 并盖满版本键；此后用户在当前版本里主动选回模拟会被保留，
不会下次启动又被拽回来。读取侧的判断抽成纯函数 `relayConfigFrom(p)`，
让门走**生产读取路径**而不是在测试里复刻一遍。

**验证**（详见 [evidence/2026-11-09-xiaomi/](evidence/2026-11-09-xiaomi/)）：

- JVM 门 `RelayMockToLanMigrationTest` 7 条，control 副本逐字节相同仍 7/0；
  把迁移里的 `"lan"` 改回 `"mock"` 的一行 mutant 红在 3 条预期用例上 → `GATE_PASS`。
- 小米 23054RA19C / Android 15 装新构建（vc19 不变，debug 包，机内 `base.apk` 的 sha256
  与本机构建产物逐字符相等），桌面端每 60 秒 `pull:192.168.x.x` 成功，
  睡眠 46 / 心率 1195 / 测量 1 与手机 `/snapshot` 逐项相等，14 次拉取条数一条没涨。
- 翻转本身在真机上用**注入夹具**证的：拿这台机器真实的 239 字节 prefs 只改 `relay_mode`
  为 `mock`（240 字节，回读 sha256 相等），冷启动后 logcat 打出
  `历史遗留的模拟中转已迁移为局域网中转（schema=1）`、服务于 `:38311` 起来，
  prefs 变成 267 字节且与自然迁移后的那份 `cmp` 逐字节相同。
- 一次性另有一臂：`mock` + `schema=1`（268 字节）冷启动后 prefs 一个字节没动、
  无迁移日志、无服务启动日志，桌面 curl 该端口 `http_code=000` / 退出码 7。
  随后原样写回 `lan + schema=1`，现场恢复。

**仍要注意**：修复要重新构建并安装 APK 才在设备上生效。天然遗留设备上的翻转只有
OPPO 那一例（当时是发现问题，不是验证修复）；修复后的翻转证据来自注入夹具 + JVM mutant 门。
2026-11-09 19:24 已把 2.1.1 / vc20 release 覆盖装到这台 OPPO：升级后
`0.0.0.0:34437` 监听、`relay-discovery` 组播锁、每 2 秒 `phone` 宣告、hub 每 61 秒拉取，
四条外部行为都是 LAN 态。但升级后首次启动的 logcat 里没有迁移那一行——
装包触发的自动拉起可能已先把迁移跑掉，而取证用的 `logcat -c` 在 5 分钟后；
release 读不到 `relay.preferences_pb`，这一点无法事后确认。见
[evidence/2026-11-09-deploy/](evidence/2026-11-09-deploy/)。
用户手动绕过仍然有效：进「中转」页往下滚，把「模式」切到「局域网中转」
（选择器在 `RelayScreen.kt:267`，在折叠区下方）。

### 2. gymbuddy 的 App 级主动推送尚未在真机观测到

**状态：未验证，不是已知坏。**

推送只由 `NativeDataStore.writeSnapshot()` 成功后的 `onDataChanged()` 触发
（3 秒去抖 + 60 秒最小间隔），或设置页「立即同步」。本次不点 UI，
manifest 里的 receiver 又全是 `exported="false"`，没法从 adb 造一次真实数据变更。

已经验过的部分：手机→桌面网络方向通（手机 shell 直接 GET 到 200）、
桌面端点能解析 App 产出的真实快照并幂等归并（从手机重放 136461 字节 → `{"ok":true}`，
条数不变）。缺的只是「App 自己的客户端真的发了一次」这一格。

补法：在 App 里记一条训练，或点一次设置页的「立即同步」，
然后看 logcat 的 `LanSyncManager: 推送结果：…` 与桌面端日志的 `已合并来自 push:<手机IP>`。

**2026-11-09 追加（小米 23054RA19C 全 app 复测）**：还是没验成，但原因查清了，
不是链路问题，是这台机器上三条一起堵死：

1. 手机上的 gymbuddy 数据是空的——`GET /snapshot` 回来 72 字节，
   `{"gym":{"records":[],"notes":[],"hiit_sessions":[],"stair_sessions":[]}}`。
2. 所有写数据的路径都在 UI 点击里；空库上「加载时归一化」（`learnHistory`、
   过期 `restEndAt` 清理）全部返回 false，一次写入都不会发生。
3. 想走 App 自己的锁屏闹钟入口（`open_set_detail` extra，正常由 `AlarmActivity` 发）被系统拒：
   `NativeWorkoutActivity` 不导出，shell（uid 2000）起不来——
   `SecurityException: Permission Denial: starting Intent { ... } from null (pid=29765, uid=2000) not exported from uid 10273`。
   装机包又是 release（`run-as` 被拒）。所以**不动 UI、不伪造训练记录的前提下确实没有写入入口**。

传输层修复有静态证据：vc164 装机 APK 里回读到 `usesCleartextTraffic="true"`
（vc162 上的真机报错是 `Cleartext HTTP traffic to 192.168.x.x not permitted`）。
但**没有一条真机 push 记录**。详见 [evidence/2026-11-09-all-apps/](evidence/2026-11-09-all-apps/)。

## 桌面端（本仓库）

### 3. push 日志不带来源地址 —— 已修

`src/lan.rs::handle_request` 原来把来源硬编成 `"push"`。本机 aw-qtui relay 也从
127.0.0.1 推同一个端点，于是日志里「手机上传」和「桌面 AW 上传」长得一模一样。
本次验证就是靠 5 分钟节拍反推才把 6 条 push 分开的，这不该是排查手段。

现在改成 `push_source(req.remote_addr())` → `push:<对端IP>`，与拉取侧的
`pull:<IP>` 对称。加了两道门：`push_source_labels_peer_ip`（纯函数）和
`push_event_carries_peer_ip`（真 socket 走一遍 `handle_request`）。
门做过 control + mutant 两臂：逐字节相同的副本 3 绿；只改回那一行，
红的正是 `push_event_carries_peer_ip`，断言 `left:"push" / right:"push:127.0.0.1"`。
见 `evidence/2026-11-09-oppo/mutant-gate.txt`。

### 4. 自动拉取失败完全静默，设备被冻住时界面看不出原因

**状态：未修，诊断缺口。**

`pull_once(..., quiet=true)` 在后台自动同步里失败不写日志（这是对的，否则手机没开
LAN 服务时会刷屏）。但副作用是：手机被 ColorOS 冻住、App 被杀、WiFi 换了网段，
在界面上全都表现为「就是不同步」，没有任何可区分的信息。

本次实测的空档很典型：成功拉取集中在 UTC 04:15:56–04:16:56 与 04:24:48–04:29:49，
中间 7 分钟一条都没有，正好是 gymbuddy 被冻住的那段。

建议：在「局域网」页给每台设备记住「上次拉取时刻 + 上次结果」，
连续失败 N 次就把原因摊开（超时 / 连接被拒 / 解析失败要分开说），
而不是继续静默。超时尤其要提示「App 可能在后台被系统冻结，打开一次 App 即可恢复」。

### 5. 日志时间戳是 UTC，本地是 UTC+8

**状态：未修。**

`src/model.rs::now_string()` 直接把 Unix 秒格式化成 UTC 月日时分秒，注释写「展示用，足够」。
实际排查时这很坑：本次桌面端 12:07:59 启动，日志写的是 `04:08:08`，
第一眼看着像八小时前的旧记录。手机 logcat 又是本地时间，两边对不上。

建议要么换本地时间，要么在日志里显式标 `UTC`。

## 环境限制（改代码解决不了）

### 6. ColorOS 后台冻结会让拉取超时、组播被过滤

OPPO 的 `OplusHansFreezeMonitor` 在 App 退后台约 6 秒后冻结进程。两臂实测同一端口 39181：

| | 前台 | 退后台 |
| --- | --- | --- |
| `GET /info` | 200 / 110 B | 超时 8012 ms |
| 组播锁 | `Active {10596=1}` | `Inactive {10596=1}` |

机制日志：

```
OplusHansFreezeMonitor: onUidFrozenChanged success + uid = 10596, frozen = true
WifiMulticastLockManager: all multicase uid frozen  start filter multicase
```

进程还在、端口还挂在 `/proc/net/tcp6` 监听表里，但 `accept()` 不再运行，
所以表现是**超时而不是拒绝连接**——光看监听表会误判成「服务正常」。

缓解方向：手机侧挂前台服务保活（gymbuddy 已有 `CountdownService` 的
`specialUse` 前台服务类型可参考），或用户在系统电池设置里给这两个 App 放开后台冻结。
桌面侧至少要把这种情况显式报出来（见第 4 条）。

### 7. release 包 `run-as` 被拒，ADB 补充链路在这台设备上不可用

```
run-as: package not debuggable: com.pt123123.gymbuddy
run-as: package not debuggable: com.mibandhub.app
```

OPPO 上两个 App 装机包都是 `flags=0x0`。README 里「WiFi ADB 读私有数据」那条路要 debug 包才走得通。
那轮全部结论都来自 LAN 链路，没有一条依赖 ADB 读数据。

**2026-11-09 更新**：小米 23054RA19C 上为了验迁移装了同号 debug 构建，
`flags=[ DEBUGGABLE HAS_CODE ALLOW_CLEAR_USER_DATA ]`，`run-as` 可用，
于是中转配置能直接读盘取证（见 [evidence/2026-11-09-xiaomi/](evidence/2026-11-09-xiaomi/)）。
读二进制必须用 `adb exec-out`，`adb shell` 会把 `0x0a` 翻成 `0x0d 0x0a`
（239 字节的 prefs 被读成 256 字节，看起来像文件变大了）。
OPPO 上仍是 release，这条限制在那台机器上依旧成立。

### 8. 手机 ActivityWatch：OPPO 上没装，小米上跑通但服务器只在主界面活着

**2026-11-09 更新：小米 23054RA19C 上装了 `dev.pt123123.awandroid`，链路已跑通。**

`adb forward tcp:35600 tcp:5600` 之后桌面按 5 分钟节拍拉到使用数据，
来源标成 adb 序列号（`***REMOVED***`），游标键 `***REMOVED***|aw-watcher-android-test`。
拉取路径同时也暴露并修掉了一个丢数据缺陷，见第 13 条。

一条代码层的生命周期限制：内嵌 `aw-server-plus` 的 `startServerTask` 全仓只有
`MainActivity.kt:169`（`onCreate`）一个调用点，没有 `stopServer`、没有前台服务。
所以**手机 ActivityWatch 没打开时 5600 根本不监听**，桌面探测会跳过这台设备。
以前这里是静默跳过，现在出一条点名序列号、让用户去打开 App 的 warn。
「进程活着但零监听」那个状态没能真机复现（MIUI 拦广播启动后台进程），
所以这条只有代码证据 + 观测一致，不是复现实验。

OPPO 上仍未安装这个包，那条限制在那台机器上依旧成立。

## 文档本身的问题

### 9. README 的接入现状段落过于乐观

README 写「两端都已按本契约接入」「开箱即会组播宣告」。第 1 条证明这在老设备上不成立：
存过 `"mock"` 的设备升级后依然不触网。而且 README 引用的端到端验证是 2026-11-07
在小米 23054RA19C 上做的，不能替其他设备背书——本次 OPPO 上手环就是不通的。

已按实测改写，见 README 的「手机端接入现状」段落。第 1 条修复装机后，小米那一段已重写为
「通」，OPPO 那一段仍保留「不通」的原始观测——两台机器不能互相背书。

## ActivityWatch 对等链路（2026-11-09 新增）

### 10. AW 对等能力已实现并钉门，0.1.44 / 0.1.5 已装机

**状态：两端已装机，正在组播里互通；第二台 AW 主机仍没验。**

aw-qtui 新增 `VigorHubPeer`（`device_type="aw"` 的组播宣告 + `/info` + `/snapshot`），
本仓库把发现过滤抽成 `peer_from_announce` 并加了 8 条门（`cargo test` 75/0）。
aw-qtui 侧 `just peer-selftest` 48 条 PASS / fail=0 / skip=0，control + 两个 mutant 三臂
`GATE_PASS`。全过程与一手数字见 [evidence/2026-11-09-aw-peer/](evidence/2026-11-09-aw-peer/)。

2026-11-09 已装机：`aw-qtui` 0.1.44（PID 31716，对等端口 `:37644`）与
`health-motion` 0.1.5（PID 176144，`:18765`）。组播里能同时看到本机的
`desktop` 与 `aw` 两条宣告，hub 每 60 秒拉 aw 对端；本机这条路径已通。
仍未验的是**另一台电脑的 AW**（多主机来源标识 `vigorhub/sourceLabel` 没在第二台主机上跑过）。

装机要注意：aw-qtui 的版本号必须跟着 bump。新旧内部版本相同时单实例仲裁走同版本分支，
交接会无声失败（justfile `bump-version` 的注释写了原因）。

### 11. 同机 AW 对端的指纹命名空间是硬契约，撞了就整条不通

**状态：已钉门，但这是跨仓库的隐式约束，改一边就会坏。**

hub 的 `our_fingerprint()` 用 `health-motion|{主机名}|{用户名}` 派生，
aw-qtui 的 `VigorHubPeer::fingerprint()` 必须用 `aw-qtui|{主机名}|{用户名}`。
两者常跑在同一台机器同一个用户下，指纹若相等，hub 会把本机 AW 当成自己的环回宣告丢掉，
「本机传输」这条最常见的路径反而整条不通。

两边各自钉了门：本仓库 `aw_fingerprint_namespace_differs_from_hub`（本地独立重算两套 FNV），
aw-qtui 自测里 `hubStyleFingerprint()` 独立重算 hub 那一套再断言不相等，
并且 mutant 臂把种子改回 `health-motion|` 之后确实红在这一条上。
**任何一边改指纹派生方式，都要同时改另一边的门。**

### 12. 进程内连本机自己的非回环 IPv4 会超时，别拿它判「只绑了回环」

**状态：环境限制，已把判据换成可判定的硬门。**

自测进程用 `QTcpSocket` 连本机 WLAN IPv4 上的自家监听，5 秒超时（`state=0`），
虚拟网卡那条也一样。但**跨进程**的真实 hub 从同一个地址拉得到（它的日志里有
`pull:192.168.x.x`），`curl` 也通。防火墙没查出所以然：WLAN 是 Public 配置，
但已有两条针对该 exe 路径的 Enabled Inbound Allow 规则。

所以「监听是不是 localhost-only」不能靠进程内探测判。现在用
`peer.bindAddress() == QHostAddress::Any`（读 `listen()` 之后的真实 socket 状态）当硬门，
进程内探测只打印 `[INFO]`，并另配一个只绑 `LocalHost` 的 `QTcpServer` 当 control
证明探测夹具本身是好的。mutant 臂把 `Any` 改成 `LocalHost` 之后硬门确实红。

### 13. 手机 AW 首轮只读最新 5000 条事件，游标却推到 max id —— 已修并装机，历史欠账未补

**状态：`src/aw.rs` 的修复随 hub 0.1.5 装机运行；已丢的 185 行还没重拉。**

原代码 `const EVENTS_LIMIT: usize = 5000` 把「一页」当成「一整个窗口」：
aw-server 的 `limit` 只截**最新的一页**，而代码随后把游标推到
`events.iter().map(|e| e.id).max()`，页外事件以后永远满足 `ev.id <= cursor`，
再也拉不回来。手机 `aw-watcher-android-test` 桶 50688 条、近 30 天 11147 条，
实测缺 **185 行 / 5 整天 / 58394 秒（16.2 小时）**。

修法：按 `end` 闭区间往回翻页（实测 aw-server-rust v0.14 的 `end` 是闭区间），
按 id 去重（同毫秒并列事件实测有 532 组，减 1ms 跳过会丢兄弟、不去重会双计），
撞 40 页上限时返回 `complete=false` 并出 warn。AFK 桶同口径。
门：control 84/0；单页 mutant 79/5；去重 mutant 80/4；真机门真值 11147 / 分页 11147，
真机 + 单页 mutant 5000 且 RED。见
[evidence/2026-11-09-all-apps/paging-gate.txt](evidence/2026-11-09-all-apps/paging-gate.txt)。

**已丢的 185 行不会自动回来。** 0.1.5 已装机，但要补这段历史必须同时做两件事：

1. 删掉 `aw_cursors` 里 `***REMOVED***|aw-watcher-android-test` 那一条；
2. 删掉 `usage` 里该来源（`source` 不是 `desktop`）的全部行。

只做第 1 步会双计——`merge_usage` 是**累加**，重拉会把已经在库里的 256 行再加一遍。
这两步要动真数据，且 hub 每 60 秒从内存重写盘，直接改盘会被覆盖，
所以必须按 PID 停进程、改完再起（流程参考 `evidence/2026-11-09-aw-peer/README.md`
里那次清理探针污染的做法）。

## 同步节拍与可观测性（2026-11-09 18:41 复查新增）

全过程与一手数字见 [VERIFICATION.md 第五轮](VERIFICATION.md) 与
[evidence/2026-11-09-sync-timing/](evidence/2026-11-09-sync-timing/)。
这一轮是只读探测，**没有改任何代码，也没有重启窗口或写数据**。

### 14. 设备「离线→在线」不会立刻重拉，最坏等 60 秒

**状态：未修，设计取舍带来的体感缺口（不是同步故障）。**

`start_auto_sync` 用 `LAST_AUTO_PULL`（按 fingerprint 记时刻）+
`AUTO_PULL_INTERVAL_SECS=60` 给后台拉取限频，这是必要的——组播每 2 秒刷新一次
`last_seen`，不能每次刷新都拉一遍 51,877 字节的快照。但 `upsert_peer` 只更新
`last_seen / ip / port / alias / device_type`，**不重置 `LAST_AUTO_PULL`**。
后果：手机短暂断网、App 退后台再回来，若距上次成功拉取不足 60 秒，不会触发立即重拉；
叠加 `pull_once(..., quiet=true)` 失败不写日志（第 4 条），界面上表现为「连上了但没同步」。
LocalSend 是事件驱动、一上线即可见，两者体感不同。

18:41 实测把「链路慢」这个解释排除了：宣告周期 2.05 秒、单次全量拉取 0.59–1.18 秒、
协议层首次同步 1.41–2.31 秒（均值 1.80），真实冷启动上界 2–5 秒、历史真机 4 秒；
而稳态日志固定 57–61 秒一次。**慢的是节流策略，不是发现或传输。**

建议（未获确认，未改代码）：

1. `upsert_peer` 检测到 `last_seen` 断档超过 `PEER_ONLINE_SECS=30` 时，
   清掉该 fingerprint 的 `LAST_AUTO_PULL`，让重新上线的设备立刻拉一次；
2. 把 auto_sync 的 3 秒轮询缩到 0.5–1 秒（有 60 秒限频兜底，不增加拉取次数）。

两条都做完首次同步可压到约 2 秒。用户想立刻同步已有现成入口：顶栏「立即同步」/
托盘菜单走 `request_pull_all`，绕过限频。

### 15. 持久日志只有 200 条环形缓冲，启动记录会被冲掉

**状态：未修，诊断缺口（与第 4 条同源）。**

`state.json` 的 `log` 上限 200 条；按当前 60 秒节拍 + 5 分钟 push，约 100 分钟就会把
启动那一刻的记录冲掉。18:41 复查时进程 14:39:40 启动、日志最早只到 16:45，
所以「这次冷启动首次同步耗时」无法从现存日志直接读出，只能靠协议层实测 + 代码路径 +
第一轮 OPPO 的 4 秒真机证据补齐。想精确测必须重启 hub 并立刻读盘。

建议：把「服务启动 / 端口确定 / 首次发现 / 首次拉取」单独落一份带时间戳的追加式日志，
或提高容量并落盘为文件，别只靠内存里的环形缓冲。顺带一提，日志时间戳仍是 UTC
（第 5 条），排查跨端时序时两边差 8 小时。