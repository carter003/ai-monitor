# AI 线路延迟与丢包：调查记录与根因

日期：2026-11-14（§1–§9），2026-12-06 追加 §10–§11，2026-12-13 追加 §12

**DNS 现状见 §12。** Windows 使用 NRPT 和 mosdns。已移除 WSL 分域规则，原生 DNS 隧道待 WSL 虚拟机重启验收。§11.6 会撤销早期定时器修复，本轮单独回滚见 §12.4。
范围：本机 WSL2 + Windows 11 主机网络路径、`ai-monitor` 线路探测、Codex 真实调用链
状态：**§1–§9 是历史调查**；§10 的第一版 `rt mtu` 修复于 2026-12-06 应用，但全面复查发现仍依赖目的地址的临时 PMTU 缓存。**§11 已补全公网 IPv4 TCP 冷连接 MSS 修复，并完成 DNS 幂等恢复、闲置 WSL VPN daemon 停用、Windows WPAD 关闭及 IPv4 优先配置与验收。** VPN 服务端 IPv6 转发仍未修复；Windows 地址优先级也不能约束所有应用自带的连接竞速算法，详见 §11。

---

## 1. 结论摘要

用户现象：AI 线路面板连通率 76.7%–83.3%，Codex 偶发中断连接、建连 1500–2000ms。

三个结论：

1. **面板测不出"哪一段丢包"。** `100% − 连通率` 是探测失败率，不是丢包率；TCP 重传会掩盖真实丢包，DNS/TLS 错误也会导致探测失败（`crates/ai-monitor/README.md:265`）。面板只是"丢包驱动超时"的结果，不是原因。
2. **丢包集中在 Windows 主机之后的 ISP 国际出口，慢在 TCP/TLS 握手段，不在服务端响应。** 内核计数 `TCPSynRetrans=37124`、`TCPTimeouts=42440` 与 12 次连接中 2 次 `tcp=1.16/1.18s` 是同一现象（SYN RTO≈1s）。
3. **两次测量差距的根因，不是"同一 VPN 的两种开法"，而是两条完全不同的数据路径。** 用户确认：第 1 次 VPN 开在 WSL 内，第 2 次开在 Win11 主机。WSL 内开是把一条 userspace UDP 加密隧道叠在已拥塞的出口之上，并附带一整套手工兼容钩子；主机开是内核 Wintun 驱动接管默认路由并做 MSS clamp，WSL 只交出普通 TCP 帧。

| | 第 1 次：VPN 在 WSL 内 | 第 2 次：VPN 在 Win11 主机 |
|---|---|---|
| 丢包 | 20–33% | 0–3.3% |
| RTT 均值 | 160–162ms | 87–97ms |
| 面板「建连」 | 0.52–1.89s，常见 1.5–2s | 0.17–0.22s |
| 受控窗口 `RetransSegs` 增量 | 累计 54315（持续增长） | **+0**（98 次新建连接） |

---

## 2. 面板语义（避免误读）

`crates/ai-monitor/src/network.rs` 与 `crates/ai-monitor/README.md:245-265`：

- 「建连」= `%{time_appconnect}`，即 DNS + TCP + TLS 累计；「响应」= `%{time_starttransfer}`，含建连、是累计值，**不是服务端处理时间**（`network.rs:179`、README:257-258）。
- `超时` + `—` = curl 未在 `--max-time 5` 内完成（`network.rs:168`），或 `execute` 的硬超时 `timeout=MIN_INTERVAL=5s`（`network.rs:338`）。**不是某段丢包的读数**。
- 探测为 `--disable` 的无凭据 HEAD、无代理（`network.rs:163-182`）；`ai-monitor`(pid 11265) 与各 `omp` 进程 environ 均无 `*_PROXY`，系统 `ProxyEnable=0`，注册表遗留 `127.0.0.1:1080` 实测未监听。
- `WINDOW = 300s`（`network.rs:27`）：网络恢复后面板旧失败样本最多还要挂 5 分钟才会被 `rate()` 冲掉，**瞬时面板数字不等于当前网络**。

按 10s×30 次=30 样本，76.7%≈7 次失败、83.3%≈5 次失败，与实测 20–33% 丢包、5s 预算只能吸收 2–3 次 1s RTO 重传吻合。

### 两个会误导判断的发现

- **运行的是旧二进制**：`~/.local/bin/ai-monitor`（2026-10-30 构建）含 4 条线路（含 Antigravity）；当前源码 `network.rs:16` 已是 3 条，commit `599e287` 删除了 Antigravity。截图里第 4 行来自旧版。
- **`.wslconfig`**：`autoProxy=false`、`dnsTunneling=false`，WSL2 不继承 Windows 代理。

---

## 3. 真实 Codex 链路 ≠ 面板探测链路

`~/.codex/config.toml` 中 `openai_base_url = http://127.0.0.1:17841/v1`，注释 "Managed by codex-chatgpt-web"。实际是：

```
codex CLI → 本地 bun 桥 127.0.0.1:17841 (pid 1028728)
          → 有头 Chrome 操作 chatgpt.com 网页
          + tunnel-client → api.openai.com 控制面
```

证据：`~/.codex-chatgpt-web/config.json`（`port: 17841`、`browserHost: launcher`、`chromeExecutablePath`）、`tunnel/profiles/codex-chatgpt-web.yaml`（`base_url: https://api.openai.com`）。这是浏览器自动化 + 隧道长连接，与面板直连 HEAD 完全不同路径。诊断里存在 `17-response-stalled-60s.json`，隧道日志有 `elapsed_ms:30820` 的调用与 663 处 `timeout`。**长连接被同一段丢包打成 `TCPTimeouts`/`AbortOnTimeout`，或网页/隧道会话超时**，才是"中断连接"的来源；拿面板的建连/响应去解释它是错配。

---

## 4. 两次测量对比（同一套测量重跑）

### 4.1 丢包与 RTT

| 指标 | 第 1 次（故障） | 第 2 次（健康） |
|---|---|---|
| 丢包 WSL→1.1.1.1（30 包） | 30% | 3.3% |
| 丢包 WSL→1.1.1.1（40 包） | 20% | **0%** |
| 丢包 WSL→104.18.32.47（30 包） | 33.3% | 6.7% → 60 包复测 **0%** |
| 丢包 Windows 主机→1.1.1.1（40 包） | 12% | 2% |
| RTT 均值 | 160–162ms | 87–97ms |
| RTT 最大值 | 215ms | 133ms |
| 网关 172.19.192.1 ping | 100% 丢（Hyper-V 网关不应答 ICMP） | 同左 |

Windows 主机自己也丢 12%，说明**不是 WSL2 的 vSwitch/NAT，而是主机之后的 ISP→国际出口**。三条线路都解析到 Cloudflare anycast（104.18.x / 172.64.x），同一条拥堵链路，所以一起失败、一起超时。

> ICMP 丢包会被中间路由器限速而偏高，但 TCP 重传计数与 1s SYN RTO 跳变是独立证据，确认是真实丢包而非纯 ICMP 假象。

