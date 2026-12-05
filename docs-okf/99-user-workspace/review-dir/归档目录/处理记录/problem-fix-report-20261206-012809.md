已按 `problem-fix` 使用两个修复子代理及一个独立复核子代理完成处理：**F=12，N=0，U=0**。输入 12 项，扫描未新增独立断言。PID 回收竞态提升为 P1，已闭环；无未修复阻断项。

修复单元：R＝[remote.rs](/home/carter003/project/ai-monitor/crates/ai-monitor/src/remote.rs)；UI＝[ui.rs](/home/carter003/project/ai-monitor/crates/ai-monitor/src/ui.rs) 与 [resources.rs](/home/carter003/project/ai-monitor/crates/ai-monitor/src/ui/resources.rs)；C＝[config.rs](/home/carter003/project/ai-monitor/crates/ai-monitor/src/config.rs)。下表各项均属实。

| ID | 优先级 | 根因与修复 | 结局 | 单元 | 验证 |
|---|---|---|---|---|---|
| 01 | P2 | 无采样期限；请求读写共用 15 秒绝对期限，超时重连 | F | R | 部分输出、卡住后重连 |
| 02 | P2 | 固定线路高度；按实际行数分配，不足时共用额度滚动区 | F | UI | 窄屏四线路、诊断及额度末项可达 |
| 03 | P2 | 远端预留挤掉本机指标；先保证本机六行指标及边框 | F | UI | 12 行终端及分屏高度边界 |
| 04 | P2 | 登录 shell 解析采样脚本；显式执行 sh -c 并转义引号 | F | R | 生产脚本、引号和请求 stdin |
| 05 | P1 | PID 回收与信号竞态；同一互斥所有权保护 Child 信号与回收 | F | R | Drop 竞争、提前停止、ECHILD |
| 06 | P2 | 分配后才检查大小；读取限制为剩余预算加一字节 | F | R | 无限未换行输入的精确消费上限 |
| 07 | P2 | 过早选择错误；回收并收集有界 stderr 尾部后统一报告 | F | R | EOF/BrokenPipe 后迟到诊断、长 banner、有界收尾 |
| 08 | P2 | 重连沿用旧计数；每个会话建立新采样器 | F | R | 跨会话 CPU/IO 重新预热 |
| 09 | P3 | 退避累计终生失败；有效样本重置连续失败数 | F | R | 成功后重试恢复两秒 |
| 10 | P3 | 用 CPU 是否存在判断数据；独立记录样本接收状态 | F | R/UI | CPU 预热时已显示内存、硬盘和负载 |
| 11 | P3 | 错误排在全部指标之后；远端错误优先占可见行 | F | UI | 九行面板保留原因及旧 CPU/MEM |
| 12 | P3 | SSH 路径未展开；复用 expand_home，保留裸命令 PATH 查找 | F | C | ~/、绝对/相对路径及默认 ssh |

远程生命周期的不变量及独立复核已通过：

| 阶段 | 所有权与失败后保证 |
|---|---|
| 启动、登记 | Child 单一所有者；登记前停止仍进入统一回收 |
| 请求、读取 | 每次仅一个请求；部分输出不续期，超大记录读取有界 |
| 退出、重连 | kill/try_wait/wait 与 Drop 同锁；先清理并收集诊断再报告失败；新会话重新建立速率基线 |

近 14 天相关已提交改动共 3 条，原 remote.rs 未跟踪、无提交历史。摆动结论为无摆动；线路行数与滚动能力在当前未提交布局改写中回归，本次恢复其机制。跨组通过首样本显示、短屏与失败状态组合验证，无迁移或部署顺序要求。防复发采用回归测试，并更新现有 README 的超时、滚动降级和路径说明，无需新增守卫脚本。

验证针对当前未提交源码（HEAD=`bbde49db0ac44e371b962e9863afc2b033aaeadd`）：

- 修改前：路径复现测试失败；UI 四个新增复现失败，其余 80 项通过。
- 最终 `cargo test --offline --locked -p ai-monitor --lib --quiet`：**182 通过，0 失败，1 忽略**。忽略项是既有真实联网探测；远程测试使用本地假 SSH 及真实 sh，未连接实际主机。fish/zsh 本机未安装，未做对应实测。
- `rustfmt --check --edition 2024 --config skip_children=true crates/ai-monitor/src/{config.rs,remote.rs,ui.rs,ui/{network.rs,resources.rs,tests.rs,resources/tests.rs}}` 与 `git diff --check` 通过。
- 本批修改 7 个 Rust 文件及现有 README，新增本报告；范围外 18 个文件的状态及内容哈希一致，原有暂存删除保持不变。本次未暂存、提交或安装。

