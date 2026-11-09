# 2026-11-09 全 app 复测（小米 23054RA19C）

需求：「几个 app 都要做测试」。这一轮把连着的这台小米上**每一个相关包**都过了一遍，
再加上两个桌面程序。前几轮各自的分目录仍有独立 README，这里只记本轮新增的结论与证据。

## 环境

| 项 | 值 |
| --- | --- |
| 手机 | Xiaomi 23054RA19C（`pearl`），Android 15 / API 35，serial `***REMOVED***` |
| 手机 WiFi IPv4 | `192.168.x.x/24` |
| 桌面 WiFi IPv4 | `192.168.x.x`（WLAN 网卡） |
| 桌面 hub | health-motion 0.1.4，`C:\workshop\health-motion-0.1.4\health-motion.exe`，PID 170400（旧构建） |
| 桌面 aw-qtui | 0.1.43，`C:\workshop\aw-qtui-0.1.43\awqtui.exe`，PID 167608（旧构建，无 `VigorHubPeer`） |

手机上**四个**相关包（比 OPPO 那轮多两个）：

```
package:dev.pt123123.awandroid   uid:10733   ActivityWatch 安卓版（内嵌 aw-server-plus）
package:com.mibandhub.app        uid:10629   手环管家 2.1.0 / vc19（debug）
package:com.pt123123.gymbuddy    uid:10273   健身搭档 1.2.43 / vc164
package:com.gymbuddy             uid:10729   健身搭档旧包名 vc149（无 lansync 代码）
```

（`pm list packages -U` 全文在 `raw/`。）

## 逐包结论

| 包 | 组播发现 | `GET /info` | `GET /snapshot` 桌面拉取 | App 主动 `push` | 结论 |
| --- | --- | --- | --- | --- | --- |
| `dev.pt123123.awandroid` | 不适用（它自己的局域网同步是 mDNS + `/api/0/sync`，另一套协议） | 5600 经 adb forward 通 | 桌面按 5 分钟节拍拉事件 | 不适用 | **通**（见下，修掉一个丢数据缺陷） |
| `com.mibandhub.app` | 通（12 秒内 7 次宣告） | 通 | 通，51877 B | 未触发（无真实新采集） | 与上一轮一致 |
| `com.pt123123.gymbuddy` | 通（12 秒内 7 次宣告） | 通 | 通，但快照是空的 | **没打通**（无数据可写） | 拉取通、推送未验 |
| `com.gymbuddy`（旧包名） | 不通（内核监听表里没有它的端口） | — | — | — | 该版本没有 lansync 代码，符合预期 |

监听表反查（`/proc/net/tcp`+`tcp6` 状态 `0A`，按 uid 归属）：

```
5600  uid=10733   aw-android 的 aw-server
33429 uid=10273   gymbuddy
40497 uid=10629   mibandhub
```

gymbuddy 冷启动自报端口会变（本轮 33429 → 37063），靠组播重新认；
mibandhub 也一样（40497 → 别的）。桌面端每次都拉到，日志里每 60 秒一条
`已合并来自 pull:192.168.x.x 的数据`。

## 手机 ActivityWatch：第一次真跑通，并修掉一个丢数据缺陷

上一轮两台设备都没装这个包；这轮它装在这台小米上、内嵌服务器在 `127.0.0.1:5600`，
用 `adb forward tcp:35600 tcp:5600` 转出来之后全链路通了：

```
11-09 07:25:09 ok ActivityWatch 使用数据已同步：***REMOVED***（55.6 小时）
```

**但只有 55.6 小时，真值远不止。** 量清之后确认是 `EVENTS_LIMIT=5000` 截断：
手机桶 50688 条、近 30 天 11147 条，一页装不下，游标却直接推到 max id，
页外的事件永久拉不回来。缺 **185 行 / 5 整天 / 58394 秒（16.2 小时）**。
完整的对账、修法、control/mutant/真机门见 [paging-gate.txt](paging-gate.txt)。

修好后的真机复拉（只读，不落盘）：

```
[真机] 桶 aw-watcher-android-test：全库 50688 条，近 30 天真值 11147 条，
       分页读回 14998 条（窗口内 11147），complete=true
[真机] pull_endpoint：394 行 / 28 天 / 258527 秒（71.8 小时）
```

**服务器生命周期**（这条限制是代码+观测一起定的，不是猜的）：`aw-server-plus`
的 `startServerTask` 全仓只有一个调用点 `MainActivity.kt:169`（`onCreate`），
没有 `stopServer`、没有前台服务。所以手机 ActivityWatch 没打开时 5600 根本不监听，
桌面探测失败就会跳过这台设备。以前这里是**静默跳过**，界面和日志里一个字都没有，
看起来像「手机 AW 没数据」；现在出一句能照着做的 warn（点名序列号 + 提示去打开 App），
三条纯函数门钉住。

## gymbuddy：推送没打通，原因是「没数据可写」

**根因（上一轮找到的）**：vc162 上 `Cleartext HTTP traffic to 192.168.x.x not permitted`。
修复 `usesCleartextTraffic="true"` 在 b59442d / vc164，本轮把机内 `base.apk` 里的这个
属性读回来确认过，并且是原地升级（证书相同、数据保留）。

**这一轮想补最后一步——让 App 自己发一次 push——没成，原因如实记：**

1. 手机上的 gymbuddy 数据是**空的**：`GET /snapshot` 回来 72 字节，
   `{"gym":{"records":[],"notes":[],"hiit_sessions":[],"stair_sessions":[]}}`。
2. 所有写数据的路径要么只在 UI 点击里（设置页「立即同步」、导入、云恢复），
   要么是 `writeModule` 之后的 `onDataChanged()`；空库上那些「加载时归一化」
   （`learnHistory` / 过期 `restEndAt` 清理）全都返回 false，一次写入都不会发生。