### 4.2 握手与 DNS 分解

| 段 | 第 1 次 | 第 2 次 | 机制 |
|---|---|---|---|
| DNS | 2ms，偶发 159ms / **5.34s** | 0–4ms（网关代理）；直连 1.1.1.1 为 271–283ms | 本地 `127.0.0.53` 缓存命中快；未命中时上游 UDP DNS 重传 |
| TCP connect（12 次） | 0.15s×10，**1.16/1.18s×2** | 0.081–0.128s，无尖峰 | SYN/SYN-ACK 丢失 → 约 1s SYN RTO |
| TLS appconnect（「建连」） | 0.52–1.89s | 0.17–0.22s | 再 1–2 RTT，丢包再叠加 RTO |
| TTFB（「响应」） | 0.97–2.62s | 0.30–0.54s | 服务端 + 累积 RTT |
| 探测结果 | SuperGrok 1 次 DNS 超时、Antigravity 1 次超时（CODE=000） | 全部拿到 HTTP：405 / 404 / 405 / 200 | — |

「建连」从 1.5–2s 降到 ~0.19s，正好是 1s SYN RTO 消失的幅度。第 2 次 8 次完整握手 `tcp=0.082–0.112s`、`tls=0.169–0.224s` 全部平稳。

### 4.3 内核 TCP 计数

| | 第 1 次累计 | 第 2 次累计 | 受控窗口（30 次握手 + 60 ping）增量 |
|---|---|---|---|
| `RetransSegs` | 54315 | 55977 | **+0** |
| `TCPSynRetrans` | 37124 | 37811 | **+0** |
| `TCPTimeouts` | 42440 | 43236 | **+0** |
| `TCPLossProbes` | 11770 | 12653 | **+0** |
| `TCPFastRetrans` | 1227 | 1262 | **+0** |
| `TCPAbortOnTimeout` | 2177 | 2279 | **+0** |
| `AttemptFails` | 4810 | 4842 | **+0** |
| `ActiveOpens` | 312547 | 317319 | +98 |

受控窗口内 `retrans/active_open = 0.000`：98 次新建连接零重传、零超时、零建连失败。

### 4.4 路径变化的旁证

第 2 次 WSL2 侧同步出现：`eth0` MTU **1500→1300**（隧道封装 + MSS clamp 的典型值）、接口收发计数被重置（247543931→36971137 bytes，vNIC 重建）、基线 RTT 直接减半。Windows 侧：

```
AmneziaVPN      WireGuard Tunnel    Up    ifIndex 50   MTU 1376
WLAN            MT7921 Wi-Fi 6      Up    ifIndex 17   MTU 1500
vEthernet (WSL (Hyper-V firewall))        ifIndex 40
default route: 0.0.0.0/0 → ifIndex 50 (metric 0)
               0.0.0.0/0 → 192.168.31.1 (WLAN, metric 0)
```

**没有 HTTP 代理参与**：`ProxyEnable=0`、`1080/7890/7891/10809/20171` 全未监听、shell 与所有相关进程 environ 仍无 `*_PROXY`。这是 L3 路由切换，所以对监控进程里 `--disable` 的裸连 curl 也透明生效。这修正了早期"配 `*_PROXY`"的建议：**走 VPN 路由比配 HTTP 代理更贴合当前链路**，因为真实 Codex 流量是浏览器 + tunnel 多跳，本来就绕开 `*_PROXY`。

---

## 5. 两种 VPN 拓扑的差异（根因）

```mermaid
flowchart TB
  subgraph A["第 1 次：VPN 在 WSL 内（差）"]
    direction TB
    A1[应用 curl / Chrome] --> A2[systemd-resolved<br/>DNS=1.1.1.1 走隧道]
    A2 --> A3["amn0 · amneziawg-go<br/>userspace Go TUN<br/>MTU 1300 + AWG 混淆"]
    A3 --> A4["eth0 · MTU 1500<br/>额外一次 Hyper-V NAT"]
    A4 --> A5[Windows WLAN → 拥塞国际出口]
    A5 --> A6["隧道自己的 UDP 包<br/>仍走同一条坏链路"]
    A3 -.-> A7["amnezia-wsl-fix / host-dns / mtu<br/>手工 repair 钩子 + IPv6 黑洞路由"]
  end
  subgraph B["第 2 次：VPN 在 Win11 主机（好）"]
    direction TB
    B1[应用 curl / Chrome] --> B2["eth0 · MTU 1300<br/>MSS 自动收缩"]
    B2 --> B3[Hyper-V vSwitch → 主机]
    B3 --> B4["AmneziaVPN Wintun<br/>ifIndex 50 · 默认路由 metric 0<br/>MTU 1376 · 内核驱动"]
    B4 --> B5[WLAN → 国际出口]
    B2 -.-> B6["DNS → 172.19.192.1<br/>Windows DNS 代理"]
  end
```

| 层 | WSL 内开（第 1 次） | 主机开（第 2 次） |
|---|---|---|
| 隧道实现 | `amneziawg-go` **userspace Go TUN**，每包两次内核↔用户态穿越，且发生在 Hyper-V 客户机内 | **Wintun 内核驱动** `WireGuard Tunnel`，`ifIndex 50`，默认路由 `metric 0` |
| 封装层数 | 应用 TCP → AWG 加密/混淆 → eth0 → Hyper-V NAT → 主机 → 互联网，**多一跳 NAT** | 应用 TCP → 主机 NAT → Wintun 一次封装 → 互联网 |
| DNS | 配置强制 `DNS = 1.1.1.1, 1.0.0.1`，`amnezia-wsl-fix` 设 `default-route amn0 yes; domain amn0 '~.'` → 全部查询走混淆隧道 | `amnezia-host-dns` 把 DNS 交给网关代理 `172.19.192.1` |
| DNS 实测 | 直连 1.1.1.1 **271–283ms**；故障期 159ms / **5.34s** 尖峰 | 网关代理 **0–4ms** |
| MTU | 内层 `amn0=1300`、外层 `eth0=1500`，**两层不一致**，无主机侧 clamp | 主机 `AmneziaVPN=1376`、`WLAN=1500`，WSL `eth0` 被 clamp 到 **1300**，TCP MSS 同步收缩 |
| IPv6 | AmneziaWG 装 `::/1` + `8000::/1` 黑洞路由，靠钩子删除 | 不存在 |
| 服务稳定性 | `Restart=always, RestartSec=1` 的 daemon 在 22:19:27–42 的 15 秒内重启 13 次；`Failed to connect to network manager via system dbus`；`amnezia-host-dns` 出现过 `status=1/FAILURE`，反复打印 `VPN is absent` | 主机侧无这些钩子 |

### 关键证据文件

