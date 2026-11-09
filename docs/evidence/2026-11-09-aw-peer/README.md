# ActivityWatch 主机作为局域网数据源：验证与门（2026-11-09）

需求：桌面端 aw-qtui 的屏幕使用数据也要同步进健康运动。它**可能就在本机**，但代码要按
局域网那套写——后续局域网里会加别的 AW 主机，不能把目标写死成 `127.0.0.1`。

改动分两个仓库：

- **aw-qtui**（独立仓库，本机在 `Desktop/activitywatch/aw-qtui`）：新增 `VigorHubPeer`，
  补上「被发现 / 被拉取」半边。设计文档在那边的
  `docs/设计-VigorHub局域网对等-2026-11-09.md`。
- **本仓库**：`lan.rs` 把发现过滤抽成纯函数 `peer_from_announce` 并钉门，
  `model.rs` 加 `Peer::device_type_label()`，`ui/app.rs` 用它显示「电脑使用」。

## 两条协议约束（跨仓库，两边各自钉了门）

1. **`device_type` 必须是 `aw`，不能是 `desktop`。**
   `peer_from_announce` 把 `desktop` 宣告整条丢掉：另一台健康运动 hub 的 `/snapshot`
   明确回 404 `ok:false`（桌面端不对外提供快照），互拉只会刷屏失败。
   手机侧 `multicastScan` 只认 `desktop`，所以它也不会把 AW 主机误当同步目标。
2. **指纹派生命名空间必须不同。** hub 用 `health-motion|{主机名}|{用户名}`，
   aw-qtui 用 `aw-qtui|{主机名}|{用户名}`。两者常跑在同一台机器同一个用户下，
   指纹若相等，hub 会把本机 AW 当成自己的环回宣告丢掉——同机传输就整条不通。

## 桌面端（本仓库）的门

`cargo test`：**75 passed / 0 failed**。本轮新增 8 条：

| 测试 | 钉住的东西 |
| --- | --- |
| `aw_announce_is_discovered_as_pullable_peer` | `aw` 宣告会被发现成可拉取的对端 |
| `phone_announce_is_still_discovered` | 原有手机链路没被改坏 |
| `desktop_announce_is_ignored_because_it_serves_no_snapshot` | 另一台 hub 不被当成数据源 |
| `own_fingerprint_announce_is_ignored` | 自身环回宣告被丢掉 |
| `malformed_announce_is_ignored` | 坏报文不 panic |
| `aw_fingerprint_namespace_differs_from_hub` | 本地独立重算两套 FNV，断言不相等 |
| `pull_once_ingests_aw_snapshot_from_companion` | 真起 `tiny_http` 服务、真走 `pull_once`，断言 `source == "pull:127.0.0.1"`、应用名、秒数、游标条数 |
| `peer_device_type_label_is_human_readable_and_keeps_unknown_types` | 界面显示人话，未知类型原样透出而不是空白 |

顺带修了一个夹具缺陷：`push_event_carries_peer_ip` 与新的 `pull_once_…` 都往进程全局
`LAN_TX` 里 `set_sender`，并行跑时互相踩，第一次跑出 74/1（`应产生 SnapshotReceived 事件: Closed`）。
两条测试共用一把 `static SENDER_LOCK: Mutex<()>` 之后 75/0。
**后台包装报的退出码是 0，失败那次也是 0**——结论只认 `test result:` 那一行。

## aw-qtui 侧的门

`just peer-selftest`：**fail=0 skip=0**，48 条 PASS，全文见 [peer-selftest.txt](peer-selftest.txt)。
分段：身份 4 条、报文形状 10 条、路由纯函数 8 条、真 TCP 15 条（另 3 条 `[INFO]` 诊断）、
真组播 5 条、起停 6 条。

真网络那几段是**真起服务、真发组播**，不是 mock：

- 真 TCP 客户端打 `/info` 与 `/snapshot`，断言 `/info` 报的端口就是实际监听端口。
- 真组播接收 socket 绑 `224.0.0.167:53317`（`ShareAddress | ReuseAddressHint`），
  在所有可组播网卡上加组，8 秒窗口内**按自己的指纹认领**宣告。
  本轮 `own=1 foreign=2`——共享组里还有 hub 和 LocalSend 在宣告。
  第一版夹具拿「收到的第一个数据报」当自己的，量到的是别人的身份，5 条全红；
  按指纹过滤之后才绿。典型的「先怀疑自己的夹具」。
- 硬门 `peer.bindAddress() == QHostAddress::Any`：读 `listen()` 之后的真实 socket 状态，
  证明监听是通配而不是只绑回环。这条不受防火墙影响，是「本机传输也走局域网那套代码」
  的可判定证据。

### 进程内非回环探测降级成诊断信息

自测进程连本机自己的 WLAN IPv4 会 5 秒超时（`state=0`），虚拟网卡那条也一样。
一度把它当成「监听只绑了回环」的缺陷，查防火墙没查出所以然（WLAN 是 Public，
但已经有两条针对该 exe 路径的 Enabled Inbound Allow 规则，而且 hub 在同一个地址上 curl 得通）。

**决定性反证**：正在跑的真实 hub 自己的持久日志里有

```
11-09 06:13:08 ok 已合并来自 pull:192.168.x.x 的数据
11-09 06:17:37 ok 已合并来自 pull:192.168.x.x 的数据
```

