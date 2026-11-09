# 小米 23054RA19C：手环上传链路真机验证（2026-11-09）

KNOWN-ISSUES 第 1 条（「模拟中转」跨升级残留）修完之后，在这台机器上把上传重新跑通并取证。
原始 dump 在 [raw/](raw/)（已 gitignore，含 BLE MAC 与健康数据，不入库）。

## 环境

| 项 | 值 |
| --- | --- |
| 设备 | Xiaomi 23054RA19C（`pearl`），Android 15 / API 35 |
| adb 序列号 | `***REMOVED***` |
| 包名 | `com.mibandhub.app` |
| 装机前 | versionCode 19 / versionName 2.1.0，release 包（`run-as` 被拒），lastUpdateTime 2026-11-08 00:24:40 |
| 装机后 | versionCode 19 / versionName 2.1.0，**debug** 包（`flags=[ DEBUGGABLE HAS_CODE ALLOW_CLEAR_USER_DATA ]`），lastUpdateTime 2026-11-09 14:42:24 |
| 桌面端 | `C:\workshop\health-motion-0.1.4\health-motion.exe`，本轮重启后 PID 170400 |

版本号没动（vc19 / 2.1.0），装的是同一版本号的 debug 构建，签名与原装机 release 一致，
`install -r` 直接成功、数据保留。

## 产物身份：构建出来的和装进去的是同一份字节

```
BUILD SUCCESSFUL in 11m 41s
38 actionable tasks: 20 executed, 18 up-to-date
```

| | |
| --- | --- |
| 构建产物 | `app/build/outputs/apk/debug/app-debug.apk`，23079509 字节，2026-11-09 14:22:08 +0800 |
| sha256（本机） | `30dfeb498a3f2de5b86ce77ef1043c836b70b70f17a81c3e512e6ba24716808d` |
| sha256（机内 `pm path` 指向的 `base.apk`） | `30dfeb498a3f2de5b86ce77ef1043c836b70b70f17a81c3e512e6ba24716808d` |

两个哈希逐字符相等，所以「跑的是不是新代码」这一格不靠时间戳猜。

## 这台机器本来就是 LAN，不是遗留 MOCK

装机后**第一次冷启动之前**先把 `relay.preferences_pb` 原样取出来（`adb exec-out run-as … cat`，
用 `exec-out` 而不是 `shell`，后者会把 `0x0a` 翻成 `0x0d 0x0a`，239 字节的二进制被读成 256 字节）：

| 键 | 启动前（239 字节） | 启动后（267 字节） |
| --- | --- | --- |
| `relay_mode` | `lan` | `lan` |
| `relay_enabled` | `true` | `true` |
| `relay_auto_sync` | `false` | `false` |
| `relay_interval_min` | `15` | `15` |
| `relay_server_url` | `http://192.168.x.x:18765` | 同 |
| `relay_alias` | `手环管家` | 同 |
| `relay_last_sync_at` | `1794044391363`（2026-11-07T09:39:51Z） | 同 |
| `relay_last_result` | `ok:3242:51861` | 同 |
| `relay_schema_version` | **缺失** | **1** |

迁移确实跑了（版本键从无到 1），但**没有发生 mock→lan 翻转**，因为这台机器存的本来就是 `lan`。
logcat 里没有 `RelayPrefs` 那一行——迁移只在原值是 `mock` 时才打日志。
所以这一格只能证明「迁移会跑、且不动用户其它配置」，证明不了翻转本身。

## 翻转本身：把真实遗留状态种回去再冷启动

OPPO PHZ110 上实测到的遗留状态是「`relay_mode="mock"` + 没有版本键」。这台小米没有，
于是**用上面那份真实的 239 字节做底，只改 `relay_mode` 的值**，造出 240 字节的夹具
（`raw/relay-legacy-fixture.preferences_pb`）。除这一个值以外，每个键、每条上次同步结果
都是这台机器自己的数据，不是我编的。

写进去之后先回读断言逐字节相等，再冷启动：

```
fixture   sha256=0175d7a3210bcf58c6aad9cfff3527e3c6d909f03cff46523f1147675110d699
on-device sha256=0175d7a3210bcf58c6aad9cfff3527e3c6d909f03cff46523f1147675110d699
```

启动后：

```
11-09 14:48:39.934  I RelayPrefs:      历史遗留的模拟中转已迁移为局域网中转（schema=1）
11-09 14:48:39.957  I LanRelayServer:  局域网伴随服务已启动 :38311，指纹 0000…f813
```

prefs 变成 267 字节，`relay_mode=lan` + `relay_schema_version=1`，
并且与「自然启动后」那份 **`cmp` 逐字节相同**——迁移没有顺手改任何别的键。

**这是注入的夹具，不是天然长出来的遗留设备。** 天然的那台是 OPPO，见
[../../VERIFICATION.md](../../VERIFICATION.md) 与 `../2026-11-09-oppo/`。

## 一次性：用户在本版本里主动选回模拟，不会被拽回来

迁移只应该在版本键落后时跑。第二臂把 `relay_mode` 改成 `mock` 但**保留 `relay_schema_version=1`**
（268 字节），回读断言相等后冷启动：