- `~/.config/amneziawg/amn0.conf`：`DNS = 1.1.1.1, 1.0.0.1`、`MTU = 1300`、`AllowedIPs = 0.0.0.0/0, ::/0`、`PostUp = /usr/local/libexec/amnezia-wsl-fix %i`、`DisableCookies = on`、`RandomTrailers = on`、`MaxHandshakeAttempts = 15-20`、`RekeyTimeout = 3-7`、`PersistentKeepalive = 25-35`、`Endpoint = 56.10.139.102:38895`。
- `/etc/systemd/system/`：`AmneziaVPN.service`、`amnezia-host-dns.service`、`amnezia-mtu.service`、`amnezia-wsl-fix@.service`。
- `/usr/local/libexec/amnezia-wsl-fix`：sleep 2 等路由建完、设 MTU、删 IPv6 黑洞路由、抢占 DNS 归属、验证 MTU。
- `/usr/local/libexec/amnezia-host-dns`：注释原文 "Avoid two links with `~.` while the VPN comes up"、"The audited VPN currently installs IPv6 default routes without working IPv6"（见 `/etc/default/amnezia-wsl-fix`）。
- `resolvectl status`：当前 `Global DNS Servers: 223.5.5.5 119.29.29.29`，`Link 2 (eth0) Current DNS Server: 172.19.192.1`、`Default Route: yes`。
- `~/.local/share/amnezia-cli/bin/awg-quick`、`amneziawg-go`（userspace 实现）。

### 四个症状逐个对上

**① 丢包 20–33% → 0%，RTT 160ms → 87ms。** WSL 内开 VPN **绕不开坏链路**——隧道自己的 UDP 包仍要从 Windows 主机的国际出口出去。只是把「TCP 丢包能靠重传救」换成了「UDP 握手包丢了要等 rekey」；在 160ms RTT + 抖动的 underlay 上，`DisableCookies=on` + junk/padding 包一丢就是数秒级停顿。主机模式的握手由内核驱动维护，且实测 RTT 减半。

**② 建连 1.5–2s → 0.19s，`TCPSynRetrans` 归零。** 两层 MTU 不一致 + 无 MSS clamp + AWG padding/junk，大包在拥塞链路上更易被丢；ICMP frag-needed 被挡时形成 PMTU 黑洞，`tcp_mtu_probing=1` 只在重传后才启动，于是出现约 1s 的 SYN RTO。主机模式整条 WSL 路径统一 1300。另外 IPv6 黑洞路由让 `curl`/Chrome 先往 `::/1` 发一次再回落 IPv4（Happy Eyeballs），本身就是 1–2s 级延迟。

**③ DNS 159ms / 5.34s 超时 → 0–4ms。** WSL 配置把所有解析塞进混淆隧道去 1.1.1.1；主机模式走 Windows DNS 代理。SuperGrok 那次 `DNS=5.344379` 导致的 `CODE=000` 超时就是这么来的。

**④ 连通率 76.7%/83.3% 与「中断连接」。** 探测 `--max-time 5`、`execute` 硬超时 5s，正好兜不住 AWG 的 3–7s rekey + 5s DNS 重试；真实 Codex 长连接被同一段丢失打进 `TCPAbortOnTimeout`。

> **推断标注**：用户明确给出「第 1 次 VPN 在 WSL 内、第 2 次在 Win11 主机」这一事实，为 ground truth。第 1 次测量时未采集 WSL/Windows 网卡快照；WSL 内隧道的运行时细节（userspace TUN、DNS/MTU/IPv6 钩子）由本次读到的残留配置、systemd 单元与 journal 重建，不是第 1 次的直接快照。此外主机 GUI 配置 `~/.config/AmneziaVPN.ORG/AmneziaVPN.conf`（mtime 11-13 22:21）与 WSL 9 月导出的 `amn0.conf` / `.bak` 端点不同（`56.10.139.102:38895` vs `13.158.141.109:40247`），出口节点可能也不同，此为 `[INFERENCE]`，未直接验证。

---

## 6. 那套钩子本身就是「WSL 内开不可靠」的自证

`/usr/local/libexec/amnezia-wsl-fix`、`amnezia-host-dns`、`amnezia-mtu.service` 存在的原因写在注释里：需要 sleep 2 等 Amnezia 建完路由、要避免两个 link 同时挂 `~.`、要删 IPv6 黑洞路由、要防 `systemd-resolved` 重启后 DNS 归属丢失。这是为了把 Windows 版 AmneziaVPN 的 Linux daemon 硬塞进 WSL2 NAT 而维护的兼容层；主机侧开 VPN 完全不需要它。

---

## 7. 残留风险与建议
> 本节保留历史状态和建议；当前服务状态、已执行变更及回滚以 §11 为准。


**当前残留风险**：`AmneziaVPN.service` 现在仍是 **enabled + active**，但 `ip link` 里没有 `amn0`、`wg`/`awg` 不在 PATH、`amnezia-mtu.service` 是 disabled/inactive、`resolvectl` 显示 DNS 归网关 `172.19.192.1`。即主机 VPN 生效的同时，WSL 里那个 Linux daemon 还在空跑，且 `amnezia-host-dns.service` 也 enabled——它的 `check_gateway` 带 5s `dig` 超时，失败会 `Restart=on-failure, RestartSec=10s` 重试。

**`amnezia-host-dns.service` 不应 disable**（2026-12-06 更正，原文此处建议反了）。它开机时执行 `amnezia-host-dns sync`，在无 `amn0` 的分支里把 eth0 的 DNS 设为网关 `172.19.192.1` 并挂 `~.`；而 `/etc/wsl.conf` 是 `generateResolvConf = false`，`systemd-resolved` 的全局上游只有 `/etc/systemd/resolved.conf.d/fallback.conf` 里的两个 AliDNS。禁用该单元会让 eth0 退回 AliDNS，见 §10.6 的实测。真实残留风险只有两条：单元的 `Restart=on-failure` + `RestartSec=10s` + `StartLimitIntervalSec=0` 在主机 DNS 代理抖动时形成每 10s 无限重试并重写 eth0 DNS；`AmneziaVPN.service` 驻留 112MB、`Restart=always/RestartSec=1`、监听 `/var/run/amneziavpn/.rzxcyC/s`，任何客户端连上该 socket 都能在 WSL 内拉起隧道，与主机 Wintun 形成双隧道。

建议（按收益）：

1. **保持 VPN 只在 Win11 主机开**。`amnezia-host-dns.service` 保留——它是 DNS 走 Windows 代理（4ms）的唯一来源。`AmneziaVPN.service` 仅在确定「以后绝不在 WSL 内开隧道」时才 `systemctl disable --now`，代价是失去 WSL 内隧道能力。
2. 消除 DNS 尖峰：确认 `systemd-resolved` 上游稳定，避免 `amnezia-wsl-fix` 把 `~.` 抢回隧道（`amn0` 不存在时该分支不执行）。
3. 观测层：`--max-time 5` 与 `execute` 的 5s 硬超时在有损链路上偏紧，会把"慢但成功"记成失败；只影响读数，不影响根因。
4. 重新 `cargo build --release` + `install.sh`，让面板与源码（3 条线路）一致。

---

## 8. 复现命令