3. 想走 App 自己的锁屏闹钟入口（`open_set_detail` extra，正常由 `AlarmActivity` 发）
   被系统拒了——`NativeWorkoutActivity` 不是导出组件，shell（uid 2000）起不来：

   ```
   java.lang.SecurityException: Permission Denial: starting Intent { ... }
   from null (pid=29380, uid=2000) not exported from uid 10273
   ```

   同一条也否决了 `am broadcast` 到那些 `exported=false` 的接收器。
4. 装机包是 release（`run-as: package not debuggable`），改私有数据那条路也不通。

**所以我没造数据。** 这三条加起来，结论是「这台机器的 gymbuddy 推送没法在不点 UI、
不伪造训练记录的前提下验」。传输层的修复有静态证据（装机 APK 里
`usesCleartextTraffic=true`），但没有一条真机 push 记录。

**本轮顺带证实的**：gymbuddy 的组播宣告没坏。第一次 `am start` 之后有且只有一次
`宣告发送失败：sendto failed: EPERM`，之后 12 秒里正常宣告 7 次。
为了不把瞬态当缺陷，又做了一次干净冷启动（`am force-stop` + `logcat -c` + 重启）：
14 秒内失败 **0 次**，服务起在 45441，同刻抓到 4 次宣告。所以那次 EPERM 不记为缺陷。

## 组播抓包：三个设备都在宣告

本机（`192.168.x.x`）加入 `224.0.0.167:53317` 听 14 秒：

```
健身搭档  phone    port 33429   fpLen 16   7 次 / 12s   来自 .148
手环管家  phone    port 40497   fpLen 32   7 次 / 12s   来自 .148
健康运动  desktop  port 18765   fpLen 32   6 次 / 12s   来自 .246
```

gymbuddy 的指纹是 16 个 hex（FNV-1a **64**），另外两个是 32 个。桌面端把指纹当
不透明字符串去重，长度不参与判断，所以这不影响发现；记在这里是免得下次有人
按「必须 32 个 hex」去改而把 gymbuddy 弄掉。

## 手环管家：复验

`GET /snapshot` 51877 字节，`band.sleeps` 46 / `hr_samples` 1195 / `measures` 1 /
`device_name=小米手环5`，与上一轮逐项相等。桌面侧 `state.json` 的
`sleeps=46 / hr_samples=1195 / measures=1` 一致。

## 两个桌面程序的门

| 门 | 结果 |
| --- | --- |
| health-motion `cargo test --offline` | **84 passed / 0 failed / 1 ignored**（本轮 78 → 84，新增 6 条分页门） |
| health-motion 真机门 | `real_device_paged_pull_covers_the_whole_lookback_window` 默认 ignore，本轮真跑 GREEN |
| aw-qtui `just peer-selftest` | **48 条 PASS / fail=0 / skip=0**（上一轮已跑，本轮未改 aw-qtui 代码） |
| aw-qtui `cargo`/构建 | 本轮没动；运行中的 0.1.43 仍是旧构建 |

两个桌面程序**都没装机**：`health-motion.exe` 与 `awqtui.exe` 都是旧构建。

## 文件

根目录可入库；`raw/` 被 `.gitignore` 的 `docs/evidence/**/raw/` 整目录排除。

| 文件 | 内容 |
| --- | --- |
| `paging-gate.txt` | 截断缺陷的对账、修法、control/mutant/真机门逐条结果 |
| `raw/paging-control.log` | control 臂：84/0 |
| `raw/paging-mutant-single-page.log` | 单页 mutant：79/5，红在预期用例 |
| `raw/paging-mutant-no-dedupe.log` | 去重 mutant：80/4，tie 用例报双计签名 |
| `raw/paging-real-device.log` | 真机（修好的代码）：11147 / 11147 |
| `raw/paging-real-device-mutant.log` | 真机 + 单页 mutant：5000，红 |
| `raw/full-suite.log` | 收尾全量 84/0/1 ignored |
| `raw/multicast-capture.txt` | 本机加入 `224.0.0.167:53317` 听 14 秒的三设备宣告（含指纹长度） |
| `raw/announce-health.txt` | gymbuddy 干净冷启动后 14 秒：宣告失败 0 次、服务端口、同刻抓到 4 次宣告 |
| `raw/device-probes.txt` | 包/uid/监听表、三个 `/info`、两个 `/snapshot`、手机 AW `/api/0/info`、`am start` 被拒原文 |
| `raw/gymbuddy-snapshot-empty.json` | 手机 gymbuddy 的 72 字节空快照（**不入库**） |
| `raw/mibandhub-snapshot.json` | 手机手环管家 51877 字节快照（完整健康数据，**不入库**） |

## 这一轮没覆盖到的

- **gymbuddy App 主动推送**：见上，空库 + release + 非导出组件三条一起堵死。
  要补齐要么在 App 里点一次真实数据变更，要么接一台有真实记录的手机（OPPO 上那轮
  只验了拉取、网络方向与幂等归并）。
- **旧包名 `com.gymbuddy`**（vc149）：没有 lansync 代码，只确认了它不起服务。
- **手机 AW 服务器随 ActivityWatch 退出的具体表现**：代码层证据只有「`startServerTask`
  只有一个调用点、没有 `stopServer`」这一条；MIUI 拦广播启动后台进程，所以「进程活着
  但零监听」那个状态没能在真机上复现出来。
- **截断历史的恢复**：修好的代码没装机，已丢的 185 行还在丢着。装机后要一起清游标
  和该来源的 usage 行再重拉，只清游标会双计。