`.246` 就是本机 WLAN 地址。也就是说 hub 通过组播发现了自测起的 `aw` 对端，
并**跨进程**从这个地址拉到了数据——监听确实是通配可达的，红的是进程内那条探测腿。
原始日志在 [raw/hub-log-sync.txt](raw/hub-log-sync.txt)。

所以现在：绑定地址当硬门，进程内非回环探测只打印 `[INFO]`。
但探测本身带 control 自证——另起一个**只绑 `LocalHost`** 的 `QTcpServer`，
用同一个 `httpRoundTrip` 从回环打它必须 200，并断言它的 `serverAddress()` 真的是 `LocalHost`。
这三条 control 红了才说明是夹具坏了。

### mutant 门

见 [mutant-gate.txt](mutant-gate.txt)，判定 `GATE_PASS`。三臂都在源码副本上跑，共享树没动：

| 臂 | 改动 | 结果 |
| --- | --- | --- |
| control | 无（sha256 与 `src/vigorhubpeer.cpp` 相等） | `fail=0 skip=0 exit=0` |
| mutant-bind | `listen(QHostAddress::Any, 0)` → `listen(QHostAddress::LocalHost, 0)`，1 行 / 共 274 行 | `fail=2 exit=1`，红在 `listener is bound to Any` 与 `restart still binds Any` |
| mutant-fp | 指纹种子 `aw-qtui\|` → `health-motion\|`，1 行 | `fail=1 exit=1`，红在 `fingerprint differs from hub namespace` |

两个 mutant 都红在**预期的那一条**上，没有误伤别的检查。

## 构建产物身份

`just build`（Release，`build/`）：

```
[2/5] Building CXX object CMakeFiles\awqtui.dir\src\vigorhubpeer.cpp.obj
[5/5] Linking CXX executable awqtui.exe
```

`build/awqtui.exe`，2548224 字节，2026-11-09 14:34:43 +0800。
从产物字节里回读身份串：`aw-qtui|`（UTF-16LE）**在**，`health-motion|`（UTF-16LE）**不在**，
`/api/health-motion/v1/snapshot` 与 `224.0.0.167`（UTF-8）都在。
所以新对等代码与正确的指纹命名空间确实进了这份二进制，不是只改了源码。

> `build-verify/` 里那份 `awqtui.exe` 是 2026-09-23 的旧产物，它的 `CMakeCache.txt`
> 记的源目录还是仓库搬家前的旧位置（`Desktop/aw-qtui`），`just build Release build-verify`
> 会直接报 CMake 源目录不匹配而失败（**包装退出码仍报 0**）。本轮没动它，改用当前路径的 `build/`。

## 本轮我自己造成的数据污染，已清理

第一版自测在真网络那几段挂的是**假快照**（`day=20000`、`app="自测"`、游标 `{"bucket":"b","last_id":3}`）。
宣告一发出去，同机跑着的真实 hub 就发现并按 60 秒节拍真的来拉，把假数据并进了
`%LOCALAPPDATA%\health-motion\state.json`。

- **使用聚合没脏**：`day=20000` 早于 180 天裁剪线，`prune_usage` 直接挡掉。
  清理前后都是 121 行、来源只有 `desktop`、真实游标
  `aw-watcher-window_<主机名>` 的 `last_id` 正常前进。
- **游标脏了一条**：`aw_cursors` 里多出 `{"bucket":"b","last_id":3}`。
  归属确认：`../2026-11-09-oppo/raw/state-baseline.json` 与 `state-final.json` 里都没有 `b`，
  只有 `probe` 和真实桶——所以 `b` 是本轮新增的，`probe` 是本轮之前就存在的，没动它。
- **堵源头**：真网络各段改用空 provider `{"aw":{"app_usage":[],"cursors":[]}}`。
  假数据的逐字节断言只留在纯函数 `routeRequest` 段（那里不联网，谁也拉不到）。
  空数组走 `merge_usage_full` / `merge_usage` 都是 no-op，只触发一次裁剪。
- **清残留**：hub 在跑时每 60 秒从内存重写 `state.json`，直接改盘会被覆盖。
  所以先备份（`raw/state-before-cleanup.json`），按 PID 停掉 165344，
  用精确锚点删掉那一个数组元素（断言锚点只命中 1 次、其余每个顶层字段 JSON 相等、
  游标条数正好少 1、回读与写入逐字节相等），再以 PID 170400 重启。
  重启后经过 4 轮以上真实归并，`b` 没有回来。

## 还没做的

- **没装机、没 bump 版本。** 运行中的仍是 `C:\workshop\aw-qtui-0.1.43\awqtui.exe`（PID 167608），
  不含 `VigorHubPeer`；桌面端跑的也仍是 `health-motion-0.1.4`，不含本轮 `peer_from_announce` 重构。
  装机要先点头，且 aw-qtui 的版本号必须跟着 bump——新旧内部版本相同时单实例仲裁走同版本分支，
  交接会无声失败（justfile 的 `bump-version` 注释写了原因）。
- **hub 反向发现 AW 主机去回填推送地址**没做。推送地址仍由用户在 aw-qtui 页面里填。
- **多主机来源标识**已留口子（`vigorhub/sourceLabel`，默认 `desktop`）但没在真·第二台 AW 主机上验过。
  默认值必须保持 `desktop`：`(day, source, app)` 是替换键，换标识会让同一天的数据另起一份、总量算重。