```sh
# curl 分段分解（与监控探测同参数）
WO='DNS=%{time_namelookup} TCP=%{time_connect} TLS=%{time_appconnect} TTFB=%{time_starttransfer} CODE=%{http_code} IP=%{remote_ip}\n'
curl --disable -s -o /dev/null --head --max-time 6 --connect-timeout 6 \
  --proto '=https' --write-out "$WO" --url https://chatgpt.com/backend-api/codex/responses

# 丢包 / RTT
ping -c 40 -i 0.2 -W 1 1.1.1.1
ping -c 40 -i 0.2 -W 1 104.18.32.47
/mnt/c/Windows/System32/ping.exe -n 40 -w 1000 1.1.1.1

# 内核 TCP 重传计数
awk '/^Tcp:/{h=$0;getline;v=$0;split(h,a," ");split(v,b," ");for(i=1;i<=NF;i++) if(a[i]~/Retrans|ActiveOpens|AttemptFails|EstabResets/) print a[i]"="b[i]}' /proc/net/snmp
python3 - <<'PY'
lines=open('/proc/net/netstat').read().splitlines()
for i in range(0,len(lines)-1,2):
    if lines[i].startswith('TcpExt:'):
        d=dict(zip(lines[i].split()[1:],lines[i+1].split()[1:]))
        print({k:d.get(k) for k in ['TCPSynRetrans','TCPTimeouts','TCPLossProbes','TCPAbortOnTimeout']})
PY

# 路径 / DNS / MTU
ip route; ip link show eth0; resolvectl status
/mnt/c/Windows/System32/netsh.exe interface ipv4 show subinterfaces
/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe -NoProfile \
  -Command "Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Select-Object ifIndex,NextHop,InterfaceAlias"
```

## 9. 证据来源索引

| 类别 | 位置 |
|---|---|
| 探测实现 | `crates/ai-monitor/src/network.rs`、`crates/ai-monitor/src/ui/network.rs` |
| 面板语义 | `crates/ai-monitor/README.md:245-265` |
| WSL 隧道配置 | `~/.config/amneziawg/amn0.conf`、`.bak`、`/etc/default/amnezia-wsl-fix` |
| WSL 兼容钩子 | `/usr/local/libexec/amnezia-wsl-fix`、`amnezia-host-dns`；`/etc/systemd/system/AmneziaVPN.service` 等 4 个单元 |
| 主机 VPN 配置 | `~/.config/AmneziaVPN.ORG/AmneziaVPN.conf`；`AmneziaVPN` Wintun 适配器 |
| Codex 真实链路 | `~/.codex/config.toml`、`~/.codex-chatgpt-web/config.json`、`tunnel/profiles/*.yaml`、`diagnostics/browser-turns/`、tunnel 日志 |
| 运行态 | `/proc/net/snmp`、`/proc/net/netstat`、`ip -s link`、`ss -tlnp`、journalctl |

---

## 10. 2026-12-06 复测：非对称 MSS/PMTU 黑洞（新根因）

日期：2026-12-06
现象：AI 线路面板 Codex 建连 4581ms / 响应 4697ms / 连通率 93.3%，OpenCode Go 70.0%，SuperGrok 86.7%，**AGY 100% 超时、连通率 0.0%**。
结论：**不是线路差、不是探测地址错、不是丢包**——是 WSL 侧的**非对称 MSS/PMTU 黑洞**。与 §1–§9 的「ISP 国际出口丢包」是不同机制。

### 10.1 线路本身健康

| 项 | 实测 |
|---|---|
| ping 1.1.1.1（20 包） | **0% 丢包**，RTT 77.1/79.2/84.7ms |
| DNS（走 `172.19.192.1`） | 3–5ms |
| TCP connect（4 条线路） | 0.079–0.085s，无 SYN RTO 尖峰 |
| 主机 Windows `curl.exe` 同一端点 | TLS 0.83s（chatgpt）、0.56s（cloudflare）、**antigravity.google 200** |
| 内核重传计数（受控窗口） | `RetransSegs` 增量 ≈0 |

### 10.2 延迟全部落在 TLS 第一个入站字节

| 目标 | 默认（`advmss:1448`） | 套接字限定 advmss ≤1336 |
|---|---|---|
| chatgpt.com | TLS 首字节 **4.44–4.55s** | **0.086s** |
| opencode.ai | 4.59–4.72s，偶发 `CODE=000` | 0.087s |
| cli-chat-proxy.grok.com | 4.62–4.93s | 0.087s |
| antigravity.google | **5s 超时，5/5 curl 全失败** | **0.085s** |

- 1.36MB HTTPS 下载：默认 **7.05s** / 限定 MSS 后 **0.82s**（首字节 4.48s vs 0.085s）。
- **出站方向完全正常**：4000 字节 HTTP POST 首字节 0.08s，与 MSS 无关。
- 无 IPv6 路由（`ip -6 route get` → `Network is unreachable`），curl 每次先试两个 IPv6 地址再回落（`Immediate connect fail`）；不是延迟来源。

### 10.3 机制
> 本节的初始机制推断已由 §11 的线上 SYN/ICMP 抓包补充、更正。不能用 `ss advmss` 代替实际 SYN MSS，也不能用 `Icmp:InParmProbs` 判断是否收到 fragmentation-needed。


```mermaid
flowchart LR
  A["WSL eth0<br/>MTU 1500 → advmss 1448"] --> B["Hyper-V NAT<br/>vEthernet MTU 1500"]
  B --> C["主机 AmneziaVPN<br/>Wintun MTU 1376"]
  C --> D["Cloudflare anycast"]
  D -->|较大的 SYN MSS 允许<br/>入站包超过 1376| C
  C -.->|入站 PTB 反馈路径<br/>当时未抓包确认| B
```

- 当时出站路由缓存已经是 `mtu 1376`，`ss` 显示发送 `mss:1324`、`advmss:1448`。这两个套接字字段不是出站 SYN 的抓包读数，不能据此断言线上通告值。
- 过大的 SYN MSS 会允许远端发送超过 VPN MTU 的入站包；已经建立的连接不会因本地后来学到 PMTU 而重新协商 SYN MSS。`[INFERENCE]` 当时数秒延迟与远端重传、缩小报文一致，但未直接抓到远端路径上的 PTB 丢失，不能把它记为已证实事实。§11 后续抓包已证实：冷 SYN MSS1460，网关返回 MTU1376 的 ICMP 后，新连接 SYN 才降为1336。
- 判定证据：把套接字通告 MSS 限到 ≤1336 时握手立刻 0.086s；`TCP_MAXSEG=1324/1336/1340` 全有效，`1400/1448` 全失败（与内核实际 `mss:` 字段对应：`advmss:1448` 失败、`advmss:1312/1324` 成功）。`TCP_NODELAY`、`SO_RCVBUF`、发送前 sleep 均无效 → 排除 Nagle/窗口因素。
- 当时 `Icmp:InParmProbs` 增量0、`ip -s link` 无丢包，只能说明对应计数未增长；**不足以确认没有 ICMP fragmentation-needed 或判定静默丢弃的位置**。
- 主机侧 `ping -l 1372 -f` 需分片、`-l 1340` 通过；WSL 侧 `ping -M do -s 1372` → `sendmsg: Message too long`（路由缓存已生效）。方向不对称正是「出站正常、入站黑洞」的原因。

