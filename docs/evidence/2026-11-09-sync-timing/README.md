# 2026-11-09 18:41 同步稳态复查与冷启动速度基准

需求：手机连上之后复查同步现状，并量一下「刚启动时的同步速度」——LocalSend 的连接
同步是秒级的，要确认本方案同一量级、没有隐藏的长等待。

**全部是只读探测**：不重启窗口、不点手机 UI、不写 `state.json`、不起假对端、不发 POST。
测量脚本只 `bind` 组播端口收宣告，然后发 `GET`。没有对数据产生任何写入，也没有
重演第三轮那次「自测假快照污染 state.json」的问题（真网络段不挂 provider）。

## 环境

| 项 | 值 |
| --- | --- |
| 桌面 hub | health-motion 0.1.4，`C:\workshop\health-motion-0.1.4\health-motion.exe`，PID 170400 |
| 进程启动 | 2026-11-09 14:39:40（**本次复查期间未重启**），exe mtime 11-07 23:27:42（旧构建） |
| 桌面 aw-qtui | 0.1.43，PID 167608（旧构建，无 `VigorHubPeer`） |
| 桌面监听 | TCP `0.0.0.0:18765`、UDP `0.0.0.0:53317`（与 LocalSend PID 125284 共存） |
| 手机 LAN 源 | 小米 23054RA19C，`192.168.x.x`，「手环管家」`:40497` |
| ADB 设备 | `***REMOVED***`、`***REMOVED***`（OPPO）；均不在组播宣告里 |
| 组播 | `224.0.0.167:53317`，桌面 WLAN 出口 `192.168.x.x` |

## 方法

四组互不干扰的只读测量：

1. **组播抓包 16 秒**：`SO_REUSEADDR` 绑 `0.0.0.0:53317`，`IP_ADD_MEMBERSHIP`
   指定 WLAN 出口 IP，逐条记录到达时刻与宣告 JSON，算周期与在线设备清单。
2. **端点计时**：`curl --noproxy '*'` 各打 3 次 `GET /info` 与 `GET /snapshot`。
   必须带 `--noproxy '*'`，否则本机 `NO_PROXY` 之外的局域网地址会走代理，
   表现成 `HTTP=000`，看起来像设备不通。
3. **冷启动路径复刻**：独立 Python 脚本，从 `bind` 组播开始计时 → 收第一条手机宣告
   → 立刻用 `http.client` 直连 `GET /snapshot`（不经代理）→ 记录三段耗时，重复 4 轮。
   这复刻的是 hub 启动时的网络路径，不含 hub 内部 3 秒轮询，所以是**下界**。
4. **持久日志节拍**：读 `state.json` 的 `log`（200 条环形缓冲），按分钟聚合 pull，
   统计相邻间隔、warn/error 条数与设备上下线转折。

## 结论

| 判定 | 结果 |
| --- | --- |
| 同步健康 | 193 次 `pull:192.168.x.x` + 7 次 push，全 ok、0 warn / 0 error；数据条数与第四轮逐项相同 |
| 发现速度 | 宣告周期 1.95 / 2.05 秒，首条到达 0.51–1.17 秒，与 LocalSend 同量级 |
| 传输速度 | `/info` 0.03–0.17 秒；51,877 B 全量快照 0.59–1.18 秒 |
| 协议层首次同步 | **1.41 / 1.62 / 1.85 / 2.31 秒，均值 1.80 秒** |
| 真实冷启动 | 加上 hub 内 `start_auto_sync` 的 3 秒轮询，上界约 **2–5 秒**；历史真机证据 4 秒 |
| 稳态刷新 | 57–61 秒（`AUTO_PULL_INTERVAL_SECS=60`），刻意限频，不是性能缺陷 |
| 当前 LAN 源数 | 1（「手环管家」）；gymbuddy 自 18:03 起停止宣告 |
| adb 连上的两台 | 不参与 LAN 同步——LAN 只认组播宣告，符合协议 |

差异只在「刚连上手机想立刻看到新数据」：后台 60 秒限频 + `upsert_peer` 不重置
`LAST_AUTO_PULL` + 失败静默，最坏等 60 秒。见
[KNOWN-ISSUES 第 14、15 条](../../KNOWN-ISSUES.md)。

## 复现命令

Git Bash，前置：hub 与手机在同一 WiFi、手机 App 的局域网中转已开。

```sh
# 1. 抓 16 秒组播，量宣告周期与在线设备
python - <<'PY'
import socket,struct,time,json,collections
MCAST,PORT,LOCAL='224.0.0.167',53317,'192.168.x.x'
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM,socket.IPPROTO_UDP)
s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
s.bind(('',PORT))
s.setsockopt(socket.IPPROTO_IP,socket.IP_ADD_MEMBERSHIP,
             struct.pack('=4s4s',socket.inet_aton(MCAST),socket.inet_aton(LOCAL)))
s.settimeout(1.0)
t0=time.time(); rows=[]
while time.time()-t0<16:
    try: data,addr=s.recvfrom(65535); rows.append((time.time(),addr[0],data))
    except socket.timeout: pass
by=collections.defaultdict(list)
for t,ip,d in rows:
    j=json.loads(d.decode('utf-8','replace'))
    by[(ip,j.get('alias'),j.get('device_type'),j.get('port'))].append(t)
for k,ts in by.items():
    print(k,'n=',len(ts),'gaps=',[round(b-a,2) for a,b in zip(ts,ts[1:])])
PY

# 2. 端点计时（端口以组播宣告里的 port 为准，冷启动后会变）
curl -s --noproxy '*' -m 8 -o /dev/null \
  -w 'time_total=%{time_total}s connect=%{time_connect}s http=%{http_code} bytes=%{size_download}\n' \
  http://192.168.x.x:40497/api/health-motion/v1/info

# 3. 冷启动路径计时（4 轮），脚本见 timing-raw.txt 的「脚本」段
```

## 文件

根目录可入库，都是脱敏后的汇总数字与诊断输出，不含完整健康数据。

| 文件 | 内容 |
| --- | --- |
| `README.md` | 本文件：环境、方法、结论、复现命令 |
| `timing-raw.txt` | 四组测量的原始输出 + 冷启动计时脚本全文 |