| 观测点 | 结果 |
| --- | --- |
| `RelayPrefs` 迁移日志 | **没有** |
| `LanRelayServer` 启动日志 | **没有** |
| prefs 字节 | 与夹具 `cmp` 相同，一个字节没动 |
| 桌面 `curl http://192.168.x.x:38311/api/health-motion/v1/info` | `http_code=000`，curl 退出码 7（连接被拒） |

最后一条是行为侧的红灯对照：模拟模式下手机真的不监听，不是「日志没打但服务还在」。

随后把 267 字节的 `lan + schema=1` 原样写回、冷启动，服务于 14:50:30.589 起在 `:40497`，
**没有**再打迁移日志（版本键已满，符合一次性语义）。现场恢复到验证前的配置。

## 上传跑通：桌面端每 60 秒拉一次，条数不涨

手机自报端口每次冷启动都变（44103 → 38311 → 40497），桌面端靠组播宣告重新认端口，
不需要手填。三次换端口之后都拉到了：

```
11-09 06:47:30 ok 已合并来自 pull:192.168.x.x 的数据   <- :44103
11-09 06:49:33 ok 已合并来自 pull:192.168.x.x 的数据   <- :38311（遗留夹具迁移后）
11-09 06:50:33 ok 已合并来自 pull:192.168.x.x 的数据   <- :40497（恢复后）
```

（桌面日志时间戳是 UTC，本地 +8；KNOWN-ISSUES 第 5 条。）

手机 `/snapshot` 与桌面 `state.json` 逐项对：

| | 手机快照 | 桌面归并后 |
| --- | --- | --- |
| 字节数 | 51877 | — |
| `band.sleeps` | 46 | 46 |
| `band.hr_samples` | 1195 | 1195 |
| `band.measures` | 1 | 1 |

从 06:35 到 06:50 共 14 次成功拉取，三个计数一条没涨——全量替换合并是幂等的。
`/info` 自报 `device_type=phone`、`port` 与实际监听端口一致、`protocol=http`。

## JVM 侧的门（离线，先于真机）

`RelayMockToLanMigrationTest` 7 条，走的是生产读取路径 `relayConfigFrom`，不是测试里复刻的判断。
control + mutant 两臂在源码副本上跑，共享树没动：

| 臂 | 结果 |
| --- | --- |
| control（逐字节相同的副本） | `tests=7 skipped=0 failures=0 errors=0` |
| mutant（把迁移里的 `this[RelayKeys.MODE] = "lan"` 改回 `"mock"`） | `tests=7 failures=3`，红在 `legacyMockBecomesLanThroughProductionReader` / `freshInstallIsStampedLan` / `migrationLeavesEveryOtherKeyUntouched` |

判定 `MUTANT_RED_ON_EXPECTED_TEST` → `GATE_PASS`。

## 没覆盖到的

- **App 级主动推送（手机 → 桌面 POST）这一格仍未在真机触发。** 本轮全部成功记录都是
  桌面主动 `GET /snapshot`（`pull:`），没有一条 `push:`。要补这一格得在 App 里点一次
  「立即同步」或让它自动同步到点（本机 `relay_auto_sync=false`）。
- **天然遗留设备上的翻转**只有 OPPO 那一例，且当时是「发现问题」而不是「验证修复」；
  修复后的翻转证据来自本轮注入的夹具 + JVM mutant 门。
- **蓝牙权限**：装机后 `BLUETOOTH_CONNECT: granted=false`，所以本轮没有新采集手环数据，
  拉的是机内已存的 46 / 1195 / 1。上传链路本身与蓝牙无关。
- **MIUI 后台冻结**未测。OPPO 的 ColorOS 冻结问题（KNOWN-ISSUES 第 6 条）在这台机器上
  没有对应观测，不能假设不存在。

## 复现命令

```bash
export MSYS2_ARG_CONV_EXCL='*'
D=***REMOVED***

# 产物身份
sha256sum app/build/outputs/apk/debug/app-debug.apk
adb -s $D install -r app/build/outputs/apk/debug/app-debug.apk
P=$(adb -s $D shell pm path com.mibandhub.app | tr -d '\r' | sed 's/^package://')
adb -s $D shell sha256sum "$P"

# 读中转配置（debug 包才走得通；二进制必须用 exec-out）
adb -s $D exec-out run-as com.mibandhub.app cat files/datastore/relay.preferences_pb > relay.pb

# 冷启动 + 迁移日志
adb -s $D shell am force-stop com.mibandhub.app
adb -s $D logcat -c
adb -s $D shell monkey -p com.mibandhub.app -c android.intent.category.LAUNCHER 1
adb -s $D logcat -d -s RelayPrefs:* LanRelayServer:*

# 写夹具时注意引号：重定向必须在 run-as 里面，否则由外层 shell（uid=shell，cwd=/）执行
adb -s $D push fixture.pb /data/local/tmp/relay-fixture.pb
adb -s $D shell chmod 644 /data/local/tmp/relay-fixture.pb
adb -s $D shell "run-as com.mibandhub.app sh -c 'cat /data/local/tmp/relay-fixture.pb > files/datastore/relay.preferences_pb'"

# 桌面侧拉取与计数
curl -s --noproxy '*' http://192.168.x.x:<手机自报端口>/api/health-motion/v1/info
```