### 10.4 与 §4「健康」那次的差异

§4.4 记录 WSL `eth0` MTU 被 clamp 到 **1300**，advmss 自动收缩，所以没有这个问题。本次 `eth0` 是 **1500**：vNIC 重建后 clamp 消失，而 `amnezia-mtu.service` 的 `ExecStart=/sbin/ip link set amn0 mtu 1300` 改的是**不存在的 `amn0`**，对 eth0 无效，且该单元是 disabled。主机侧 Wintun 有 MSS clamp，Hyper-V NAT 没有——这是「主机 curl 正常、WSL 慢 50 倍」的分界。

### 10.5 第一版修复（2026-12-06 10:13；冷路径缺口见 §11）

`iptables` 未安装（候选 `1.8.11-2` 可装，内核 `xt_tcpmss.ko`/`iptable_mangle.ko` 已在），但 `/etc/nftables.conf` 与 `nftables.service` 已存在，`nft` 1.1.3 可用。**零新文件方案**：往现有 `/etc/nftables.conf` 追加一个声明式表，`rt mtu` 自适应路径 MTU：

```sh
sudo tee -a /etc/nftables.conf >/dev/null <<'EOF'

table inet mssfix {
	chain out {
		type route hook output priority mangle; policy accept;
		tcp flags syn tcp option maxseg size set rt mtu
	}
}
EOF
sudo systemctl enable --now nftables
```

实际应用后 `/etc/nftables.conf` 的 `table inet mssfix` 与 `table inet filter` 并存；`nftables.service` 为 `enabled` + `active (exited)`，`ExecStart=/usr/sbin/nft -f /etc/nftables.conf` 的 `status=0/SUCCESS` → WSL 重启自动加载，无需额外 unit。

修复后实测（15 次探测，零失败）：

| 线路 | TLS（修复前） | TLS（修复后） | HTTP |
|---|---|---|---|
| Codex | 4.58–4.71s | **0.168–0.185s** | 405 |
| OpenCode Go | 4.59–4.72s，偶发 `CODE=000` | **0.169–0.174s** | 404 |
| SuperGrok | 4.62–4.93s | **0.168–0.176s** | 405 |
| AGY | 5s 超时，5/5 失败 | **0.181–0.262s** | **200** |

TCP 仍 0.081–0.095s、DNS 2–5ms（AGY 首次 94ms 是解析未缓存）。握手段从 ~4.6s 降到 1 次 RTT 量级，证实那 4.4s 全部是入站 MSS 黑洞。

`ss -ti` 里 `advmss:1448` 仍在——那是路由属性，改写发生在 nft 的 `route output` 钩子作用于 SYN 的 TCP option，内核协商出的 `mss:` 已是 1324（`pmtu:1376`）。

当时未采用的方案：修改默认路由的 `advmss` 或降低 eth0 MTU；后者同时影响局域网。`iptables TCPMSS --clamp-mss-to-pmtu` 与第一版 `rt mtu` 一样依赖已知 PMTU，不能在当前冷路由 MTU1500 时保证首个 SYN 足够小，不能再视为冷路径的完整等效修复。

### 10.6 DNS 上游实测（更正 §7 的建议）

| 上游 | dig `chatgpt.com A` |
|---|---|
| `172.19.192.1`（Windows DNS 代理，`amnezia-host-dns` 设置） | **4ms** ×3 |
| `223.5.5.5`（`fallback.conf`） | 79–83ms |
| `119.29.29.29`（`fallback.conf`） | 107–151ms |

当前 `resolvectl`：Global DNS `223.5.5.5 119.29.29.29`（`fallback.conf`），`Link 2 (eth0)` DNS `172.19.192.1` + `DNS Domain: ~.`——后者由 `amnezia-host-dns sync` 的无 `amn0` 分支写入。**禁用 `amnezia-host-dns.service` 会让每次解析多 75–150ms**，所以 §7 原文「disable」的建议是反的。

`amnezia-host-dns` 的两条分支：`amn0` 不存在 → eth0 走网关代理（当前）；`amn0` 存在 → `resolvectl dns amn0 1.1.1.1 1.0.0.1` + `domain amn0 '~.'` + `domain eth0 ''`，即 §4.2 里 271–283ms、故障期 5.34s 尖峰的那条路径。当前 `ip link show amn0` → `Device "amn0" does not exist`，该分支不会执行。

`AmneziaVPN.service` 实测：PID 182、`active (running)`、驻留 **112.1MB**、`Restart=always / RestartSec=1`、`NRestarts=0`、监听 `/var/run/amneziavpn/.rzxcyC/s`、日志持续 `Failed to connect to the network manager via system dbus`。它不会自行建 `amn0`（`~/.config/AmneziaVPN.ORG/AmneziaVPN.conf` 无 autoconnect 键；`~/.config/amneziawg/amn0.conf` 与 `.bak` 仅为静态文件，mtime 2026-09-24）。`amnezia-host-dns.service`：`Restart=on-failure`、`RestartSec=10s`、`StartLimitIntervalSec=0`（无限重试）、`PartOf=systemd-resolved`、`StartLimitBurst=5`。

### 10.7 面板数字对应的读法

- 「建连 4581ms」= 4.4–4.7s 的 TLS 首字节，**不是** RTT 差（TCP 0.080s）。
- 「响应 4697ms」= `%{time_starttransfer}`，含建连的累计值（`network.rs:179`）。
- 「连通率 93.3/70.0/86.7%」= `--max-time 5`（`network.rs:167`）与 `execute` 的硬超时 `MIN_INTERVAL=5s`（`network.rs:28`、`network.rs:275`）偶尔兜不住 4.4s+ 的握手 → 记成失败。
- **AGY 0.0% 不是地址错**：34.111.134.1 可 ping（76ms）、443 可连、主机侧 `curl.exe` 返回 200，仅 WSL 内默认 MSS 必然超时。
- 源码 `network.rs:15-27` 现在是 **4 条线路**（含 `AGY` → `https://antigravity.google/`），已安装二进制 `~/.local/bin/ai-monitor`（2026-12-06 08:49 构建，PID 15485）与之一致——§2 里「旧二进制含第 4 行」的说法已过期。

### 10.8 复现命令（本节专用）

