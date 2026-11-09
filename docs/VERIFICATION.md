# 局域网上传链路真机验证

本文覆盖 2026-11-09 的五轮工作，按时间顺序：

1. **OPPO PHZ110（Android 16）**——发现问题的一轮。证据在
   [evidence/2026-11-09-oppo/](evidence/2026-11-09-oppo/)。
   结论：**gymbuddy 能上传，手环 App 在这台设备上不能**——它的中转模式停在「模拟中转」，
   根本不触网。桌面端自己的接收、归并、去重都是好的。
2. **小米 23054RA19C（Android 15）**——修掉手环 MOCK 残留之后装机复验的一轮。证据在
   [evidence/2026-11-09-xiaomi/](evidence/2026-11-09-xiaomi/)。结论：**上传跑通**，
   桌面每 60 秒拉一次，46 晚睡眠 / 1195 条心率 / 1 条测量与手机快照逐项相等，14 次拉取条数不涨。
3. **ActivityWatch 主机对等链路**——给 aw-qtui 补「被发现 / 被拉取」半边，桌面端接受
   `device_type="aw"`。证据在 [evidence/2026-11-09-aw-peer/](evidence/2026-11-09-aw-peer/)。
   结论：**代码与门都完成，两端都还没装机**。
4. **全 app 复测**——小米上四个相关包逐个过，手机 ActivityWatch 首次跑通并暴露
   AW 分页截断缺陷。证据在 [evidence/2026-11-09-all-apps/](evidence/2026-11-09-all-apps/)。
   结论：**拉取链路通，gymbuddy 的 App 级 push 仍没验成**。
5. **同步稳态复查与冷启动速度基准（18:41）**——只读探测，量「刚启动时的同步速度」
   并与 LocalSend 对照。证据在
   [evidence/2026-11-09-sync-timing/](evidence/2026-11-09-sync-timing/)。
   结论：**同步健康、首次同步 2–5 秒符合预期；慢的是 60 秒节流不是链路**。

下面「环境 / 验证矩阵 / 各链路小节」讲的是第 1 轮 OPPO；第 2–5 轮各自有独立小节。

## 环境（第一轮记录）

