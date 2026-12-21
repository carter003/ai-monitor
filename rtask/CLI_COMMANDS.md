# rtask CLI 命令清单

> 由 `rtask/src/cli.rs` 的 `Commands` / `RoadmapCmd` / `DepCmd` 枚举及 `rtask/src/model.rs` 的取值整理生成。

## 全局选项（任意子命令前后均可）

| 选项 | 说明 |
|---|---|
| `--db <PATH>` | SQLite 路径（默认 `rtask/data/tasks.db`，可用 `RTASK_DB`） |
| `--repo <PATH>` | erp-1123 仓库路径（可用 `RTASK_REPO`） |
| `--json` | JSON 输出（便于脚本/Agent 消费） |
| `-V, --version` | 版本 |

## 主命令

| 命令 | 说明 | 参数 / 选项 |
|---|---|---|
| `tui` | 启动竖屏 Zellij TUI（无子命令时的默认行为） | `--view <command\|all\|release\|inbox\|today>`（默认 command） |
| `today` | 今日战报：完成任务、流转、Git 提交与代码行统计 | `--date YYYY-MM-DD` |
| `overview` | 全局总览：今日统计 + Roadmap + NOW/NEXT | — |
| `focus` | 当前进行中（NOW）与下一步（NEXT）队列 | — |
| `roadmap` | Roadmap 大方向管理 | 见下 |
| `list` | 查询任务列表 | 见下 |
| `show <KEY>` | 单条任务详情、依赖上下游与日志 | — |
| `add <TITLE>` | 新建任务 | 见下 |
| `update <KEY>` | 修改任务字段 | 见下 |
| `status <KEY> <STATUS>` | 更新状态（自动写流转日志） | `--next` `--blocker` `--note` |
| `start <KEY>` | 快捷置为 doing | `--next` |
| `done <KEY>` | 快捷置为 done | `--note` |
| `log <KEY> <SUMMARY>` | 追加进展日志 | — |
| `rm <KEY>` | 删除任务 | `--yes` |
| `dep` | 跨层依赖管理 | 见下 |
| `scan` | 只读扫描 erp-1123 任务目录并增量入库（不改 Markdown） | `--dry-run` |
| `drift` | 检查文档与 DB 的状态漂移 | — |
| `context <KEY>` | 生成结构化上下文（喂给 Codex/OMP/AGY） | — |
| `backup` | 热备 SQLite 快照 | `--out <PATH>` |

## `roadmap` 子命令

- `roadmap list` — `--status <...>` `--scope <...>` `--all`
- `roadmap add <CODE> <TITLE>` — `--scope <...>` `--horizon <...>`（`scope`/`horizon` 必填），可选 `--status`（默认 active）`--priority`（默认 1）`--window` `--goal` `--order`（默认 100）
- `roadmap show <CODE>`
- `roadmap update <CODE>` — `--title` `--scope` `--horizon` `--status` `--priority` `--window` `--goal` `--order`

## `dep` 子命令

- `dep add <TASK> --on <UPSTREAM>` — `--rel <blocks\|supports\|related>`（默认 blocks）
- `dep rm <TASK> --on <UPSTREAM>`
- `dep tree <KEY>`

## `list` 选项

`--scope` `--roadmap` `--unassigned` `--horizon` `--status`（逗号分隔，如 `doing,ready_release,blocked`）`--kind` `--domain` `--pinned` `--all`（含 done/dropped）`-q, --query`

## `add` 选项

必填：`TITLE`、`--scope`。可选：`--code` `--affects`（默认 ""）`--roadmap` `--horizon`（默认 short）`--kind`（默认 feature）`--status`（默认 planned）`--priority`（默认 2）`--domain` `--next` `--blocker` `--path` `--due` `--pin` `--notes`

## `update` 选项

`KEY` + 可选：`--title` `--scope` `--affects` `--roadmap`（传 `none` 移出 Roadmap）`--horizon` `--kind` `--priority` `--domain` `--next` `--blocker` `--due` `--pin` `--unpin` `--notes`

## 枚举取值

clap `ValueEnum` 派生默认使用 kebab-case（如 `ready-release`）；`FromStr` 同时接受下划线写法（如 `ready_release`）。

| 枚举 | 取值 |
|---|---|
| **TaskStatus** | `inbox` `planned` `doing` `ready-release` `verifying` `blocked` `done` `dropped` |
| **TaskScope** | `core` `sofi` `pml` |
| **RoadmapScope** | `core` `sofi` `pml` `cross` |
| **Horizon** | `short` `mid` `long` |
| **RoadmapStatus** | `active` `planned` `paused` `done` `archived` |
| **TaskKind** | `feature` `bugfix` `refactor` `ops` `audit` `evergreen` |
| **DepRelation** | `blocks` `supports` `related` |

## 源码位置

- `rtask/src/cli.rs:49` — 主命令 `Commands`
- `rtask/src/cli.rs:128` — `RoadmapCmd`
- `rtask/src/cli.rs:182` — `ListArgs`
- `rtask/src/cli.rs:208` — `AddTaskArgs`
- `rtask/src/cli.rs:243` — `UpdateTaskArgs`
- `rtask/src/cli.rs:277` — `DepCmd`
- `rtask/src/model.rs` — 各枚举取值