```sh
# 默认 vs 限定通告 MSS 的握手首字节对比
python3 - <<'PY'
import socket,ssl,time
def trial(ip,host,ms):
    s=socket.socket(); s.settimeout(9)
    if ms: s.setsockopt(socket.IPPROTO_TCP,2,ms)
    try: s.connect((ip,443))
    except Exception: s.close(); return 'conn-fail'
    adv=s.getsockopt(socket.IPPROTO_TCP,2); t1=time.time()
    ctx=ssl.create_default_context(); inb,outb=ssl.MemoryBIO(),ssl.MemoryBIO()
    o=ctx.wrap_bio(inb,outb,server_hostname=host); first=None
    try:
        while True:
            try: o.do_handshake(); break
            except ssl.SSLWantReadError:
                d=outb.read()
                if d: s.sendall(d)
                r=s.recv(65536)
                if not r: break
                inb.write(r)
                if first is None: first=round(time.time()-t1,3)
    except Exception: s.close(); return f'advmss={adv} TIMEOUT'
    s.close(); return f'advmss={adv} first={first}'
for host,ip in [("chatgpt.com","104.18.32.47"),("antigravity.google","34.111.134.1")]:
    print(host,"default:",trial(ip,host,None),"clamp:",trial(ip,host,1324))
PY

# 路径 PMTU 与通告 MSS 不对称
ip route get 104.18.32.47                      # cache ... mtu 1376
ss -ti state established '( dport = :443 )' | grep -oE 'advmss:[0-9]+|mss:[0-9]+|pmtu:[0-9]+'
ping -c 1 -W 1 -M do -s 1372 104.18.32.47      # sendmsg: Message too long
/mnt/c/Windows/System32/ping.exe -n 2 -l 1372 -f 104.18.32.47

# DNS 上游对比
for s in 172.19.192.1 223.5.5.5 119.29.29.29; do dig "@$s" +time=2 +tries=1 chatgpt.com A | grep 'Query time'; done
```

## 11. 2026-12-06 全面复查与第二轮修复

### 11.1 确认第一版修复的缓存依赖

实际链路为 WSL NAT → Windows 主机 → AmneziaVPN MTU1376；WSL vNIC、Hyper-V 与 WLAN 的 MTU1500 本身正常。Windows 开启站点分流，部分目标按更具体路由从 WLAN 直连，不是所有流量都经过 VPN。

第一版规则的 `rt mtu` 使用当前路由知识。对没有 PMTU 缓存的目的地址，路由仍是1500，首个 SYN 仍通告 MSS1460。TLS ClientHello 出站遇到瓶颈后，网关会返回 fragmentation-needed/MTU1376；这时本地学到的 PMTU 对后续发送有效，却无法修改已经发出的 SYN 通告。

本轮直接抓到了出站 SYN 和网关 ICMP，且同时进行了小 MSS 对照；没有清空全机路由缓存，也没有关闭规则来复现故障。

| 条件 | 线上 SYN MSS | TLS 握手阶段 |
|---|---:|---:|
| 第一版，IANA 冷路由 | 1460 | 4531ms |
| 第一版，同目标套接字限定1200 | 1200 | 91ms |
| 第一版，学到 PMTU 后的新连接 | 1336 | 85ms |
| 第二版，IANA 冷路由 | 1336 | 85.2ms |
| 第二版，Python 冷路由 | 1336 | 84.3ms |

IANA 前后是同一目的地址；Python 域名两轮选中的地址不同，不用它作严格的逐地址性能对比。以上是短样本，不代表长期可用性保证。

### 11.2 公网 TCP 首个 SYN 的持久修复

在 `/etc/nftables.conf` 的既有 `mssfix` 输出链中保留 `rt mtu`，再追加以下限制：

```nft
oifname "eth0" ip daddr != { 10.0.0.0/8, 127.0.0.0/8, 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16 } tcp flags syn tcp option maxseg size > 1336 tcp option maxseg size set 1336
```

- 上限1336来自当前主机 VPN MTU1376减去 IPv4/TCP 基本头部；TCP timestamps 会使实际数据段进一步缩小。
- 只降低更大的公网 IPv4 TCP SYN MSS，不抬高应用选择的小值；继续服从更小的已知 PMTU。
- 私网、loopback、link-local 不受新增固定上限影响；不降低 eth0/WLAN/Hyper-V 的接口 MTU。
- 公网直连的分流目标也会采用该保守上限，这是无需同步 Windows 分流路由即可保证冷连接安全的取舍。私网 VPN 目标不在新增固定上限的覆盖范围内。
- 不改变 UDP/QUIC；也不是任意未来 VPN MTU 的自动发现方案。VPN MTU若降低，需要同步核对上限。
- 生效时通过同一个 nft 事务删除并重建**仅 `mssfix` 表**；没有 reload 含 `flush ruleset` 的完整配置，也没有触碰其他运行中表。原 `nftables.service` 保持开机启用。

最终抓包验收覆盖：两个无 PMTU 缓存的目的地址、默认 MSS、应用指定1200、应用指定1440、热连接，以及私网目标。观察值分别满足公网1336、保留1200、大值降为1336、私网1460；所有公网 TLS 证书验证及 HTTP 交换成功。`nft --check --file /etc/nftables.conf` 通过。

### 11.3 DNS 改为幂等同步与低频自动恢复

保留 `/usr/local/libexec/amnezia-host-dns` 对 Windows 网关 DNS 的管理，不迁移解析后端，不重启 `systemd-resolved`：

- 用直接 `dig @gateway` 检查 NOERROR和实际 A记录，不能只检查 ANSWER 标题或 CNAME；网关失败时退出，保留既有配置。
- 删除会命中 `/etc/hosts` 的 `resolvectl query copilot.tencent.com`“验证”。直接 dig 不读取该 hosts 映射。
- DNS、default-route、domain逐项读取比较，仅修复漂移；无 `amn0` 时保持 eth0 的网关 DNS及 `~.`，有 `amn0` 时保留原 VPN DNS 归属。
- 服务不再无限每10秒重试，也不保留 `RemainAfterExit`。新增 `amnezia-host-dns.timer`，每次完成后约一分钟重新检查，`AccuracySec=5s`，单次服务超时20秒。
- 服务和 timer 均 enabled；oneshot 完成后 `inactive/dead`、`Result=success` 是预期，timer 应为 `active/waiting`。resolved 重启或启动时网络未就绪后，可由后续 tick 自动恢复。

隔离测试通过：网关失败、空答复、仅 CNAME、SERVFAIL 均不改配置；连续正常同步不重复写；无隧道、有隧道、resolved 链路状态丢失及 `prepare-vpn` 均保持正确归属和幂等性。实际加速的 systemd timer fixture 还验证了失败后自动再检查、恢复后写入一次、后续 tick 只读；无服务重启循环。fixture 和瞬态 unit 已删除。

最终真实检查：`bash -n`、service/timer 的 `systemd-analyze verify`、helper `check`、连续两次 `sync` 均通过；eth0 仍为网关 DNS、`~.` 和 default-route=yes。

本轮没有改变 Windows NAT DNS代理本身：直接 TCP53 不通及 EDNS能力不完整的限制仍在。普通UDP解析通过；恢复逻辑修复不能被写成DNS后端协议能力已经修复。

### 11.4 闲置 WSL VPN 与 Windows 配置

