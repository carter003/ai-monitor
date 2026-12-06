F=8，N=0，U=0。输入断言 8 条，扫描升格 0 条，全部闭环；无 P0/P1 或未修复阻断项。使用 3 个子代理分工分析、修复和只读复核，按文件指定唯一写者。

| ID | 优先级 | 属实性、根因与修复单元 | 结局 | 验证 |
| --- | --- | --- | --- | --- |
| 01 | P2 | 属实。SSH 子进程清理无法覆盖后台 multiplex master；`remote.rs` 强制传入 `-S none`。 | F | 实发 argv 桩验证及现有停止、回收、重连测试。 |
| 02 | P2 | 属实。完整路由表会触发记录上限；`remote.rs` 在发送前只保留表头和首条启用的默认路由，保留 256 KiB 限制。 | F | 4,096 条填充路由、无默认路由、多个默认路由及不同 flags；原有超限守卫通过。 |
| 03 | P2 | 属实。UTF-8 行读取会拒绝非 UTF-8 的翻译表头；远端执行 `LC_ALL=C df`。 | F | 隔离 df 桩模拟非 UTF-8 表头，实际 SCRIPT 输出可解析。 |
| 04 | P2 | 属实。空字符串混淆跳过与失败；`Record`／`ProcSample.df` 改为 Option，失败清零并由资源 UI 显示「不可用」。 | F | 成功→跳过→失败→跳过→恢复；空、无效、非零退出和未换行的部分输出；其他指标继续更新。 |
| 05 | P2 | 属实。空表提示占用真实行预算；`ui/token.rs` 先预留实际模型表，再用余量显示空提示。 | F | 摘要下剩 4–7 行，双向空表边界及现有尺寸回归。 |
| 06 | P3 | 属实。无界队列累计完整快照；`remote.rs`／`main.rs` 改为共享最新 RemoteView，加容量 1 的非阻塞通知。 | F | 10,000 次发布后只取最新值；保留最后有效数据、失败原因、Connecting 状态及恢复，停止回收测试通过。 |
| 07 | P3 | 属实。金额布局缺少单空格候选；`summary.rs` 在不带金额的布局前尝试 `(true, NARROW)`。 | F | 85–88 列保留全部 5 项金额，84 列正常降级。 |
| 08 | P3 | 属实。验证记录带真实主机标签和 LAN 地址；`VERIFICATION.md` 改为 `remote-fixture`。 | F | 静态检查确认中性标签且文档无 IPv4 字面量。 |

远程组覆盖 SCRIPT → Record → SystemSampler → RemoteView → main／资源 UI。闭包扫描确认全部 ProcSample 构造已迁移，远程无界发送和旧 UI drain 路径已退役。发布先更新共享状态再通知，消费先取通知再读取状态，终端绘制不持锁；故队列满时仍保留最新状态。磁盘刷新失败不触发整份样本失败，也不会在跳过刷新时复活旧值。独立复核发现的失败标记换行边界已一并修复，无剩余阻断。

近 14 天相关历史核查结论：无摆动；远程采集为新引入路径，token 历史为布局演进，未见同一缺陷反复回退。防复发采用 owner 处回归测试，并在 crate README 补充 SSH 生命周期、磁盘失败和状态合并规则；无需新建平行守卫。

验证与工作区：

- 修前复现：远程 26 项中 4 个新增用例失败、22 项通过；token 22 项中 3 个新增用例失败、19 项通过。
- `cargo test -p ai-monitor --lib --offline --locked -- remote::tests:: system::tests:: ui::resources::tests:: ui::token:: ui::tests::`：110 项通过。首次组合验证另发现固定 uptime 的 fixture 无时间差，修正 fixture 时钟后通过，未改变生产速率逻辑。
- `cargo test -p ai-monitor --bin ai-monitor --offline --locked`：1 项通过，主程序消费者编译成功。
- 失败标记边界补强后，`cargo test -p ai-monitor --lib --offline --locked remote::tests:: -- --quiet`：远程组 29 项重新通过；其他组输入未变。
- 本轮 9 个 Rust 文件的 `rustfmt --check --edition 2024 --config skip_children=true`、`git diff --check` 和脱敏静态检查通过。
- 证据对应基线 `cb7bfcd38c9706d4f05967cfc5a5100e257fc2da` 加本轮未提交修改：11 个相关文件和本报告。开工已有改动均按当前源码保留；其余模块及暂存区未由本轮处理，未 stage／commit。
- 未运行整仓验证或真实远端 SSH；协议与生命周期测试使用隔离 shell／SSH 桩，并运行既有本机 SCRIPT 验证。
