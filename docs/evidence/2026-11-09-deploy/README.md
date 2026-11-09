# 2026-11-09 三端装机与 lanpub 发布

本轮把前五轮验证过的改动真正装到机器上：桌面 hub 0.1.5、aw-qtui 0.1.44、
手环管家 2.1.1（versionCode 20），并把 2.1.1 的 APK 加进局域网仓库。
`raw/` 下是原始输出（含设备标识与本机 LAN 地址，已被 `.gitignore` 排除）；
本文件只留可提交的结论与数字。

## 桌面两端

| 程序 | 版本 | 路径 | PID | 启动时间 | 识别依据 |
| --- | --- | --- | --- | --- | --- |
| health-motion | 0.1.5 | `C:\workshop\health-motion-0.1.5\health-motion.exe` | 176144 | 18:53:25 | exe 内嵌 FileVersion=0.1.5 |
| aw-qtui | 0.1.44 | `c:\workshop\aw-qtui-0.1.44\awqtui.exe` | 31716 | 19:02:18 | 目录名 + CMake `project(... VERSION 0.1.44)` + exe mtime 18:59:27 |

`awqtui.exe` 的 VERSIONINFO 是 0.0.0（Windows 资源没接版本号），所以它靠目录、
源码版本和产物时间三件一起认，`raw/desktop-versions.txt` 里存了 exe 的 sha256。

装机后实际生效的链路（19:26 与 19:35 两次组播抓包）：

| 宣告方 | device_type | 端口 | 周期 | 备注 |
| --- | --- | --- | --- | --- |
| 健康运动（本机） | desktop | 18765 | 2.0 秒 | 14 秒内 5 条 |
| ActivityWatch（本机） | aw | 37644 | 2.0 秒 | 0.1.44 新开的对等半边 |
| 手环管家（OPPO，2.1.1） | phone | 34437 | 2.0 秒 | 重启后端口从 37269 变 34437，宣告跟着变 |
| 手环管家（小米，旧版） | phone | 40497 | 2.0 秒 | 未升级，行为不变 |

hub 持久日志里 `pull:` 三条来源同驻，节拍 57–61 秒；OPPO 重启（19:33:58）后
11:35:10、11:36:11（UTC）连续两次拉取都 ok，说明升级/重启不会让发现链路掉线。

## 手环管家 2.1.1（versionCode 20）

| 项 | 值 |
| --- | --- |
| APK | `dist/shouhuan.apk`，15540861 字节，sha256 `703ac7b8…419eeb` |
| 安装 | `adb install -r`，Success；lastUpdateTime 19:24:23，firstInstallTime 2026-01-01 |
| 包/uid | `com.mibandhub.app` / 10502 |
| 外观 | release（`run-as` 依旧被拒 / `flags=[ HAS_CODE ALLOW_CLEAR_USER_DATA ]`） |
| TCP 监听 | `0.0.0.0:34437`（`/proc/net/tcp6` 0x8685，uid 10502），第一次启动时为 37269 |
| 组播锁 | `Multicaster{relay-discovery uid=10502}` 持有（对照：`mdns-android uid=10095`） |
| 启动日志 | `LanRelayServer: 局域网伴随服务已启动 :34437，指纹 6e8acb8f…aee4c6` |

**关于 mock→lan 迁移日志**：升级后第一次启动（19:24:59）的 logcat 里没有
`RelayPrefs: 历史遗留的模拟中转已迁移为局域网中转（schema=1）` 这一行，
但同一进程 0.3 秒后就起了 `LanRelayServer`。事后复盘：装包（19:24:23）会触发
桌面组件绑定，可能已经把 App 进程拉起来跑过一次迁移，而我们在 19:24:57 才
`logcat -c`，那一行落在被清掉的窗口里；主进程启动时 `relay_schema_version` 已是 1，
迁移按设计不再重复跑、也不再打日志。这一点**没能留下直接证据**（release 读不到
`/data/data/.../datastore/relay.preferences_pb`），所以本轮只声明「升级后处于
LAN 态」，不声明「亲眼看见迁移分支执行」。迁移分支本身仍由 7 个 JVM 测试覆盖
（含 mock→lan、已是 lan 不覆盖用户选择、版本键落盘），见 shouhuan 仓库
`app/src/test/.../RelayMockToLanMigrationTest.kt`。

## lanpub

`lanpub add dist/shouhuan.apk` 走完整索引（`fdroid update --create-metadata
--rename-apks --nosign --pretty`，约 7 分钟），仓库里新增：

| 项 | 值 |
| --- | --- |
| 文件 | `lanrepo/repo/com.mibandhub.app_20.apk`，15540861 字节 |
| sha256 | `703ac7b82080f1b98c1fb04befa4db93804db64a8169a2e79cbe389687419eeb`（与 dist 一致） |
| 索引 | `com.mibandhub.app` 现有 vc17/18/19/20 四个构建，一个 versionCode 一份二进制 |
| 自检 | `索引里共 22 个包 / 101 个构建`、`索引点名的文件全在仓库里` |

## 本轮没做的

- OPPO 上 `relay_enabled` 等落盘值读不到（release + 无 root），只能从监听、组播锁、
  宣告和 hub 拉取四条外部行为推断 LAN 态。
- 已丢的 185 行手机 AW 数据仍未重拉：要清 `aw_cursors` 里小米那条游标并删对应
  usage 行，再让 hub 重拉；小米这次只有 Wi-Fi 在组播里，ADB 没连上，留到下次。
