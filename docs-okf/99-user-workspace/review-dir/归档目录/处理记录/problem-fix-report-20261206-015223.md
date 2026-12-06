输入 2 项，扫描新增 0 项；**F=2，N=0，U=0**，均为 P3，无未修复阻断项。

| ID / 优先级 | 属实性与根因 | 结局与修复单元 | 验证 |
| --- | --- | --- | --- |
| R1 / P3 | 属实：`ProxyJump` 的独立 `ssh -W` 不继承目标连接的 `-S none`，原说明扩大了清理保证。 | F：[README.md](/home/carter003/project/ai-monitor/crates/ai-monitor/README.md:40) 将保证限定到目标连接，说明每个跳板机需配置 `ControlMaster no`、`ControlPersist no`、`ControlPath none`。 | 本机 OpenSSH 配置展开确认跳板命令无 `-S none`；目标连接参数测试通过。 |
| R2 / P3 | 属实：临时绝对路径未经引用直接进入 shell 重定向和 glob，含空格时解析失败。 | F：[remote.rs](/home/carter003/project/ai-monitor/crates/ai-monitor/src/remote.rs:774) 以夹具目录为子进程工作目录，使用相对路径；目录前缀固定含空格。 | 修复前复现语法错误；修复后两种 TMPDIR 下组合回归各 29/29 通过。 |

R1 静态验证命令：`ssh -G -v -S none -o ProxyJump=jump.invalid -o ControlMaster=auto -o ControlPersist=60 destination.invalid`，输出的跳板命令为 `ssh -v -W '[%h]:%p' jump.invalid`；只展开配置，未连接主机。

R2 修复前以含空格的 TMPDIR 执行 `cargo test --locked -p ai-monitor --lib remote::tests::the_script_makes_df_output_independent_of_the_login_locale -- --exact`，复现 `/bin/sh: 5: Syntax error`。修复后执行 `cargo test --locked -p ai-monitor --lib remote::tests::`，默认 TMPDIR 与包含空格及 `[]$;` 的 TMPDIR 均通过全部 29 项，覆盖 locale、路由过滤、磁盘刷新和 SSH 清理。首次误选 `--bin` 命中 0 项，不计验证。

首次组合运行的 SSH 参数测试出现一次未收到样本（28/29）；单独复测及随后两种 TMPDIR 的组合运行均通过，偶发原因尚未定位，该测试及生产逻辑未改动。`rustfmt --edition 2024 --check crates/ai-monitor/src/remote.rs` 和 `git diff --check` 均通过；未运行全仓测试。

防复发：R1 在现有 README 中明确清理边界；R2 通过所有现有夹具调用固定覆盖含空格目录，无需新增守卫。对文档表述、夹具路径替换及其调用方的闭包扫描未发现需升格的同类问题。

验证基于 `cb7bfcd38c9706d4f05967cfc5a5100e257fc2da` 加既有未提交修改。本轮仅修改上述两处文件的相关段落并新增本报告；其余 10 个既有修改或未跟踪文件的哈希均未变，同文件其他既有修改保留。未 stage、未 commit。
