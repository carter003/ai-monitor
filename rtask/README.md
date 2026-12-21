# rtask

面向 `erp-1123` 多产品（公共底座 `07-system-work` + 首光 `sofi` + 胖猫来 `pml`）的轻量 **Roadmap 与任务管理系统**。  
纯 Rust 单二进制，内嵌 SQLite（WAL 模式，存放于本目录 `data/tasks.db`），**CLI 操作为主，1080×1920 竖屏 Zellij TUI 指挥台为优先展示**，沿用 `ai-monitor` 的浅色高对比度配色与终端保活架构。

## 快速编译与安装

```sh
sh /home/carter003/project/ai-monitor/rtask/install.sh
```

安装完成后二进制位于 `~/.local/bin/rtask`，默认 SQLite 数据库位于 `rtask/data/tasks.db`（可通过 `--db` 或 `RTASK_DB` 覆盖），默认关联仓库 `/home/carter003/project/erp-1123`（可通过 `--repo` 或 `RTASK_REPO` 覆盖）。

## 常用 CLI 工作流

```sh
# 1. 首次单向只读扫描 erp-1123 三个任务目录（绝不回写 Markdown）
rtask scan --dry-run
rtask scan

# 2. 建立 Roadmap 大方向
rtask roadmap add RM-ARCH "按业务能力装配（去公司化）" --scope core --horizon long --priority 0 --window 2027-Q1 --goal "按能力静态装配双产品"
rtask roadmap add RM-FIN  "财务全链路整改与对账闭环" --scope cross --horizon mid --priority 1
rtask roadmap add RM-PML  "胖猫来杭科同步与工厂闭环" --scope pml   --horizon mid --priority 1
rtask roadmap add RM-SOFI "首光加工厂门户工作台重构" --scope sofi  --horizon short --priority 1

# 3. 维护任务状态、归属、焦点与跨层依赖
rtask list --status inbox --scope core
rtask update C-001 --roadmap RM-ARCH --horizon long --priority 1 --next "收口 Z 门禁"
rtask start C-001 --next "补跑双产品冻结树核对"
rtask status S-012 ready_release --next "本地已测，待腾讯云发布"
rtask done P-019 --note "生产复核通过"
rtask dep add P-012 --on C-001 --rel blocks

# 4. 每日战报与总览（支持 --json 供脚本或 Agent 消费）
rtask today
rtask overview
rtask focus --json
rtask backup
```

## 竖屏 Zellij TUI 快捷键

直接运行 `rtask` 进入默认首页 **`[1] 指挥台`**（本屏队列和完整下一步为主；今日结案只占一行并标明非队列；路线图默认折叠，`z` 展开；底部详情抽屉）：

| 键位 | 作用 |
| --- | --- |
| `1`–`5` | 切换视图：`1指挥台` / `2全部任务` / `3待发验收` / `4Inbox分拣` / `5今日战报与提交明细` |
| `Tab` | 在 Roadmap 区与任务区之间切换焦点 |
| `↑↓` / `j k` / 滚轮 | 移动光标或滚动；`Enter`（在 Roadmap 区）按该方向过滤下方任务 |
| `c` / `h` / `/` / `Esc` | 循环 Scope 过滤 / 循环周期过滤 / 实时搜索 / 清空筛选 |
| `z` / `d` | 展开或折叠 Roadmap（指挥台默认折叠）/ 底部详情抽屉 |
| `Space` / `x` / `p` | 快捷切换任务状态 / 一键标为已完成 / 置顶为短期焦点 (`★`) |
| `o` / `y` | 调用 `$EDITOR` 打开关联 Markdown 文档 / OSC 52 复制绝对路径 |
| `s` / `r` / `q` | 扫描 `erp-1123` 目录 / 手动刷新 DB 与 Git 统计 / 退出 |
