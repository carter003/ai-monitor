# Herdr 原生模型与 TPS 集成

OMP 与 Codex 均直接运行官方 CLI。集成使用 Node.js 22 内置模块，无 npm 外部依赖、WebSocket 代理或二进制副本。

```sh
node integrations/herdr-tps/install.mjs --dry-run
node integrations/herdr-tps/install.mjs
npm run herdr:tps:test
# 移除新扩展和 Hook，保留原生 CLI
node integrations/herdr-tps/install.mjs --uninstall
```

安装器备份并清理旧 Shell 受管块和 wrapper 软链，原子归位 OMP 二进制，将两个 `.js` 扩展软链到 `~/.omp/agent/extensions/`，在 Codex 配置末尾追加独立 SessionStart/SessionEnd 分组。它不更改已有 Hook 的信任状态，也不停止运行中的会话。配置语法校验失败会恢复本次修改。

在当前用户主目录安装时，需要可用的 systemd 用户管理器。安装器启用并启动 `herdr-agent-task.service`。重装时会重启已运行的受管观察器，以加载最新脚本和路径，Herdr 和各 Agent 会话继续运行。安装器会核对目标文件和 systemd 实际加载的 `FragmentPath`，包括其他用户服务搜索目录中的同名服务。遇到非受管文件或软链接时会在写入前退出。服务同步失败时，安装器会回滚文件并尝试恢复原有的启用和运行状态。

安装后新开 Codex TUI，按 Codex 原生提示确认新增 Hook 的信任；新开 OMP 会自动加载扩展。既有进程继续运行旧会话逻辑，直至正常退出。

OMP 的 `omp-subagent-model.js` 让未配置的 task 角色继承当前父模型；eval 则核对实际发现的 Agent 定义，仅默认角色匹配时继承，保留无默认角色的 m1、不同默认值的显式角色以及用户配置。OMP 派发事件不提供显式参数来源：对同一个 reviewer 显式指定与其默认值相同的 `@slow`，事件无法区分，也会按默认角色继承。内部模块变更时记录警告并退回原生行为。`omp-herdr-tps.js` 独立使用宿主公开 Tokenizer 与原生用量校正，保持 OMP 工作行速率口径。`--no-tools` 使用原生扩展跳过规则。

Codex Hook 只接收 Herdr 根交互会话：检查环境、会话标识、绝对路径 transcript 和 `/proc` 宿主身份，排除 exec/review/mcp 与嵌套 OMP。全局共用单个只读观察器（所有运行中的 Codex 面板复用同一进程，全部退出后自动退出），不监听端口，不拦截模型请求。Hook 和观察器通过 Linux util-linux 的 `flock` 协调状态更新。会话切换或模型变更实时更新对应面板状态；退出清理 metadata，异常宿主退出后约 1 秒清理。Herdr metadata TTL 为 5 秒。安装器同时写入可执行入口 `~/.codex/herdr-tps-hook`，供共享 `app-server-daemon` 模式下的本地 `codex-cli-local` TUI 补丁以各面板自身环境触发。

`$task` 是左侧 agents 栏的当前任务概要，由独立的 `agent-task-watcher.mjs` 以 `herdr:task` 发布，不改模型请求。Codex 只用 OSC 标题里的短摘要（去掉 spinner 和 ` | 项目名`），缺少摘要时清空任务，任务观察器不读取或缓存 Codex 提示词；OMP 取最新 `purpose:recap` 的目标分句（去掉「目标是」前缀、按 `；。` 及「，已/当前/但/下一步」等进展转折截断），没有或抽取为空时用自动 `title`，再没有才用用户首行；agy 用 `conversation_summaries` 的 title。没有可用概要时不占行。Codex/agy 概要最长 80 字符，OMP 概要最长 28 字符（超出加 `…` 并避免截断半个数字）；本地 herdr 在 `$task` 独占一行且侧栏放不下时按当前宽度换行显示，不再截断，`$task` 与其他 token 同行时仍单行截断。侧栏行是客户端配置：安装器会给已有 `$model`/`$tps` 的 rows 补上 `$task`，保留行间注释。无法安全迁移时会提示手动添加。已打开的客户端需要重新 attach 后才渲染新行。

`$model` 从 Hook 或顶层配置初始化，随后跟随 Rollout 的模型变更。`$tps` 使用服务端 `token_usage_record.usage.output_tokens`（含隐藏推理），按每个推理步/工具步刷新，保留一位小数。分母只算模型生成时间：从本次响应首个输出项开始（工具结果返回后才计请求起点，工具执行不计入），到 `token_usage_record` 结束；只流式输出工具参数、没有输出项时间戳的响应，用请求间隔减去最近观测到的首 token 等待；不估算文本 token。`/review` 等子线程在独立 Rollout 中调用模型，父 Rollout 只镜像其条目；观察器按镜像条目的 `thread_id` 找到同目录子 Rollout 并计入父面板速率。OMP 与原生工作行保持一致，从 `message_start` 开始计时，历史种子直接使用 `duration`。长回复中途的速率更新频率取决于原生日志刷盘。

Rust 采集器在持续观察到同一把 `opencode-go` Key 单独启用的时段内，将新请求归因为 `single_credential`。历史 `herdr-api-key-sticky-v1` 日志仍可读取，已停用旧凭据不参与新请求自动归因，不再读取 `agent.db` 的 cache 表。pro2 历史会话保留。

详见 [维护指南](MAINTENANCE.md) 与 [实施计划](../../docs/custom-extensions-optimization-plan.md)。


根 OMP 标记现在保存进程 PID，同一 PID 的 `/reload-plugins` 可以继续发布，子进程会被拦截。迁移前已写入旧值 `1` 的会话需正常退出并重开一次；不放宽嵌套保护来猜测归属。

Codex Hook 使用安装时的 Node 绝对路径，以支持无完整 PATH 的 GUI 启动。卸载该 nvm Node 版本前，先在保留的新 Node 环境重跑 `npm run herdr:tps:install`；安装器不会自行写入信任索引，命令变更后按 Codex 原生信任提示确认。