下面的版本号是 2026-11-09 第一轮时的现场；当前装机状态（hub 0.1.5、aw-qtui 0.1.44、
手环 2.1.1 / vc20）见[第六轮](#第六轮三端装机与-lanpub19241936)。

| 项 | 值 |
| --- | --- |
| 手机 | OPPO PHZ110（OP5661L1），Android 16，serial `***REMOVED***` |
| 手机 WiFi IPv4 | `192.168.x.x/24` |
| 桌面 WiFi IPv4 | `192.168.x.x`（WLAN 网卡） |
| 桌面端 | health-motion 0.1.4，`C:\workshop\health-motion-0.1.4\health-motion.exe`，PID 165344 |
| 桌面 HTTP | `0.0.0.0:18765`，指纹 `0000000000000000a321ed3ac2345e01` |
| 手环 App | `com.mibandhub.app` 2.1.0 / vc19，uid 10502，更新于 2026-11-09 00:25:30 |
| gymbuddy | `com.pt123123.gymbuddy` 1.2.43 / vc164，uid 10596，更新于 2026-11-09 00:25:07 |
| 同机 LocalSend | PID 125284，与桌面端**同时**持有 UDP `0.0.0.0:53317` |

两个 App 都是 release 包（`flags=0x0`），`run-as` 一律被拒：

```
run-as: package not debuggable: com.pt123123.gymbuddy
run-as: package not debuggable: com.mibandhub.app
```

所以这台设备上 **ADB 读私有数据那条补充链路不可用**，只能走 LAN。
手机上也没装 ActivityWatch Android 包，手机 AW 链路本次未覆盖。

## 验证矩阵

| 链路 | gymbuddy | 手环 App | 桌面 aw-qtui relay |
| --- | --- | --- | --- |
| UDP 组播发现 | 通过 | **不通**（MOCK 模式不宣告） | 不适用 |
| `GET /info` | 通过 200 / 110 B | **不通**（无 TCP 监听） | 不适用 |
| `GET /snapshot` 桌面拉取 | 通过 200 / 136461 B | **不通** | 不适用 |
| `POST /push` 上传 | 传输层通过（见下） | **不通**（MOCK 只在手机内环路） | 通过，每 5 分钟一次 |
| 归并落盘 | 通过 554/38/0/4 | 无数据进来 | 通过 |
| 去重幂等 | 通过 | 不适用 | 通过 |
| ADB `run-as` | 被拒（release） | 被拒（release） | 不适用 |

### gymbuddy：拉取通，数据逐项对得上

冷启动后它自己报了端口和指纹：

```
11-09 12:15:52.816 I LanSyncServer: 伴随服务已启动 :39181 指纹 ec7a8da8536a9740
```

桌面端 4 秒后就自动发现并拉了一次（日志时间是 UTC，本地 +8）：

```
11-09 04:15:56 ok 已合并来自 pull:192.168.x.x 的数据
```

手机快照与桌面落盘逐项相等：

| 数组 | 手机快照 | 桌面 state.json |
| --- | --- | --- |
| `gym.records` | 554 | 554 |
| `gym.notes` | 38 | 38 |
| `gym.hiit_sessions` | 0 | 0 |
| `gym.stair_sessions` | 4 | 4 |

`hiit_sessions = 0` 不是丢数据，手机上本来就是空的。

字段级回读：554 条按 `id` 全部命中，缺失 0 条。逐字段比对报出 4 条 `weight` 差异，
核下来是**手机侧缺键、桌面侧序列化成 `null`**，语义相同，不是缺陷：

```
{"id":"muwsiiz1tfn","field":"weight","phone_type":"undefined","desktop_type":"object"}
```

幂等：今日 8 次成功拉取 + 1 次推送之后，条数仍是 554/38/0/4，一条没涨。

### 上传方向：从手机本身发出去的请求

桌面端能不能被手机连上，是推送方向唯一的环境风险（防火墙）。直接从手机 shell 发只读 GET：

```sh
adb shell 'printf "GET /api/health-motion/v1/info HTTP/1.0\r\nHost: 192.168.x.x:18765\r\nConnection: close\r\n\r\n" | nc -w 6 192.168.x.x 18765'
```

拿到 `HTTP/1.0 200 OK` + `Server: tiny-http (Rust)` + 128 字节 DeviceInfo。防火墙没拦。

再把**App 自己产出的那份 136461 字节快照**从手机 POST 回去：

```
body_bytes=136461
HTTP/1.0 200 OK
{"ok":true}
```

推送前后数据条数完全不变（`records/notes/stair/sleeps/hr/measures/usage` 逐项相等），
只多了 2 条日志。这条重放证明的是**传输 + 解析 + 幂等归并**这一段；
它不是 App 自己的 HTTP 客户端发的，别把它当成 App 级推送的证据。

App 级推送这次**没观测到**：gymbuddy 的推送只由 `NativeDataStore.writeSnapshot()` 成功后的
`onDataChanged()` 触发（3 秒去抖 + 60 秒最小间隔），或者设置页的「立即同步」。
manifest 里的 receiver 全是 `exported="false"`，`APPWIDGET_UPDATE` / `DATE_CHANGED` 这类
又是受保护广播，adb 发不进去；本次验证不点 UI，所以没法凭空造一次真实数据变更。
要补这一格，需要在 App 里记一条训练或点一次「立即同步」。

### 桌面 aw-qtui relay：推送与幂等都通

今日 6 次 push 里，5 次是 AW relay 的固定 5 分钟节拍（UTC 04:09:57 / 04:14:57 / 04:19:57 /
04:24:57 / 04:29:57），剩下 1 次（04:26:22）是上面从手机重放的那条。
`usage` 从 118 涨到 119 是 AW 数据本身多了一个应用行，不是重复累加；
游标 `aw-watcher-window_<主机名>` 从 203768 走到 203814。
`merge_usage_full` 的全量替换语义在真机上是成立的。

### 手环 App：卡在 MOCK，不是桌面端的问题

三条独立证据指向同一结论——`LanRelayServer.start()` 从来没被调用：

1. uid 10502 在 `/proc/net/tcp` 与 `/proc/net/tcp6` 里**一个监听都没有**（冷启动后 12 秒仍然如此）。
2. `dumpsys wifi` 的组播锁只有 `gymbuddy-lan-sync uid=10596` 和 `mdns-android uid=10095`，
   **没有 uid=10502 的 `relay-discovery`**。`start()` 一进去就会申请这把锁，所以没锁就是没调用。
3. logcat 里 `LanRelayServer` 一行都没有，而同一时刻 gymbuddy 的 `LanSyncServer` 正常打印。

进程本身是活的，而且在正常干活（`BandService` 自动拉取完成：8 夜 / 10079 分钟样本），
所以不是进程被杀。

用 intent extra 直接导航到「中转」页，再无障碍读屏（不点 UI）：

```sh
adb shell am start -n com.mibandhub.app/.MainActivity --es com.mibandhub.app.target_route relay
adb shell uiautomator dump /sdcard/ui.xml
```

读出来的状态：

| 界面元素 | 值 |
| --- | --- |
| 顶部状态 | `本地模拟中转 · 已就绪` |
| 提示标题 | `当前为模拟中转` |
| 提示正文 | `数据只在手机内环路跑，不触网。…把下方「模式」切到「局域网中转」…` |
| 中转节点 | `本地模拟中转` / `进程内 · 不触网` / 指纹 `MOCK·F0:9A:3C:…:D1` |
| 中转总开关 | `checked=true`（开着的） |
| 后台自动同步 | `checked=false` |

总开关是开的，模式却是 MOCK。对上源码就明白了：

```kotlin
// shouhuan/app/src/main/java/com/mibandhub/app/relay/RelayPrefs.kt
mode = if (p[Keys.MODE] == "mock") RelayMode.MOCK else RelayMode.LAN,
```

「默认 LAN」只对**没存过这个键**的设备生效。这台手机 `firstInstallTime=2026-01-01`，
早期跑过模拟中转，DataStore 里存下了 `"mock"`，之后每次升级都原样继承。
README 里写的「开箱即会组播宣告」在老设备上是不成立的。

模式选择器本身是有的（`RelayScreen.kt:267` 的 `modeOptions = ["模拟中转","局域网中转"]`），
在页面折叠区下方，滚下去就能切。本次不点 UI，所以没有替用户切。

### ColorOS 后台冻结：拉取会静默失败

同一台手机、同一个端口 39181，两臂对照：

| | 臂 A：gymbuddy 前台 | 臂 B：gymbuddy 退后台 |
| --- | --- | --- |
| `GET /info` | `HTTP=200 bytes=110` | `HTTP=000`，`Connection timed out after 8012 ms` |
| 组播锁归属 | `Active lock owners: {10596=1, 10095=1}` | `Active {10095=1}` / `Inactive {10596=1}` |

臂 B 抓到的机制：

```
12:30:35.675 I WifiMulticastLockManager: Handling importance changed for uid=10596, isNowActive=false, importance=400
12:30:41.047 D OplusHansFreezeMonitor: onUidFrozenChanged success + uid = 10596, frozen = true
12:30:41.047 D WifiMulticastLockManager: onUidFrozenChanged uid = 10596 frozen = true
12:30:41.048 D WifiMulticastLockManager: all multicase uid frozen  start filter multicase
```

退后台约 6 秒就被 `OplusHansFreezeMonitor` 冻住，进程还在、端口还挂在监听表里，
但 `accept()` 不再运行，所以是**超时而不是拒绝连接**；同时组播被过滤，宣告也停了。

这在桌面端日志里留下了对应的空档：成功拉取集中在 UTC 04:15:56–04:16:56 和
04:24:48–04:29:49 两段，中间 04:17–04:24 正是 gymbuddy 被冻住的那段。
自动拉取失败走 `quiet=true`，一条日志都不写，所以从界面上看不出「设备被冻住了」。

### 组播端口与 LocalSend 共存

```
UDP    0.0.0.0:53317    *:*    125284   (localsend_app.exe)
UDP    0.0.0.0:53317    *:*    125284
UDP    0.0.0.0:53317    *:*    165344   (health-motion.exe)
```

两个进程同时绑着 53317，桌面端仍然发现了手机并完成拉取——`SO_REUSEADDR` 那段处理是真有效的。

## 复现命令

前置：桌面端已启动且局域网服务开着，手机与电脑同 WiFi，`adb devices` 能看到设备。
Git Bash 里跑 adb 的绝对路径参数要加 `export MSYS2_ARG_CONV_EXCL='*'`，
否则 `/sdcard/ui.xml` 会被改写成 `/Files/Git/sdcard/ui.xml`。

```sh
D=***REMOVED***
export MSYS2_ARG_CONV_EXCL='*'

# 1. 冷启动 gymbuddy，拿它自报的端口
adb -s $D logcat -c
adb -s $D shell am force-stop com.pt123123.gymbuddy
adb -s $D shell am start -n com.pt123123.gymbuddy/.NativeHomeActivity
adb -s $D logcat -d | grep LanSyncServer        # → 伴随服务已启动 :PORT

# 2. 端口也可以从内核监听表反查（uid 10596 = com.pt123123.gymbuddy）
adb -s $D shell cat /proc/net/tcp6 | awk '$4=="0A" && $8=="10596"{print $2}'

# 3. 走真 WiFi 拉取（不要用 adb forward，那验不到无线链路）
curl -s --noproxy '*' -m 8 -w '\nHTTP=%{http_code} bytes=%{size_download}\n' \
  "http://192.168.x.x:PORT/api/health-motion/v1/info"
curl -s --noproxy '*' -m 8 -o snap.json \
  "http://192.168.x.x:PORT/api/health-motion/v1/snapshot"

# 4. 手机 → 桌面方向（只读，不写数据）
adb -s $D shell 'printf "GET /api/health-motion/v1/info HTTP/1.0\r\nHost: 192.168.x.x:18765\r\nConnection: close\r\n\r\n" | nc -w 6 192.168.x.x 18765'

# 5. 手环为什么没起 relay：组播锁是最硬的系统侧证据
adb -s $D shell dumpsys wifi | grep -A5 'Multicast Locks held'

# 6. 读手环保留的中转模式（不点 UI）
adb -s $D shell am start -n com.mibandhub.app/.MainActivity --es com.mibandhub.app.target_route relay
adb -s $D shell uiautomator dump /sdcard/ui.xml
adb -s $D shell cat /sdcard/ui.xml
```

`curl` 一定要带 `--noproxy '*'`：本机 `NO_PROXY` 只列了 qoder 域名，
探测局域网地址时代理会把结果变成 `HTTP=000`，看起来像设备不通。

## 第二轮：小米 23054RA19C，修掉 MOCK 残留之后装机复验

完整过程、逐键对照与复现命令在
[evidence/2026-11-09-xiaomi/README.md](evidence/2026-11-09-xiaomi/README.md)。这里只留结论。

| 项 | 值 |
| --- | --- |
| 手机 | Xiaomi 23054RA19C（`pearl`），Android 15 / API 35，serial `***REMOVED***` |
| 手机 WiFi IPv4 | `192.168.x.x/24` |
| 装机构建 | `app-debug.apk`，23079509 字节，vc19 / 2.1.0（版本号没动） |
| 产物身份 | 本机构建与机内 `base.apk` 的 sha256 都是 `30dfeb49…808d`，逐字符相等 |
| 包类型 | 装机前 release（`run-as` 被拒），装机后 debug（`flags=[ DEBUGGABLE … ]`），数据保留 |
| 桌面端 | 本轮为清理探针污染重启过，PID 165344 → 170400 |

**迁移在真机上跑通了，但翻转本身是注入夹具证的。** 这台机器存的本来就是 `lan`：
冷启动前 239 字节 prefs 里没有 `relay_schema_version`，启动后变 267 字节、版本键 = 1，
其余每个键（含 `relay_last_result = ok:3242:51861`）一个字节没动，logcat 里没有迁移日志
（迁移只在原值是 `mock` 时才打）。

所以另造一臂：拿这份**真实的** 239 字节只改 `relay_mode` 为 `mock`（240 字节，
写进去后回读 sha256 相等），冷启动后：

```
14:48:39.934 I RelayPrefs:     历史遗留的模拟中转已迁移为局域网中转（schema=1）
14:48:39.957 I LanRelayServer: 局域网伴随服务已启动 :38311
```

prefs 变 267 字节，与自然迁移后的那份 `cmp` 逐字节相同。
一次性另有对照臂：`mock` + `schema=1`（268 字节）冷启动后 prefs 一个字节没动、
无迁移日志、无服务启动日志，桌面 curl 该端口 `http_code=000` / 退出码 7（连接被拒）。
随后原样写回 `lan + schema=1`，现场恢复。

**上传链路**：手机每次冷启动自报的端口都变（44103 → 38311 → 40497），桌面靠组播重新认端口，
三次换端口之后都拉到了（UTC 06:47:30 / 06:49:33 / 06:50:33）。
手机 `/snapshot` 51877 字节，`band.sleeps` 46 / `hr_samples` 1195 / `measures` 1，
与桌面 `state.json` 逐项相等；06:35–06:50 共 14 次成功拉取，三个计数一条没涨。

**JVM 门**：`RelayMockToLanMigrationTest` 7 条走生产读取路径 `relayConfigFrom`；
control 副本逐字节相同仍 7/0，把迁移里的 `"lan"` 改回 `"mock"` 的一行 mutant 红在
`legacyMockBecomesLanThroughProductionReader` / `freshInstallIsStampedLan` /
`migrationLeavesEveryOtherKeyUntouched` 三条上 → `GATE_PASS`。

**这一轮没覆盖的**：App 级主动推送（全部成功记录都是桌面 `pull:`，没有一条 `push:`，
本机 `relay_auto_sync=false`）；蓝牙权限 `BLUETOOTH_CONNECT granted=false`，
所以拉的是机内已存数据，没有新采集；MIUI 后台冻结未测。

## 第三轮：ActivityWatch 主机作为局域网数据源

需求是「桌面 aw-qtui 的屏幕使用数据也要同步过去」，且**可能就在本机**，
但代码要按局域网那套写，后续会加别的 AW 主机。

原先 aw-qtui 只有「推过去」半边（`VigorHubRelay` POST `/push`），没有「被发现 / 被拉取」
半边，所以桌面端的「已发现设备」里永远不会出现 AW 主机。本轮新增 `VigorHubPeer`：
监听 `QHostAddress::Any` + 系统分配端口，每 2 秒往 `224.0.0.167:53317` 宣告
`device_type="aw"`，暴露 `GET /info` 与 `GET /snapshot`（报已持久化的**全量**累计表）。
代码里没有一处把目标写死成 `127.0.0.1`，本机回环与局域网其它主机走完全相同的路径。

两条跨仓库硬约束，两边各自钉了门：

- `device_type` 必须是 `aw` 而不是 `desktop`——`peer_from_announce` 把 `desktop` 整条丢掉，
  因为另一台 hub 的 `/snapshot` 明确回 404 `ok:false`，互拉只会刷屏失败。
- 指纹命名空间必须不同：hub 用 `health-motion|`，aw-qtui 用 `aw-qtui|`。
  同机同用户下指纹若相等，hub 会把本机 AW 当成自己的环回宣告丢掉，同机传输整条不通。

| 门 | 结果 |
| --- | --- |
| 本仓库 `cargo test` | **75 passed / 0 failed**（本轮新增 8 条） |
| aw-qtui `just peer-selftest` | **48 条 PASS，fail=0 skip=0**（真 TCP + 真组播） |
| aw-qtui control + 2 mutant | `GATE_PASS`：control 逐字节相同仍绿；`Any`→`LocalHost` 红在绑定门；指纹种子改回 `health-motion\|` 红在身份门 |
| 构建产物身份 | `build/awqtui.exe` 2548224 字节 / 14:34:43；字节里回读到 `aw-qtui\|`（UTF-16LE），`health-motion\|` 不在 |

**跨进程的真实证据**：自测起服务并宣告期间，正在跑的真实 hub 自己发现了它并拉到了数据——
持久日志里有 `11-09 06:13:08 ok 已合并来自 pull:192.168.x.x` 与 `06:17:37` 同样一条。
`.246` 是本机 WLAN 地址，所以「本机传输走局域网那套代码」是真的跨进程跑通了，
不是只在测试进程里自己连自己。

**一个被降级成诊断信息的假缺陷**：自测进程连本机自己的非回环 IPv4 会 5 秒超时（`state=0`），
一度以为是「只绑了回环」。上面那条 hub 日志是决定性反证。现在硬门改成
`peer.bindAddress() == QHostAddress::Any`（读 `listen()` 之后的真实 socket 状态，不受防火墙影响），
进程内探测只打印 `[INFO]`，并另配一个只绑 `LocalHost` 的服务当 control 证明探测夹具本身是好的。

**本轮我自己造成的污染，已清理并披露**：第一版自测在真网络段挂了假快照，
宣告一发，同机真实 hub 就来拉并把假游标 `{"bucket":"b","last_id":3}` 并进了 `state.json`。
使用聚合没脏（`day=20000` 被 180 天裁剪挡掉，清理前后都是 121 行、来源只有 `desktop`）。
堵源头：真网络各段改用空 provider，假数据的逐字节断言只留在不联网的纯函数段。
清残留：hub 每 60 秒从内存重写盘，直接改盘会被覆盖，所以先备份、按 PID 停 165344、
精确锚点删那一个数组元素（断言锚点只命中 1 次、其余顶层字段 JSON 相等、回读逐字节相等）、
再以 PID 170400 重启；重启后 4 轮以上真实归并，`b` 没回来。
另一条 `{"bucket":"probe","last_id":1}` 在 OPPO 那轮的 baseline 与 final 里都存在，
是本轮之前就有的，没动。

**还没装机**：运行中的 `aw-qtui-0.1.43`（PID 167608）与 `health-motion-0.1.4` 都还是旧构建。
装机要先点头，且 aw-qtui 版本号必须跟着 bump，否则单实例仲裁走同版本分支、交接无声失败。

## 第四轮：全 app 复测（手机 ActivityWatch + gymbuddy 旧包名）

完整清单、逐包结论与原始输出在
[evidence/2026-11-09-all-apps/README.md](evidence/2026-11-09-all-apps/README.md)。

这一轮把小米上**四个**相关包全部过了一遍，加上两个桌面程序。相对上一轮多出两个：
手机 ActivityWatch（`dev.pt123123.awandroid`）和 gymbuddy 的旧包名（`com.gymbuddy` vc149）。

| 包 | 发现 | 拉取 | 主动 push |
| --- | --- | --- | --- |
| `dev.pt123123.awandroid` | 不适用（自己的局域网同步走 mDNS + `/api/0/sync`，另一套协议） | 通（adb forward → 5600，5 分钟节拍） | 不适用 |
| `com.mibandhub.app` | 通 | 通，51877 B，46/1195/1 | 未触发（无新采集） |
| `com.pt123123.gymbuddy` | 通 | 通，但快照空 | **没打通**，见下 |
| `com.gymbuddy`（旧包名） | 不通 | — | — |

旧包名没有 lansync 代码，监听表里也确实没有它的端口，符合预期。

**手机 ActivityWatch 第一次真跑通，并暴露一个丢数据缺陷。**
`src/aw.rs` 的 `EVENTS_LIMIT=5000` 把「一页」当成「一整个窗口」：手机桶 50688 条、
近 30 天 11147 条，只读最新 5000 条却把游标推到 max id，页外事件永久拉不回来。
对账缺 **185 行 / 5 整天 / 58394 秒**。改成按闭区间 `end` 往回翻页、按 id 去重
（手机桶有 532 个重复 timestamp，减 1ms 跳过会丢兄弟事件；不去重会双计），
撞页上限出 warn 不静默。门与真机复拉见
[paging-gate.txt](evidence/2026-11-09-all-apps/paging-gate.txt)：

| 门 | 结果 |
| --- | --- |
| health-motion `cargo test --offline` | **84 passed / 0 failed / 1 ignored**（78 → 84） |
| control（逐字节相同） | 84/0 GREEN |
| mutant 单页（`0..max_pages` → `0..1`） | 79/5，红在预期 5 条 |
| mutant 去重（`if seen.insert` → `if true \|\| …`） | 80/4，tie 用例报 `[4,5,5,6,7,7,8,8,9,10]` 双计 |
| 真机门（修好的代码） | 真值 11147 / 分页窗口内 11147，`pull_endpoint` 394 行 / 28 天 / 71.8 小时 |
| 真机门 + 单页 mutant | 窗口内 5000、`complete=false`，RED |

顺带把「探测失败静默跳过」也修了：手机没打开 ActivityWatch 时 5600 不监听，
以前设备直接不入列、日志一个字都没有，现在出一条点名序列号、让用户去开 App 的 warn。

**gymbuddy 推送仍然没验成，原因不是链路。** 手机上的 gymbuddy 数据是空的
（`/snapshot` 72 字节，四个数组全空），而所有写数据的路径都在 UI 点击里；
想用 App 自己的锁屏闹钟入口（`open_set_detail`）触发被系统拒了——
`NativeWorkoutActivity` 不导出，shell（uid 2000）起不来：

```
SecurityException: Permission Denial: starting Intent { ... } from null (pid=29765, uid=2000) not exported from uid 10273
```

装机包又是 release（`run-as` 被拒），所以不动 UI、不伪造训练记录的前提下确实没有写入入口。
没造数据。传输层修复（vc164 的 `usesCleartextTraffic="true"`）只有静态证据，
**没有一条真机 push 记录**。

**一个被排除的假缺陷**：启动后见过一次 `宣告发送失败：sendto failed: EPERM`。
干净冷启动复测（`am force-stop` + `logcat -c`）14 秒内失败 0 次、宣告 4 次，
所以是瞬态，不记缺陷。组播抓包确认三个设备都在正常宣告（gymbuddy 指纹是 16 hex，
桌面端按不透明字符串处理，长度不参与判断）。

## 第五轮：同步稳态复查与冷启动速度基准（18:41）

需求：手机连上之后复查同步现状，并量一下「刚启动时的同步速度」——LocalSend 的连接
同步是秒级的，要确认本方案同一量级、没有隐藏的长等待。全部是**只读探测**：
不重启窗口、不点手机 UI、不写 `state.json`、不起假对端、不发 POST。
原始输出与复现脚本在 [evidence/2026-11-09-sync-timing/](evidence/2026-11-09-sync-timing/)。

### 稳态现状

| 项 | 值 |
| --- | --- |
| 桌面 hub | 0.1.4，PID 170400，**14:39:40 启动后未重启**；exe 仍是 11-07 的旧构建 |
| 监听 | TCP `0.0.0.0:18765`、UDP `0.0.0.0:53317`（与 LocalSend 共存） |
| 数据 | 554 / 38 / 0 / 4 / 46 / 1195 / 1，usage 381 行——与第四轮逐项相同，手机侧无新采集 |
| 持久日志 | 200 条环形缓冲，UTC 08:45–10:42（本地 16:45–18:42），193 次 `pull:192.168.x.x` + 7 次 push，**0 warn / 0 error** |
| 拉取节拍 | 稳态 57–61 秒；本地 18:03 之前每分钟 2 条（两台设备各一轮、相隔 3 秒），之后 1 条 |
| 当前在线 LAN 源 | 只有「手环管家」：16 秒组播抓包 8 条宣告、周期 1.95 / 2.05 秒、`:40497`；gymbuddy 已停宣告 |
| ADB | `adb devices` 有 `***REMOVED***` 与 `***REMOVED***`，但都不在组播里；`connected=false` / `last_sync_at=None` |

**adb 连上不等于同步源**：LAN 只认组播宣告，ADB 是另一条补充链路（`sync::run`，
需 debug 包 + 手机 IP）。这次连上的两台设备没出现在「已发现设备」里是符合协议的，
不是同步故障；`connected=false` 也只描述 ADB 那条路，与 LAN 无关。

### 冷启动速度

用独立脚本复刻 hub 的启动路径：`bind 0.0.0.0:53317` + `join_multicast_v4` →
收第一条手机宣告 → 立刻 `GET /snapshot`（`http.client` 直连，避开系统代理），重复 4 轮：

| 轮次 | 等首条宣告 | 全量快照 | 合计 |
| --- | --- | --- | --- |
| 1 | 1.171 s | 1.139 s | **2.310 s** |
| 2 | 0.506 s | 1.113 s | **1.619 s** |
| 3 | 0.536 s | 0.875 s | **1.411 s** |
| 4 | 0.671 s | 1.180 s | **1.851 s** |

均值 **1.80 秒**（1.41–2.31）。补测：`GET /info` 三次 0.033 / 0.172 / 0.162 秒
（126 B），`curl` 口径 `GET /snapshot` 三次 0.647 / 0.698 / 0.586 秒（51,877 B）。

代码路径上没有隐藏等待：`run_discovery` 每 2 秒一轮宣告 / 接收，`start_auto_sync`
3 秒一轮（6 × 500ms 短睡切片），首次 `LAST_AUTO_PULL` 为空即 `pull_is_due=true`
立刻拉，`ureq` 超时 5 秒。所以**真实冷启动上界约 2–5 秒**；此前的一手真机证据是
第一轮 OPPO「手机 12:15:52 冷启动自报端口 → 桌面 04:15:56 拉到」，**4 秒**，与上界吻合。

### 与 LocalSend 的对比结论

| | LocalSend | 本方案 | 判定 |
| --- | --- | --- | --- |
| 设备发现 | 2 秒级 UDP 组播 | 2.05 秒宣告周期，0.51–1.17 秒收到 | 同量级 |
| 单次传输 | 用户动作事件驱动 | 全量快照 0.59–1.18 秒 | 同量级 |
| 首次可用 | 一上线即可见 | 协议层 1.8 秒、真实冷启动 2–5 秒 | **符合预期** |
| 后台刷新 | 无（事件驱动） | 每 60 秒一次，失败静默 | **设计取舍，不是性能缺陷** |

「慢」只出现在「刚连上手机想立刻看到新数据」：后台自动同步刻意限频
`AUTO_PULL_INTERVAL_SECS=60`，且 `upsert_peer` 在设备离线→在线时**不重置**
`LAST_AUTO_PULL`，若距上次拉取不足 60 秒就不会立刻重拉；叠加
`pull_once(..., quiet=true)` 失败不写日志，界面上表现为「连上了但没同步」。
想立刻同步有现成入口：顶栏「立即同步」/ 托盘菜单走 `request_pull_all`，绕过限频。
两个未修的可优化点见 [KNOWN-ISSUES 第 14、15 条](KNOWN-ISSUES.md)。

### 这一轮没覆盖到的

- **本次 hub 冷启动的一手日志**：进程 14:39 启动，而 200 条环形缓冲只留到 16:45 之后，
  启动那一刻的记录已被冲掉。上面的数字是协议层实测 + 代码路径 + 历史 4 秒真机证据，
  不是「这次启动」的直接读数；要精确测需重启 hub 一次并立刻读盘。
- 手机 AW 的 185 行 / 5 天 / 16.2 小时历史缺口照旧（256 行 / 23 天 / 55.6h，
  游标 `last_id=53540` 未动），与同步节拍无关，仍要装机 + 清游标重拉。

## 第六轮：三端装机与 lanpub（19:24–19:36）

把前五轮验证过的改动装到机器上，并把新 APK 发布到局域网仓库。证据目录
[evidence/2026-11-09-deploy/](evidence/2026-11-09-deploy/)。

| 端 | 版本 | 装机位置 | PID / 启动 | 识别依据 |
| --- | --- | --- | --- | --- |
| health-motion | 0.1.5 | `C:\workshop\health-motion-0.1.5\` | 176144 / 18:53:25 | exe FileVersion=0.1.5 |
| aw-qtui | 0.1.44 | `c:\workshop\aw-qtui-0.1.44\` | 31716 / 19:02:18 | 目录 + CMake 版本 + exe mtime 18:59:27（VERSIONINFO 是 0.0.0，不可用作判据） |
| 手环管家 | 2.1.1 / vc20 | OPPO `com.mibandhub.app`（uid 10502） | 19:24:23 覆盖安装 | `dumpsys package` + APK sha256 `703ac7b8…419eeb` |

装机后 14 秒组播抓包（19:35 那次）同时看到四条宣告：hub `desktop:18765`、
aw-qtui `aw:37644`、OPPO 手环管家 `phone:34437`、小米旧版手环管家 `phone:40497`。
OPPO 重启后端口从 37269 变 34437，宣告随实际端口走；hub 持久日志里
`pull:192.168.x.x`（OPPO 用 `.158`）在 11:35:10 / 11:36:11 连续两次 ok，
升级加重启没让发现链路掉线。

手环 2.1.1 的 LAN 态由四条外部行为确认：`0.0.0.0:34437` 对 uid 10502 监听、
`relay-discovery` 组播锁、每 2 秒一条 `phone` 宣告、hub 每 61 秒拉一次。
升级后第一次启动的 logcat 里**没有**看到 `RelayPrefs: 历史遗留的模拟中转已迁移…`
那一行——装包触发的自动拉起可能已经把迁移跑掉，而 `logcat -c` 在 5 分钟之后，
证据落在被清掉的窗口里；release 读不到 `relay.preferences_pb`，没法事后确认。
所以本轮只声明「升级后处于 LAN 态」，迁移分支本身由 7 个 JVM 测试覆盖。

lanpub：`lanrepo/repo/com.mibandhub.app_20.apk`，15540861 字节，sha256 与
`dist/shouhuan.apk` 逐位相同；索引里 `com.mibandhub.app` 有 vc17/18/19/20
四个构建，全仓库 22 个包 / 101 个构建，自检「索引点名的文件全在仓库里」。

## 证据文件

下表列的是第一轮 OPPO 的文件。第二轮小米、第三轮 AW 对等、第四轮全 app 复测、
第五轮同步节拍复查、第六轮三端装机各有自己的目录与 README：
[evidence/2026-11-09-xiaomi/](evidence/2026-11-09-xiaomi/)、
[evidence/2026-11-09-aw-peer/](evidence/2026-11-09-aw-peer/)、
[evidence/2026-11-09-all-apps/](evidence/2026-11-09-all-apps/)、
[evidence/2026-11-09-sync-timing/](evidence/2026-11-09-sync-timing/)、
[evidence/2026-11-09-deploy/](evidence/2026-11-09-deploy/)。

根目录下的都是脱敏后的汇总数字与诊断输出，可以入库。
**`raw/` 整个子目录被 `.gitignore` 排除**（规则 `docs/evidence/**/raw/`），
里面是完整健康数据与设备标识，只留本地，绝不提交。

| 文件 | 内容 |
| --- | --- |
| `baseline-counts.json` | 动手前的桌面端条数（BLE MAC 已脱敏） |
| `counts-before-push.json` / `counts-after-push.json` | 手机侧重放推送前后的条数对照 |
| `gymbuddy-port.txt` | 当次端口 39181 与内核监听表反查过程 |
| `freeze-arm-A-foreground.txt` / `freeze-arm-B-background.txt` | 冻结两臂对照原始输出 |
| `wifi-multicast-locks.txt` / `phone-listeners.txt` / `package-uids.txt` | 系统侧锁、监听表、uid 归属 |
| `mibandhub-apk-dex.txt` | 装机 APK 的 sha256/字节数 + classes3.dex 里 relay 类命中 29 处 |
| `udp-53317-coexistence.txt` | 与 LocalSend 同绑 53317 的 netstat 输出（本机路径已脱敏） |
| `logcat-lan-freeze.txt` | 冻结相关 logcat 摘录 |
| `mutant-gate.txt` | push 来源归属门的 control + mutant 两臂，以及共享 target 的收尾坑 |
| `raw/gymbuddy-snapshot.json` | 手机产出的 136461 字节快照原件（**不入库**） |
| `raw/gymbuddy-info.json` | 手机 DeviceInfo 原件（**不入库**） |
| `raw/state-baseline.json` / `raw/state-final.json` | 桌面端完整状态、游标与日志（**不入库**） |
| `raw/mibandhub-relay-ui.xml` | 手环「中转」页无障碍树原件，MOCK 状态（**不入库**） |

## 本轮在桌面端改了什么

> 这里的「本轮」指第一轮 OPPO（下面的 67 passed 也是那一轮的测试数）；第 2–5 轮
> 各自的改动与结论在前面的独立小节里。

实测暴露的唯一桌面端缺陷：push 日志的来源硬编成 `"push"`，而本机 aw-qtui relay
也从 127.0.0.1 推同一个端点，两者在日志里长得一模一样——本次是靠 5 分钟节拍反推
才把 6 条 push 分开的，这不该是排查手段。

`src/lan.rs` 现在用 `push_source(req.remote_addr())` 生成 `push:<对端IP>`，与拉取侧
`pull:<IP>` 对称。两道门：`push_source_labels_peer_ip`（纯函数）、
`push_event_carries_peer_ip`（真 socket 走一遍 `handle_request`）。
门做过 control + mutant 两臂，红在预期用例名上，见 `mutant-gate.txt`。

全量测试：那一轮是 **67 passed / 0 failed**（`cargo clean -p health-motion` 后重编，
产物 mtime 12:59:27、sha256 `aec8c7b9…68c6`）。README 原先写的 62 与 52 都已过期，那一轮一并改正。
第三轮（AW 对等）之后是 **75 passed / 0 failed**；第四轮（全 app 复测 + AW 分页修复）
之后是 **84 passed / 0 failed / 1 ignored**。

其余实测发现的问题（自动拉取静默失败、日志 UTC 时间戳、ColorOS 冻结）
按「谁能修」分组记在 [KNOWN-ISSUES.md](KNOWN-ISSUES.md)。手环 MOCK 残留已在第二轮修掉并装机复验，
AW 分页截断在第四轮修掉、第六轮随 0.1.5 装机。

## 没覆盖到的

- **App 级主动推送**：gymbuddy 的 `LanSyncClient.push()` 在小米上仍没有一条真机记录。
  第四轮确认原因是「空库 + release + 非导出组件」三条一起堵死，不是链路本身；
  手环的 `POST /push` 同样没在真机由 App 自己触发过（全部成功记录都是桌面 `pull:`）。
- **天然遗留设备上的 mock→lan 翻转**：只有 OPPO 那一例，且当时是「发现问题」不是「验证修复」。
  修复后的翻转证据来自小米上注入的夹具 + JVM mutant 门，不是天然长出来的遗留状态。
- **ADB 私有数据链路**：OPPO 上两个 App 都是 release，`run-as` 被拒；小米这轮装了同号 debug
  构建才走通，OPPO 上这条限制依旧成立。
- **AW 对等链路的第二台主机**：0.1.44 已装机并在组播里以 `aw` 类型宣告 `:37644`，
  hub 也在拉本机的 aw 对端；但「另一台电脑的 AW」仍未验。多主机来源标识
  （`vigorhub/sourceLabel`）留了口子，没在真·第二台 AW 主机上验过。
- **AW 分页修复的历史欠账**：0.1.5 已装机跑着修好的 `src/aw.rs`，但已丢的 185 行
  （5 天 / 16.2 小时）要清 `aw_cursors` 里小米那条游标、同时删该来源的 usage 行再重拉
  （只清游标会双计，`merge_usage` 是累加）。小米这次 ADB 没连上，留到下次。
- **MIUI 后台冻结**：小米这轮没测，不能假设 ColorOS 的冻结问题在这台机器上不存在。