1. 确认没有 `amn0` 后，执行 `systemctl disable --now AmneziaVPN.service`。仅停用 WSL 内闲置 daemon，保留软件和隧道配置，保留 DNS helper；Windows VPN 没有停止或重启。
2. 通过 WinINET 的 `INTERNET_OPTION_PER_CONNECTION_OPTION` API关闭当前用户 WPAD 自动检测，并通知设置变化。有效 WinINET Flags/UiFlags由9变为1；WinHTTP用户及高级配置的 AutoDetect均为false，代理及PAC仍未启用。其他已有连接的配置字节保持不变。
3. 经一次正常 UAC，将 Windows `::ffff:0:0/96` 的优先级从35改为45，label仍为4；IPv6 `::/0` 仍40、loopback仍50。ActiveStore与PersistentStore均已验证；没有改变 IPv6 绑定、默认路由、VPN分流或kill switch。

**IPv4优先的范围与限制：** Windows原生 `.NET Dns.GetHostAddresses` 对两个双栈域名均返回 IPv4在前，证明默认地址排序已改变；IPv6仍保留。Windows自带 curl 的连接竞速仍先尝试 IPv6，再约200ms后尝试 IPv4，不能宣称该设置消除了所有程序的 IPv6 回退。强制 IPv6 的公网失败没有被修复；没有服务端入口，不猜测服务器身份、不连接其他 SSH 主机、不通过全局禁用 IPv6掩盖此限制。

站点分流和关闭的 kill switch 是现有策略，未擅自改变；没有把 DNS/WPAD 设置变更宣称为已证明“无泄漏”。

### 11.5 最终端到端验收

以下均在生产配置修改完成后执行，无认证 HEAD，不调用模型：

| 端点 | WSL TLS完成/首字节 | Windows TLS完成/首字节 | HTTP |
|---|---:|---:|---:|
| Codex | 175/309ms | 415/550ms | 405 |
| OpenCode Go | 175/496ms | 590/910ms | 404 |
| SuperGrok | 174/495ms | 578/888ms | 405 |
| AGY | 263/348ms | 187/276ms | 200 |

本表时间从请求开始累计，包含DNS；AGY 的 WSL样本含94ms未缓存解析。两侧四端点共8次均完成证书校验并收到HTTP；404/405不等于真实模型功能验证。Windows部分请求仍含前述IPv6竞速等待。

- Windows → WSL地址和 localhost 转发均完成临时 TCP服务的实际数据交换。
- WSL → 家庭网关、公网对照各5包，均5/5收到；网关不应答ICMP不是断链判据。
- stub及Windows网关DNS查询均NOERROR。
- 一次256KiB HTTPS下载、一次4KiB HTTPS上传均HTTP200、证书校验通过；这是连通验收，不是带宽上限。
- Windows VPN连接仍为Connected、MTU1376；`systemd-resolved`持续运行，没有执行 VPN、WSL或resolved重启。

尚未验证或修复：VPN服务器内部配置、IPv6转发及真实UDP远端/underlay；管理员限制下未取得的HNS内部策略及Wi-Fi信号；长时间流式连接、低频瞬态建连失败和QUIC。此前对照站点的首次TCP建连超时仍未归因，不用本轮短样本宣称已消失。

### 11.6 备份与回滚

**WSL MSS及daemon状态**：`/var/backups/ai-monitor-network/20261206-110133`。回滚前先确认之后没有其他持久配置变更；root shell中只恢复本表，不flush其他运行规则：

```sh
set -e
b=/var/backups/ai-monitor-network/20261206-110133
{ printf 'delete table inet mssfix\n'; awk '/^table inet mssfix \{/{p=1} p' "$b/nftables.conf"; } | nft -f -
install -o root -g root -m 0644 "$b/nftables.conf" /etc/nftables.conf
# 仅在确实需要恢复 WSL 内 VPN 后台时执行：
systemctl enable --now AmneziaVPN.service
```

**DNS**：`/var/backups/amnezia-host-dns-20261206T110154`。root shell：

```sh
b=/var/backups/amnezia-host-dns-20261206T110154
systemctl disable --now amnezia-host-dns.timer
install -o root -g root -m 0755 "$b/usr/local/libexec/amnezia-host-dns" /usr/local/libexec/amnezia-host-dns
install -o root -g root -m 0644 "$b/etc/systemd/system/amnezia-host-dns.service" /etc/systemd/system/amnezia-host-dns.service
rm /etc/systemd/system/amnezia-host-dns.timer
systemctl daemon-reload
systemctl restart amnezia-host-dns.service
```

**Windows**：持久资产位于 `%LOCALAPPDATA%\AI-Monitor\network-remediation\20261206-110219`，不依赖 Temp目录。WPAD备份、原注册表导出、IPv4 active/persistent策略快照和还原脚本均保留在该目录，未放入仓库。

普通 PowerShell回滚WPAD；IPv4优先回滚需提升的 PowerShell：

```powershell
$d=Join-Path $env:LOCALAPPDATA 'AI-Monitor\network-remediation\20261206-110219'
& "$d\wpad.ps1" -Action Restore
# 以下命令在提升的 PowerShell中执行，仅恢复本轮修改的一个前缀：
& "$d\ipv4-preference.ps1" -Action Restore
```

## 12. 2026-12-13 让 WSL 跟随 Windows DNS

### 12.1 Windows 实际规则

Windows 11 26300、WSL 3.0.5、Debian。以下为 Windows AmneziaVPN 已连接的实测快照。Windows 策略和服务未修改。

1. Windows DNS Client 的有效 NRPT 有 8 条。`.` 指向 `127.0.0.1`，其显示名仍是旧的 Direct DNSPod DoH。另 7 条指向 WLAN 路由器 `192.168.31.1`，包括 `.local`、`.lan`、`.home.arpa`、`msftconnecttest.com`、`.msftconnecttest.com`、`captive.apple.com`、`.captive.apple.com`。
2. 回环 UDP/TCP 53 的进程都是开机自启的 mosdns。旧的 Direct DNS 计划任务已禁用。WSL NAT 网关 UDP 53 对应 SharedAccess。两条入口不能等同。mosdns 配置在 Windows 的 `%LOCALAPPDATA%\AmneziaCnOptimize\mosdns\config.yaml`。
3. mosdns 先查缓存，容量 8192，`lazy_cache_ttl=86400`。下表按配置顺序列出后续行为。海外、未知分支的 AAAA 查询会返回 NOERROR 空答复。海外 A 查询异常或超过 2000 ms 后可能使用国内 DoH 兜底。

| 规则 | 实际处理 |
|---|---|
| 本地和联网检测 | 路由器 UDP 53，覆盖 local、lan、home.arpa、internal、msftconnecttest.com、msftncsi.com、captive.apple.com、connectivitycheck.gstatic.com、connectivitycheck.android.com、detectportal.firefox.com、nmcheck.gnome.org 和 clients3.google.com |
| 海外列表 | 先于国内列表。除 AAAA 外，并发查询 `1.1.1.1` 和 `8.8.8.8` 的 UDP 53。列表含 grok.com、chatgpt.com、openai.com、opencode.ai、x.ai 及 google 后缀 |
| 国内列表 | 并发向 `https://doh.pub/dns-query` 查询，实际连接 `1.12.12.12` 和 `120.53.53.53`，含 qq.com 和 baidu.com |
| 未知域名 | 除 AAAA 外先查国内 DoH。A 记录命中国内 IP 表则接受，否则丢弃该答复再走海外逻辑。其他类型有响应时可直接接受 |

4. AmneziaVPN IPv4 metric 为 5，WLAN 为 30。VPN 有 653 条 IPv4 路由。实际查路由可见两台海外 DNS、两个 AI 入口的 Cloudflare 样本及 AGY 走 VPN，国内 DoH、路由器和曾引起超时的 `208.101.60.87` 走 WLAN。DNS 规则决定如何查名，连接出口还由目的地址的路由决定。未发现 IPv6 默认路由。
5. 系统注册的 DNSPod DoH 模板开启自动升级，Cloudflare 和 Google 模板未开启自动升级。mosdns 自己指定各上游协议。实测 mosdns 与两台国内 DoH 服务器都有 TCP 443 连接。Chrome 和 Edge 的 Local State 安全 DNS 模式均为 off。WinHTTP 直连，WinINET 未启用固定代理或 PAC。Windows hosts 的两条有效映射指向局域网 ERP，未发现目标 AI 域名。WSL 仍保留自己的 hosts，含独立的 copilot.tencent.com 映射。
6. AdGuard 服务日志记录了 DNS 过滤开启。16:10 以路由器为上游，16:27 以路由器为主，备用包含两台海外 DNS 和路由器。尚不能从日志推定它拦截了哪条具体请求。mosdns 在 12 月 12 日有目标域名海外转发告警，13 日截至检查时未发现相同目标告警。16:16 的异常 A 记录来源仍未逐包确认。

### 12.2 已预置的模式

[微软的 WSL 网络说明](https://learn.microsoft.com/en-us/windows/wsl/troubleshooting#networking-considerations-with-dns-tunneling)说明原生 DNS 隧道可应用 Windows NRPT，并要求允许生成 resolv.conf。[WSL 配置文档](https://learn.microsoft.com/en-us/windows/wsl/wsl-config)列出默认隧道地址和虚拟机重启要求。

| Windows VPN | WSL amn0 | DNS 和数据路径 |
|---|---|---|
| 开 | 无 | 经 WSL 原生 DNS 隧道交给 Windows 系统策略，数据随 Windows Amnezia 分流 |
| 关 | 无 | 同一个 Windows DNS 客户端，普通 Windows 路由。mosdns 规则仍可能存在，未给 AI 域名增加绕行或强制阻断 |
| 关 | 开 | 原有 amn0 的 `~.` 接管 DNS，沿用 `1.1.1.1 1.0.0.1` 和 IPv4 全隧道。既有 IPv6 黑洞修正不变 |

已将 `%USERPROFILE%\.wslconfig` 的 `dnsTunneling` 和 Debian `/etc/wsl.conf` 的 `generateResolvConf` 设为 true。保留 NAT、autoProxy=false、原有 timer 和 VPN 钩子。WSL 首版分域规则已删除，已在运行中核对全局域列表为空。

- [resolved 配置](../integrations/amnezia-wsl-local/zz-wsl-tunnel.conf)已放到 `/etc/systemd/resolved.conf.d/`，下次启动覆盖旧全局上游。[同步脚本补丁](../integrations/amnezia-wsl-local/follow-windows.patch)相对 12 月 6 日的版本生成，已安装至 `/usr/local/libexec/amnezia-host-dns`。
- `/mnt/wsl/resolv.conf` 出现 `10.255.255.254` 后，使用全局隧道端点并清除 eth0 的独立 DNS。脚本只在 /etc/resolv.conf 与 WSL 生成内容一致时恢复指向 resolved stub 的链接，避免直接读取文件的应用绕过 amn0。
- 当前 VM 尚未重启，仍处于 NAT 兼容模式。无 amn0 时约每分钟从 Windows 读取 AmneziaVPN 接口 DNS，接口关闭或读取失败时使用 NAT 网关。此模式有切换延迟且绕过 NRPT。原生模式不轮询网卡，不在 WSL 复制 Windows 分域表。

### 12.3 验收与待办

Windows 系统 DNS 和直接查 mosdns 对 Grok 代理、ChatGPT、OpenCode、AGY、qq.com、example.net、www.msftconnecttest.com 的 A 集合与 AAAA 空结果一致。NAT 兼容模式下，三轮四条看板线路共 12 次 HTTPS HEAD 均通过证书校验并收到 HTTP 响应。此时 Grok、ChatGPT、OpenCode 的 IPv4 与 Windows 一致，但仍返回 AAAA，尚未达到完整继承标准。

隔离网络命名空间使用真实 resolved、两台模拟 DNS 和独立的模拟隧道。相同域名在主机、amn0、主机三个阶段分别得到预期结果，amn0 期间主机查询数未增加。也验证了 NAT 兼容模式、接口 DNS 变化和恢复 stub。未中断实际 VPN 或 VM。

保存全部 WSL 工作后，在 Windows PowerShell 执行 `wsl --shutdown` 并重新打开 Debian。Windows VPN 开、WSL amn0 关时，在仓库运行 [verify.sh](../integrations/amnezia-wsl-local/verify.sh)。它会检查隧道、解析路径、三个域名的 A/AAAA 和两个无认证 HTTPS 入口。重启前已确认该检查会报告兼容模式与 AAAA 差异。若仍显示 NAT，检查生成文件及服务日志，不能仅凭 HTTP 405 判为通过。Windows VPN 关闭、实际 amn0 上下线仍待实机复核。

### 12.4 回滚

本轮之前的备份在 `/var/backups/amnezia-host-dns-20261213T163124`。以下命令在 Debian root shell 执行。校验防止覆盖后续更改。执行后同样需保存工作并完整重启 WSL 虚拟机。

```sh
set -eu
b=/var/backups/amnezia-host-dns-20261213T163124
w="$(wslpath -u "$(powershell.exe -NoProfile -Command '$env:USERPROFILE' | tr -d '\r')")/.wslconfig"
h=/usr/local/libexec/amnezia-host-dns
c=/etc/systemd/resolved.conf.d/zz-wsl-tunnel.conf
echo "4901c03247005d14acb3f02ae988feda4f5910af6d5acaea65286aee648a19e7  $w" | sha256sum -c -
echo "baefed87bcf763e5ae107df153aa6da34f06b664edae1b0b06bb64f239d0a9f8  /etc/wsl.conf" | sha256sum -c -
echo "7e076a208d935d5868de25df433fd53acc719fdb0363ecd71b08fd5f868290e0  $h" | sha256sum -c -
echo "09294aafa030309c9cd401d4f27e084c92c2241a3b0aab7e33341923524e9837  $c" | sha256sum -c -
cat "$b/windows.wslconfig" > "$w"
install -m 0644 "$b/wsl.conf" /etc/wsl.conf
install -m 0755 "$b/amnezia-host-dns" "$h"
unlink "$c"
systemctl reload systemd-resolved.service
"$h" sync
```
