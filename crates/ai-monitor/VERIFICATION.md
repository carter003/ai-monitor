# 验证记录

## AGY / OpenCode Go 额度显示修复（2026-12-21，0.8.1）

- 根因（AGY）：当前 Antigravity CLI 把 token 存入系统 keyring，profile（`~/.gemini`）内不再有
  `antigravity-cli/antigravity-oauth-token` 文件（只剩 `jetski_state.pbtxt` 等会话状态）。
  `profile_identity` 在 spawn 前按该文件判登录，必然报「请先登录 AGY」，手工运行 CLI 的 `/usage` 正常。
- 根因（OpenCode Go）：omp 改为把 `auth_credentials` 封存在 OS vault：`data` 为密文、`salt` 列非空
  （HKDF-SHA256 派生密钥 + AES-256-GCM，master key 在 Secret Service
  `service=sh.omp.agent, account=credential-key`，Bun schema `com.oven-sh.bun.Secret`）。
  旧代码把 `data` 当明文 JSON 解析永远落空，再回退到不存在的 `~/.local/share/opencode/auth.json`，
  报「请先连接 OpenCode Go」。Go 接口本身未变（同钥直连 `/zen/go/v1/usage` 返回 200，
  `rolling/weekly/monthly` 的 `percent`/`resetsAt` 与解析器一致）。
- 修复：`omp_auth_key_in_db` 检测 `salt` 列（PRAGMA，无列的旧库照常），非空行按 omp 格式解密
  （master key 经 `secret-tool lookup` 读一次、进程内 `LazyLock` 缓存、不落盘不打印；
  新增 `aes-gcm`/`hkdf`/`sha2`/`base64` 直接依赖），无 vault 时跳过封存行并回退明文行与 `auth.json`；
  `profile_identity` 改为 oauth token 文件或 `jetski_state.pbtxt` 任一存在即视为已初始化
  （从未初始化的 profile 仍不启动 CLI），浏览器桩与登录提示中止等既有栅栏不变。
- 回归：新增 `omp_auth_key_unseals_vault_credentials_and_falls_back_without_a_vault`
  （测试 master 封存行解密、无 vault 回退明文行）与 `keyring_only_profile_is_an_initialized_profile`
  （无 token 文件、仅会话状态文件时身份通过且 `/usage` 成功）。
  `cargo test -p ai-monitor`：229 passed + 1 main + 4 终端集成，1 ignored；
  `cargo clippy -p ai-monitor --all-targets --no-deps -- -D warnings` 通过；`cargo fmt` 已应用。
- 实机：新 binary 在 PTY（200×55，临时配置端口 19998）抓取，AI 额度面板显示
  AGY `5H 100%`／`周 81.35%`、OpenCode Go `5H 100%`／`周 100%`／`月 70%`，
  与同钥直连接口及手工 CLI `/usage` 的快照一致（数值仅为当时快照）。
  AGY2 显示「登录已失效」：其 profile 被本机 wrapper 强制文件存储而文件不存在，CLI 实际进入
  交互登录被栅栏中止，属真实未登录，需在终端重新登录 `agy2`，不是显示问题。
- 安装：Release 已原子替换 `~/.local/bin/ai-monitor` 并核对 SHA-256 与构建产物一致；
  已运行的旧进程仍为旧版，退出并重开 `ai-monitor` 后生效。

## 0.8.0 右栏下半改为本月 TOP10 + 远端主机资源（2026-12-06）

- 变更：删除三张柱状图及两张分桶聚合查询（`Bucketed`／`Bucket`／`days_in_month` 一并移除，
  `usage_event` 每次刷新少两次全表分组扫描）；本月模型排行保留并固定 TOP 10；空出区域新增
  `remote_ssh_target` 指向主机的系统资源面板，版式复用 `resources::draw_body`。
- 远端采集：单条常驻 SSH 流，远端只用 shell 内建、采样零 fork；本机线程按间隔写换行驱动，
  只传 `/proc/stat` 的 `cpu*` 行与 9 个 `/proc/meminfo` 键；速率以远端 `/proc/uptime` 为基准。
- 回归：`cargo test -p ai-monitor --offline` 通过（165 库测试 + 1 main + 4 终端集成，1 项联网测试忽略）；
  `cargo clippy -p ai-monitor --all-targets --no-deps` 仅剩 `main.rs` 既有的
  `default_constructed_unit_structs`；`cargo fmt --check` 通过。新增覆盖：文本快照与本机读取走同一
  解析器、标记倒退不出速率、记录分帧／截断／缺段、排行十行、退避上限、下半区不与内容重叠、
  窄窗格堆叠、未配置与连接失败文案。
- 实机（`remote-fixture`）：160×48 窗格内远端面板显示 4 逻辑核、4.8/15.4 GiB、
  3.4/15.7 GiB、NET／DSK 速率、负载与逐核、CPU 趋势，本月排行十行；20 秒 10 次采样共 20.2 KB
  （约 2 KB/次），远端 `sh` 的 CPU 时间在 `ps` 中为 `00:00:00`，本地 ssh 同样为 `00:00:00`；
  ai-monitor 稳态 CPU 由 2.2% 变为 2.3%（单核）。`q` 退出与 `SIGKILL` 后本地 ssh 与远端 shell 均无残留。
- 失败路径：目标不可解析时面板显示「连接失败」与 ssh 原始原因，22 秒内只发起 3 次连接（2/4/8 秒退避）。

## AGY 后台额度查询禁止交互式登录（2026-12-05）

- 根因：AGY/AGY2 的定时 `/usage` 在登录续期失败后进入交互式 OAuth。`BROWSER=/bin/false`
  只覆盖读取该变量的启动器；WSL 的 `/usr/bin/xdg-open` 不读取它，直接调用
  `rundll32.exe url.dll,FileProtocolHandler`，因此仍会打开 Windows 默认浏览器。
- 修复：额度查询进程使用独立 PATH 前缀（`~/.cache/ai-monitor/no-browser`），把
  `xdg-open`、`wslview`、`rundll32.exe`、`cmd.exe`、`powershell.exe`、常见浏览器等全部指向
  立即 `exit 1` 的桩；同时保留 `BROWSER=/bin/false`、移除 `ANTIGRAVITY_BROWSER` 与图形会话变量。
  CLI 输出交互式登录 URL 时，监视 stderr 立即结束整个进程组，返回
  「登录已失效 · 请在终端重新登录」，不再等待 60 秒回调超时。
- 回归：新增「查询不能启动浏览器」（核对 PATH 首位桩、`BROWSER`、无 `DISPLAY`）和
  「交互式登录被中止为认证失败」（桩打印登录提示并在 5 秒内返回 auth 错误）。
  完整 `cargo test -p ai-monitor --locked` 通过（174 库测试 + 1 main + 4 终端集成，1 项联网测试忽略）；
  库 Clippy `--no-deps -D warnings` 与 `cargo fmt --check` 通过。
- 实机：用真实 `agy-real`、隔离配置目录和相同 PATH 桩运行 `/usage`，8.9 秒成功返回
  Gemini 周额度，浏览器桩调用 0 次。

## 0.7.1

日期：2026-11-26，本机 Linux x86_64（WSL2）。

- **去除已停用的 OpenCode GO-2 订阅额度**：停止读取第二把 Go Key；`Source::Go2` 从额度来源、
  `go2_key_file` 从配置键、`go2.key` 从默认路径全部移除，UI 夹具恢复为 4 项 / 5 个 meter 行 /
  10 行额度列表。主 Go 来源的 `/zen/go/v1/usage` 查询、其余来源与读取顺序不变。

## AGY CLI 额度口径修复（2026-10-16，替代上午的修复）

- 上午的验证只确认 production 返回了 Gemini，没有对照 WSL 原生 CLI 的 `/usage`。
  production 的周剩余约 `78.04%`／`77.53%` 对应另一套数值，不能用于补齐 daily 的 Gemini 组。
- 用隔离的 CLI 配置副本运行本机 AGY CLI 1.4.0，仅打开 `/usage`，未发送模型请求。
  通过本地诊断代理核对原生请求：`loadCodeAssist` 使用
  `{"metadata":{"ideType":"ANTIGRAVITY"}}`，从响应读取 `cloudaicompanionProject`；
  `retrieveUserQuotaSummary` 携带该项目，端点均为 `daily-cloudcode-pa.googleapis.com`。
  原生 `User-Agent` 为
  `antigravity/cli/1.4.0 (aidev_client; os_type=linux; arch=amd64; cl=1000494485; auth_method=consumer)`。
- 同令牌对照：无版本的 `antigravity` 请求即使携带项目也缺少 Gemini；带 CLI 版本的请求返回
  Gemini 的 5H／周窗口。修复恢复 daily，使用完整原生请求标识并动态解析各账户项目。
  不再请求 production，不硬编码共享项目，不改写客户端凭据。
- 新增 4 项 HTTP 回归，覆盖固定端点与完整请求标识、账户项目隔离、项目缺失时停止查询，
  以及两个请求阶段的 401／429 传播；新增原生 CLI 响应解析回归，覆盖百分比与重置时间。
- 完整离线测试：188 项库测试、1 项 main 测试、4 项终端退出集成测试通过，2 项联网测试默认忽略。
  显式运行双账户联网验证：两个账户各续期一次并查询两次，均返回 Gemini 5H／周额度，
  原始登录文件字节不变。联网快照：AGY `98.29%`／`97.87%`，AGY2 `98.99%`／`99.01%`。
- 上游还存在快照差异：相同令牌、完整请求标识和请求体连续查询时，AGY 观察到
  `98.29%`／`97.87%` 与 `97.99%`／`97.36%` 两组数值；AGY2 观察到
  `98.99%`／`99.01%` 与 `99.96%`／`99.99%`。原生 `/usage` 也观察到这些变化。
  因而不能用不同时间的固定百分比断言界面始终完全相等；本次修复确保请求来源与口径一致，
  保留上游实际返回的精度和重置时间。
- 严格 Clippy（`--all-targets --no-deps -- -D warnings`）、修改 Rust 文件的格式检查、
  `git diff --check`、Release 构建通过。独立 tmux 中的 Release TUI 返回 Gemini 5H／周窗口，
  无「未返回 Gemini」或「本地服务备用」；其他凭据路径与数据库路径隔离。
- 已原子替换 `~/.local/bin/ai-monitor`，SHA-256 与验证过的 Release 二进制一致。
  旧版备份：`/tmp/ai-monitor-agy-quota-vww8vmum/ai-monitor.before`。
  已运行的监控进程仍为旧版，退出并重新运行 `ai-monitor` 后生效。

## AGY 额度接口上午修复记录（2026-10-16，端点改动已撤销）

- 根因：同一账号、同一访问令牌和空 JSON 请求体查询 `retrieveUserQuotaSummary` 时，
  `daily-cloudcode-pa.googleapis.com` 只返回 `Claude and GPT models`（`3p-weekly`／`3p-5h`），
  缺少 Gemini 组；`cloudcode-pa.googleapis.com` 正常返回 `Gemini Models` 及
  `gemini-weekly`／`gemini-5h`。旧解析器按预期拒绝将第三方模型额度当成 Gemini 额度，因而报
  「未返回 Gemini 共享额度」。修复 `src/http.rs` 的请求地址，统一使用生产端点。
- 新增两项离线回归：生产响应的 Gemini 组选择、5H／周排序、比例精度与各自重置时间，
  以及仅含第三方模型组时明确报错；直接响应、`summary` 包装和原有 `response` 包装均覆盖。
- `cargo test --locked -p ai-monitor`：183 项库测试、1 项 main 测试、4 项终端退出集成测试通过，
  2 项联网测试默认忽略。
- 显式执行 `live_two_profiles_renew_without_client_or_file_writes`：通过。两个真实账号各续期后
  连续查询两次，均返回 Gemini 的 5H／周额度及账号名称；两个登录文件字节保持不变。
- `cargo clippy --locked -p ai-monitor --all-targets --no-deps -- -D warnings`、修改 Rust 文件的
  `rustfmt --check --edition 2024`、`git diff --check`：通过。含依赖的严格 Clippy 检查仍被
  `herdr-usage` 既有的参数数量、冗余闭包、类型复杂度及 `almost_swapped` 等问题阻断；
  全工作区 `cargo fmt --check` 存在既有格式差异，本次未修改这些无关文件。
- `cargo build --release --locked -p ai-monitor --bin ai-monitor`：通过。真实账号 Release TUI
  （独立 tmux socket，180×54，其他凭据和数据库路径隔离）：AGY 显示 5H `99.96%`／周 `78.04%`，
  AGY2 显示 5H `100%`／周 `77.53%`，无「本地服务备用」或 Gemini 缺失错误。
  按 `q` 后进程退出、验证用 HTTP 端口释放。数值仅为验证时快照。
- 已原子替换 `~/.local/bin/ai-monitor`，并校验安装文件与验证过的 Release 二进制 SHA-256 一致；
  旧版保留在 `/tmp/ai-monitor-agy-verify-vu8beg8k/ai-monitor.before`，重启已有监控界面即可使用修复。

## 0.7.0

日期：2026-09-15，本机 Linux x86_64（WSL2）。

- **去除已停用的 GPT-5.3-Codex-Spark 额度卡**（`src/providers/parse.rs` 的 `codex()`）：不再为
  `additional_rate_limits` 里的 Spark 池生成 `Codex · 5.3 Spark` 卡片，也不在账户未返回该池时补
  「账户未返回 Spark 额度」占位卡。识别规则与原先一致（`metered_feature == codex_bengalfox` 或
  `limit_name` 含 `spark`），命中即 `continue`，因此旧响应里仍带着该池时同样不显示；其余独立额度池
  照旧按 `Codex · <limit_name>` 列出。`src/model.rs` 的 `SourceState::placeholders` 随之不再为
  Codex 追加空占位卡，`weekly_hold_until` 的文档注释去掉 Spark 字样（多池停轮询逻辑不变）。
- 回归：`retired_spark_pool_is_never_reported`（带 Spark 池的响应只返回 1 张 `Codex · GPT` 卡、
  周窗口 57%；无独立池时也不多出占位卡）与 `other_codex_pools_keep_their_windows`（非 Spark 池
  仍保留 5H 窗口）。渲染夹具同步去掉该卡：额度面板 `8 项 → 7 项`、meter 行数 `14 → 12`、
  `quota_panel_lines` 总行数 `23 → 20`。
- 回归：`cargo test --locked`：ai-monitor 168 + 1（main）+ 3（`tests/hangup.rs`）+ herdr-usage
  71 + 19 通过，1 项联网测试默认忽略；`cargo clippy --locked --all-targets -- -D warnings` 通过；
  `cargo fmt --check` 对本次改动文件（`providers/parse.rs`、`model.rs`、`ui/quota/tests.rs`、
  `worker.rs`）无差异；工作区另有未提交改动（`config.rs`／`usage.rs`／`ui/token/summary/tests.rs`）
  存在既有格式差异，不在本次范围内。`worker.rs` 回归测试里 `Card::empty("Spark")` 这类标签改为
  中性名（`second pool`／`pool unavailable`），逻辑未变。
- `install.sh` 重新装入 `~/.local/bin/ai-monitor`（Release，页脚自 `Cargo.toml` 取值）。
- 真实 PTY（tmux 120×44，真实凭据、真实账号）：额度面板头部 `7 项`，Codex 只剩 `Codex · GPT`
  （周 63%），全文无 `Spark`／`5.3`；页脚 `v0.7.0`。`q` 退出后 tmux 会话关闭、无残留
  `ai-monitor` 进程、19999 端口释放。

## 0.6.3

日期：2026-09-11，本机 Linux x86_64（WSL2）。

- **三张柱状图固定占据右栏下方 60%、等高均分**（`src/ui.rs` 的 `draw`）：token 面板内边改由
  整行计算的四段布局——列表 40%，其余对半切三份、余行归列表（百分比约束各自取整会把三张图
  分成 8／9 行不等高）。三张图由 `draw_charts` 直接画进各自矩形，不再作为滚动文本行参与滚动；
  `token_lines` 退化为只产出排行＋区间统计的顶部块，模型数按 6→4→3→2→1→0 降档，仍以总计卡
  兜底。每个图表矩形留一行空隙（`chart_rows` = 矩形高 − 4）；矩形不足 4 行高时整块面板退回
  滚动列表（`charts_drawn` 条件）。
- **Y 轴上限 250M→200M、3B→2B**（`HOURLY_CEILING`／`DAILY_CEILING`，金额仍 $400）；柱高
  按 8／5／4／2 行取整（`chart_rows`），行边界落在上限的四等分／五等分／二等分档位上，
  `histogram` 的档位标注改为行数 ≤5 时标满每个行边界、更高时隔行标注——刻度因此都是整数档
  （200M／160M／120M／80M／40M），不再出现八等分推导的 `188M`。
- 回归：`the_three_charts_share_the_bottom_sixty_percent_equally`（三标题等距、首图在 40% 线）、
  `the_y_axis_labels_are_round_shares_of_their_ceilings`（全套整数档标签、无 188M／250M／3B）、
  `chart_rows_snap_to_round_divisions_of_the_ceiling`、`a_pane_too_short_for_the_charts_hands_
  the_panel_back_to_the_list`；`axis_origin_is_zero_and_the_ceiling_labels_stay_short` 断言
  `200M`／`2B`；`chart_bars_carry_the_band_colour_of_their_share` 改为从渲染缓冲取色。
- 回归：`cargo test --locked`：ai-monitor 112 + 1（main）+ 2（`tests/hangup.rs`）+ herdr-usage
  65 + 19 通过，1 项联网测试默认忽略；`cargo clippy --locked --all-targets -- -D warnings`、
  `cargo fmt --check` 通过。
- 真实 PTY（tmux 180×52 与 100×34，真实 `usage.db` 只读）：180×52 下三张图等高（每张 10 行矩形、
  柱高 5 行），Y 轴实测 `200M／160M／120M／80M／40M`、`2B／1.6B／1.2B／0.8B／0.4B`、
  `$400／$320／$240／$160／$80`；100×34 下降档为每张 2 行柱（`200M／100M`、`2B／1B`、`$200／$0`）
  且三图仍等高。页脚 `v0.6.3`；`q` 退出后 tmux 会话关闭、无残留 `ai-monitor` 进程。

## 0.6.2

日期：2026-09-11，本机 Linux x86_64（WSL2）。

- **柱宽统一**（`src/ui.rs` 的 `histogram`）：绘图区的列不再按 Bresenham 塞进柱子（那会让相邻柱子
  一格宽／两格宽交替），改为「每根柱子同样的 `bar_width` + 剩余列平均分给柱间间隙」：
  `pitch = plot / columns`，`pitch >= 2` 时 `bar_width = pitch - 1`、柱身用实心 `█`；
  `pitch < 2` 时 `bar_width = 1`、柱身用 3/4 格宽的 `▊`（格内让出亚格间隙），
  `gap_cells = plot - columns * bar_width` 按 Bresenham 分摊到 `columns - 1` 个间隙上。
  柱子起点表 `starts` 同时用于柱身定位与刻度中心，刻度与柱子不再各算一套。
- 回归：`every_bar_is_narrower_than_its_cell` 改写为 `bar_layout_is_uniform`——104 列（绘图区 96 格、
  96 根柱）下整行 96 个 `▊`、无空格；200 列下 96 个 `█`、96 个空格、95 个间隙每个 1–2 格。
  `a_period_chart_is_stretched_across_the_pane` 改按 `▊`+`█` 统计。
- 回归：`cargo test --offline`：ai-monitor 108 + 1（main）+ 2（`tests/hangup.rs`）+ herdr-usage
  65 + 19 通过，1 项联网测试默认忽略；`cargo clippy --offline --all-targets -- -D warnings`、
  `cargo fmt --check` 通过。
- 回归定位（用截图反推，模型无视觉输入）：把用户截图按像素测量，基线间距 208.5px → 每字符行 26px，
  刻度中心间距 63／50.5px 交替 → 相邻柱宽在 1–2 格之间交替，正是「不美观」的来源；由柱数
  96 与刻度跨度反推绘图区约 113 格、窗口约 171 列。修复后同宽度实测柱宽一致。
- 真实 PTY（tmux 120／160／171／200 列，真实 `usage.db` 只读）：120 列「每柱 30分钟」、160 列
  「每柱 15分钟」、171 列「每柱 15分钟」，柱宽一致；「每天」「金额」在 171 列的绘图区（113 格）放不下
  120 个六小时柱，按窗格合并为「每柱 12小时」，宽于约 180 列即为 6 小时。页脚 `v0.6.2`；
  `q` 退出后 tmux 会话关闭、无残留进程。

## 0.6.1

日期：2026-09-11，本机 Linux x86_64（WSL2）。

- **柱子改用 3/4 宽的 `▊`**（`src/ui.rs`）：整格填充从 `█` 换成 `▊`，间隔内建在字形里，因此
  **每一根**柱子（含只有一格宽的柱子）都有间隔，不再需要让出整列留白；`histogram` 的合并规则保持
  原样（只在桶数超过绘图区列数时合并），「每天」「金额」图因此在 200 列窗格下仍是 `每柱 6小时`。
  柱顶不足一格的部分没有窄字形可用，仍用整格的下半块（`▁▂▃▄▅▆▇`）。
- **每小时上限 300M → 250M**（`HOURLY_CEILING`）：`axis_origin_is_zero_and_the_ceiling_labels_
  stay_short` 断言 `250M`，真实 PTY 实测 Y 轴顶端 `250M ┤`。
- 回归：`multi_column_bars_leave_a_gap` 改写为 `every_bar_is_narrower_than_its_cell`（104／140／200
  三档宽度下，绘图区内每个填充格都是 `▊`、不出现 `█` 或 `░`）；`a_period_chart_is_stretched_
  across_the_pane` 与 `chart_bars_carry_the_band_colour_of_their_share` 改按 `▊` 统计；
  `an_empty_bucket_is_drawn_as_empty_track` 追加不出现 `▊`。
- 回归：`cargo test --offline`：ai-monitor 108 + 1（main）+ 2（`tests/hangup.rs`）+ herdr-usage
  65 + 19 通过，1 项联网测试默认忽略；`cargo clippy --offline --all-targets -- -D warnings`、
  `cargo fmt --check` 通过。
- 真实 PTY（tmux 200×40，真实 `usage.db` 只读）：`每小时 · 每柱 15分钟` 满高柱子行呈
  `▃▊▊▊▆▆▄▂▂▃▃▃▂`、`▄▄▊▊▊▊▊▊▊▊▊▊▊▊▃▊▊▇▊▊▊`，柱间为字形自带的背景缝；`每天 · 每柱 6小时` 与
  `金额 · 每柱 6小时` 保持六小时分桶；页脚 `v0.6.1`。`q` 退出后 tmux 会话关闭、无残留进程。

## 0.6.0

日期：2026-09-11，本机 Linux x86_64（WSL2）。

- **每小时上限 500M → 300M**（`src/ui.rs` 的 `HOURLY_CEILING`）：`axis_origin_is_zero_and_the_
  ceiling_labels_stay_short` 断言 `axis_label(HOURLY_CEILING, 1e6, "M") == "300M"`，真实 PTY
  实测 Y 轴顶端为 `300M ┤`。
- **柱子留白间隔**：柱子按自己槽位的 80% 绘制，`gap = width/5` 且至少 1 列（`width >= 2` 时），
  其余列画空白，相邻柱子因此有可见空隙；宽度只有 1 列的柱子没有余量，保持实心。新增
  `multi_column_bars_leave_a_gap`：96 根满高柱子在 140 列下（绘图区 132 列、其中 36 根占两列）
  绘图区内 `█` 计 96 列、空白 36 列、不含任何阴影字符；在 104 列（绘图区恰好 96 列）下 `█` 计
  96 列、空白 0 列。
- **删除「计价 NN%」**：`UsageTotal.coverage` 字段删除（`src/model.rs`）；`Reader::total`
  （`src/usage.rs`）不再查 `COUNT(*)`／未计价数／被忽略数，也不再连接 `model_alias`，SQL 只
  `SELECT SUM(input_total + output_total), SUM(cost_usd)`；`interval_card` 与 `total_card` 的
  角标分支与只服务于角标的 `pad_left` 一并删除（带框总计现在只有 3 行内容）。
  回归改写：`the_interval_rows_mark_partial_coverage` → `no_row_carries_a_priced_share_badge`
  （13／24／38 行三种高度下断言全文不含「计价」，且 `当日` 行仍带 `tokens` 与金额）；
  `visual_render_check_token_panel` 追加 `!text.contains("计价")`。usage 侧三条 coverage 回归
  （`coverage_excludes_ignored_events_from_both_sides`、`an_unpriced_event_stays_in_the_
  denominator`、`an_empty_table_reports_no_coverage_rather_than_zero_percent`）合并为两条：
  `totals_count_every_event_ignored_models_included`（含 ignore 别名时总计仍是 33 tokens／$0.5，
  说明别名只过滤排行、不过滤合计）与 `an_empty_table_totals_zero`。
- 回归：`cargo test --offline`：ai-monitor 108 + 1（main）+ 2（`tests/hangup.rs`）+ herdr-usage
  65 + 19 通过，1 项联网测试默认忽略；`cargo clippy --offline --all-targets -- -D warnings`、
  `cargo fmt --check` 通过。
- 真实 PTY（tmux 200×40，真实 `usage.db` 只读）：`每小时 · 每柱 15分钟` 的 Y 轴顶端为 `300M`、
  满高柱子行呈 `▂▇ ▆▅ ▄▂ ▂▂ ▂`（柱间留白而非阴影字符）；区间统计与 `总计` 框内不再出现「计价」行，
  页脚 `v0.6.0`。`q` 退出后 tmux 会话关闭、无残留 `ai-monitor` 进程。

## 0.5.0

日期：2026-09-11，本机 Linux x86_64（WSL2）。

- **三张柱状图重做**（`src/ui.rs`）：`histograms_section` 的条目从
  `(当日/本周/当月, 配额)` 改为 `Chart { label, series, ceiling, span_seconds, tick_buckets,
  `first_tick` }`，依次为「每小时」（`Series::Tokens(&usage.hours.buckets)`，上限
  `HOURLY_CEILING=500M`，每柱 15 分钟）、「每天」（`usage.month.buckets`，
  `DAILY_CEILING=3B`，每柱 6 小时）和「金额」（`Series::Money(&usage.month.costs)`，
  `COST_CEILING=$400`，与「每天」同桶同轴）；两张 token 图的 `tick_buckets` 均为 4，即四个
  15 分钟桶一小时、四个 6 小时桶一天。删除 `DAILY_QUOTA`／`WEEKLY_QUOTA`／`MONTHLY_QUOTA`
  与标题里的 `(配额 …)` 文案，界面上不再出现「配额」二字（`visual_render_check_token_panel`
  断言 `!text.contains("配额")`）。
- **Y 轴与配色**：`bar_color(share)` 按占上限的比例取色——`<30%` 浅绿 `BAR_LOW`、`30–80%` 蓝
  `BAR_MID`、`80–95%` 深蓝 `BAR_HIGH`、`≥95%` 红 `RED`；两张 token 图共用同一函数。删除原来
  按「当前桶」高亮绿的 `current_bucket`／`current_bucket_at`（同一根柱子只能有一种语义）。
  金额轴用 `label_of` 走 `$NNN` 整数格式，顶端 `$400`、基线 `$0`。
- **X 轴刻度**：`bucket_labels`（首/中/末四个桶号）改为 `tick_labels`——每个小时（或每天）一个候选
  刻度，位于其首个基础桶所在合并柱的中心，数字居中；与前一个冲突时跳过，末位被挤掉时钉到绘图区
  右缘。基线规则里同一列换成 `┴` 作为刻度符号。删除 `Bucketed::first_bucket` 与 `Bucket::first`。
- **数据层**（`src/usage.rs`、`src/model.rs`）：`Bucket` 改为 `QuarterHour`（当天 96 个 15 分钟桶，
  索引 = `hour*4 + minute/15`）与 `SixHour`（当月每天四个桶，索引 = `(day-1)*4 + hour/6`），
  用 `strftime(…, 'unixepoch', 'localtime')` 在 SQL 里算本地时间桶；`buckets()` 一次
  `GROUP BY` 同时取回 `SUM(input+output)` 与 `SUM(cost_usd)`，`Bucketed` 增加与之等长的
  `costs: Vec<f64>`；`UsageStats` 的 `day/week/month/year: Bucketed` 收敛为 `hours` 与 `month`
  （区间合计 `day_total/week_total/month_total/year_total` 不变，区间统计列仍显示当日／本周／当月）。
- **宽度余数均匀分摊**：合并后 `widths[i] = base + (i+1)*extra/columns - i*extra/columns`。
  原先把余数全给前几根柱子，在按小时／按天标刻度的新轴上会把一天的前半段拉宽、后半段压扁，
  实测 200 列窗格下 `每天` 图第 1–15 天宽 2 列、第 16–30 天宽 1 列，刻度间距因此忽宽忽窄。
- 降级顺序：`token_lines` 的阶梯仍为 `(模型数, 图数, 柱高)`，`histograms_section` 取前 `figures`
  张图，因此先丢「金额」、再丢「每天」、「每小时」最后消失；单张图在窗格装不下时柱高先降到 1 行。
- 回归：`cargo test --offline`：ai-monitor 108 + 1（main）+ 2（`tests/hangup.rs`）+ herdr-usage 65 + 19
  通过，1 项联网测试默认忽略；`cargo clippy --offline --all-targets -- -D warnings`、`cargo fmt --check`
  通过。新增 `bar_colours_follow_the_fixed_bands`（八条边界值逐条断言阈值归属）、
  `chart_bars_carry_the_band_colour_of_their_share`（20%／50%／90%／100% 四根柱子的 glyph
  span 分别带 `BAR_LOW`／`BAR_MID`／`BAR_HIGH`／`RED`）、
  `histogram_draws_its_ceiling_and_hourly_ticks`（96 桶 140 列：标题 `每柱 15分钟`、24 个小时刻度、
  `0`／`6`／`12`／`18`／`23` 齐全）、`the_daily_and_money_charts_tick_days_and_label_dollars`
  （30 天 120 桶：30 个日刻度、`$400 ┤` 与 `$0 └`）；改写 `buckets_cover_the_whole_calendar_and_
  zero_fill_gaps`（96 桶、`hour*4+minute/15` 落位、金额同桶）、`the_month_histogram_follows_the_
  real_month_length`（`天数*4`）与 `six_hour_buckets_split_a_day_into_four`（同一天 00:30 与 07:00
  落在相邻桶、金额同桶、day 1 保持零）。删除随功能消失的 `current_bucket_*` 两条回归。
- 真实 PTY（tmux 200×45，真实 `~/.local/share/herdr/usage.db` 只读）：`每小时 · 每柱 15分钟`
  实测 X 轴 `0…23` 小时刻度齐全、基线每 8 列一个 `┴`（96 柱在 182 列绘图区宽 2 列）；`每天 · 每柱
  6小时` 与 `金额 · 每柱 6小时` 的 X 轴 `1…30` 天刻度齐全；Y 轴顶端实测 `500M`／`3B`／`$400`，
  基线 `0 └`／`$0 └`。窗格不够宽时按标题上标注的跨度合并（例如 token 内宽 90 列时「每天」显示
  `每柱 12小时`），保证绘图区仍然左右到边。`q` 退出后 tmux 会话关闭、无残留 `ai-monitor` 进程。

## 0.4.1

日期：2026-09-11，本机 Linux x86_64（WSL2）。

- **右栏重排**（`src/ui.rs`）：token 面板顶部改为左右两块。左块是模型排行，宽度取
  `width * 7 / 10`（70%），行内「模型名 + `IN`／`OUT`／`THINK`／`合计`／`COST`」，数值列右对齐、
  列间留 `VALUE_GAP=1`，名字与首个数值间留 `NAME_GAP=1`，两块之间留 `BLOCK_GAP=2`；
  右块是区间统计列（30%），`当日`／`本周`／`当月` 的 token 数与金额右对齐成列，`计价 NN%`
  角标右对齐在金额下方，历史 `总计` 用 `╔═╗`／`╚═╝` 双线方框居中包住（上限 `TOTAL_BOX_MAX=34` 列）。
  删除 `caveat`（「模型表为近24小时；总计为历史全量；日/周/月为各自区间」）与 `interval_summary`／
  `interval_line`／`total_line`，新增 `stats_column`／`interval_card`／`total_card`／`framed_row`／
  `amount_text`／`pad_left`／`join_columns`／`top_block_widths`。
- 降级：`width < SPLIT_MIN_WIDTH=64` 时两块上下堆叠、各自占满整宽；模型表在
  `NAME_MIN(10) + NAME_GAP + 数值列` 放不下时按 `COST` → `合计` → `THINK` 丢列，`IN`／`OUT` 保留；
  统计列的 token 单位按 `tokens` → `tok` → 空 依次降级，行放不下金额时金额单独占一行，
  连方框都放不下时 `总计` 退化为三行无框文本。宽度取自窗格内宽，因此 80 列终端（token 内宽 46）
  走堆叠、120 列（70）走并排。
- **两处按列宽计算的修正**：(1) 角标 `计价 98%` 原先用 `format!("{:>width$}")` 补位，按字符数
  而非显示列数，CJK 使该行比预期宽 1 列、把行尾 `%` 顶到边框外被裁掉（`TestBackend` 实测
  行宽 27 > 26）；改为 `pad_left` 按 `columns()` 补位。(2) `histogram` 的绘图区宽度原为
  `width - (AXIS_WIDTH + 1)`，但轴前缀（`AXIS_WIDTH` + 尾空格 + `┤`）实际占 `AXIS_WIDTH + 2` 列，
  每根柱行因此比窗格宽 1 列、最右一列被右边框裁掉；改为 `width - (AXIS_WIDTH + 2)`。
  区间名的标题也可能超过窄窗格，改为 `truncate(title, width)` 显式截断。
- 回归：`cargo test --workspace`：ai-monitor 107 + 1（main）+ 2（`tests/hangup.rs`）+
  herdr-usage 65 + 19 项通过，1 项联网测试默认忽略；`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo fmt --check` 通过。新增 `no_token_row_is_wider_than_its_pane`（26..160 列逐宽断言每一行
  不超过窗格宽度，正是上面两处越界会失败的用例）、`the_summary_column_sits_to_the_right_of_the_ranking`
  （同一行里模型名在区间标签左侧、总计带框、说明行已删）。改写随布局变化的
  `a_narrow_pane_drops_columns_rather_than_wrapping`（丢列阈值 50／42／35／29 列）与
  `the_last_column_survives_a_pane_that_barely_fits_it`（50 列时 `COST` 不被裁成 `COS`）。
- 真实 PTY（tmux + `AI_MONITOR_CONFIG` 指向临时 `usage.db`，318 条事件／6 个模型，其中 1 个无
  价格）：
  - 150×40：模型排行 6 行紧贴左 70%，`IN` 实测 `9.6M(87.50%)`／`5.2M(78.84%)`／`3.4M(85.29%)`／
    `2.1M(71.42%)`／`900K(55.55%)`／`399K(50.00%)`，右列为
    `当日 18.3M tokens $23.04`／`本周 41.6M tokens $52.38`／`当月 69.3M tokens $87.30`，
    总计框内为 `157.1M tokens`／`$197.9`／`计价 83%`；说明行已消失。
  - 120×32：`COST` 列按规则丢弃，合计列紧贴左块，右列降级为无单位
    （`当日 18.3M $23.04`）但方框仍完整。
  - 90×30：token 内宽 56 < 64，两块上下堆叠，模型表占满整宽（五列齐全），统计列与方框在其下方
    居左。
  - `q` 退出后 tmux 会话关闭、无残留 `ai-monitor` 进程。

## 0.4.0

日期：2026-09-11，本机 Linux x86_64（WSL2）。

- **单页左右两栏**（`src/ui.rs`）：删除 `Page` 枚举与 `t` 整页切换，`draw` 改为
  `Layout::horizontal([Length(sidebar_width), Min(0)])`——左栏上为系统资源、下为 AI 额度，
  右栏为本地 Token（模型表/柱状图/区间合计/总计）。左栏宽度取窗格 2/5 并夹在 28..48 列、
  不超过一半；两栏内容各自建行，共用同一个 `view.scroll`（各自按自身长度收敛），
  因此一个滚动位置即可翻动额度列表与 token 列表。系统面板高度 `cores+8` 与 `height/3` 取大，
  并在窗格底部留 8 行给额度列表。
- 删除项：`Page`、`FooterAction::TogglePage`、`ModelUsage::hit_ratio`、`local_usage_line`
  （两页合并后「本地消耗」行与右栏「总计」重复，随之删除）；`main.rs` 去掉 `t` 键分支。
- **缓存命中率两位小数截断**（`src/model.rs`）：`hit_display()` 用
  `cache_read as u128 * 10_000 / input_total as u128` 整数取整到万分之一，再
  `format!("{}.{:02}%", bp / 100, bp % 100)`。整数除法天然向下取整，不存在浮点误差把
  `96.66%` 抬成 `96.67%` 的问题；`input_total == 0` 仍显示 `0(—)`。
- 回归：`cargo test --offline`：ai-monitor 105 + 1 + 2（`tests/hangup.rs`）+ herdr-usage 65 + 19 项通过，
  1 项联网测试默认忽略；`cargo clippy --offline --all-targets -- -D warnings`、`cargo fmt --check` 通过。
  新增/改写回归：`cache_hit_share_is_truncated_at_two_decimals_not_rounded`
  （1/3→`33.33%`、29/30→`96.66%`、7/8→`87.50%`）、`the_two_panels_carry_distinct_titles`、
  `the_system_and_token_panels_share_one_screen`、`the_footer_no_longer_offers_a_page_switch`；
  删除随功能消失的切页回归。
- 真实 PTY（tmux 110×34，真实 `~/.local/share/herdr/usage.db`，只读）：
  左栏 `系统资源 · 已用` + `AI 额度 · 剩余`，右栏 `本地消耗 · Token (24H)`；`IN` 列实测
  `1.7B(98.25%)`/`212.0M(98.31%)`/`168.4M(99.19%)`/`59.6M(98.84%)`/`39.3M(95.13%)`/`23.6M(95.11%)`，
  与 SQL 直算的截断值逐一相符（四舍五入会得到 98.26/98.32/99.20/98.85/95.12）；页脚为
  `r 刷新   ↑↓ 滚动   q 退出`，无 `t` 提示；按 `t` 画面不变；`↓` 同时翻动两栏；`q` 退出后
  tmux 会话关闭、无残留 `ai-monitor` 进程。
- **修复 pty 挂断后残留满核自旋**（`src/main.rs`）。现象：关闭终端窗口 / `tmux kill-session`
  后进程不退出、`state=R` 且持续烧满一个核。
  - 根因（对照实验定位）：挂断时内核同时发出 `SIGHUP`，`on_signal` 置 `SHUTDOWN`；看门狗把
    `SHUTDOWN` 当作「主循环会自己退」而直接 `return`，于是**恰好在它唯一还能救场的时刻收工**。
    主循环此刻正卡在 crossterm 的事件源里（挂断后读到 EOF 空转，0.3.2 已定位），读不到该标志。
  - 判活本身没有问题：实测挂断后 `open("/dev/tty")` 返回 `ENXIO`、`TIOCGWINSZ` 返回 `EIO`，
    `terminal_alive()` 会正确返回 false。（本文件先前一版把根因写成「判活看不见挂断」，是错的：
    那个探针的子进程继承了 pty master，pty 根本没挂断，结论作废。）
  - 对照实验：`signal.pthread_sigmask` 屏蔽 SIGHUP 后再启动，挂断后能正常退出（证明判活有效）；
    正常处理 SIGHUP 时残留（证明是 `SHUTDOWN` 提前退场）。
  - 修复：新增 `FINISHED` 标志，只由主循环离开事件循环后设置；看门狗只在 `FINISHED` 时返回，
    `SHUTDOWN` 不再让它退休。行为不变的部分：主循环正常退出前会 `join` 看门狗，`q` 仍是 200ms 级退出。
  - 修复后实测三条路径（tmux 100×30）：`kill-session` 1014ms（一个探测周期）、`q` 202ms、
    `SIGTERM` 201ms，均无残留进程。
  - 回归测试 `tests/hangup.rs`（用 tmux + 独立 socket，tmux 缺失时跳过）：修复前
    `killing_the_terminal_ends_the_ui` 失败（10s 后进程仍在），修复后 1.00s 退出；`q` 路径 50ms。
    说明：自带 `posix_openpt` 的直连 pty 测不出这个 bug —— 由测试进程自己关闭 master 时，UI 走的是
    crossterm 的报错退出路径，压根不用看门狗，因此那种写法在修复前后都会通过，故未采用。
  - 清理：`2483803`（15:29 启动）与 `3028210`（17:55 启动）两个孤儿（ppid 为 init、无控制终端、
    满核自旋、二进制已被覆盖）已 SIGKILL；`3137522` 是仍在用的交互会话（tty pts/34、0 CPU），未动。

## 0.3.2

日期：2026-09-11，本机 Linux x86_64（WSL2）。

- **修复孤儿进程满核忙等**：终端（pty master）关闭后，旧进程在 crossterm 0.29 的
  `event::poll` 内 100% 占用一个核、永不退出，且 SIGTERM/SIGHUP 仅置位主循环永远读不到的
  shutdown 标志。多会话环境下每次二进制重编译都留下一批孤儿（实测单机 12 个 ≈ 10 核负载）。
- 根因（源码级定位 + pty 复现）：crossterm unix `mio.rs` TTY 分支 `read() == Ok(0)`（EOF）
  既不 break 也不报错，内层 `loop` 空转；EOF 后 epoll 永远就绪，`event::poll` 不再返回，
  主循环永远无法复查 shutdown 标志（crossterm 0.28.1 同样存在）。
- 修复（`src/main.rs`，不改上游依赖）：新增 `terminal_alive()`（`open("/dev/tty")` +
  `TIOCGWINSZ`，挂断后 open 返回 ENXIO）与后台看门狗线程 `watch_terminal()`（1s 探测）。
  检测到挂断即恢复 termios/备用屏幕并 `exit(0)`；探测先于 shutdown 标志检查，避免
  `SIGHUP` 置位标志使看门狗提前退出的竞态。主循环 `event::poll` 错误按终端拆除处理
  （EINTR 继续，其余退出），退出路径 join 看门狗。
- 新增回归 `hangup_tests::a_missing_controlling_terminal_reports_dead`（cargo test 环境
  无控制 tty，确定性覆盖探测失败路径）。
- 真实 PTY 对照（python pty + TIOCSCTTY + DSR 应答，挂断后采样 `/proc/<pid>/stat` ticks）：
  修复前 100.0 ticks/s 且 5 秒后仍存活（含 0.1.8 备份二进制），修复后 ≈ 20 ticks/s（退出
  过渡期）且立即退出；`q` 正常退出 rc=0，termios/备用屏幕恢复正常。
- `cargo test --locked`：93 项通过，1 项联网测试默认忽略；`cargo clippy --all-targets --
  -D warnings`、`cargo fmt --check` 通过；`cargo build --release --locked` 后经 `install.sh`
  安装至 `~/.local/bin/ai-monitor`（sha256 de6fc6cf…）。
- **修复柱状图 Y 轴刻度与 X 轴对齐**（`src/ui.rs`）：Y 轴原先只有顶端一格有数字，且顶格
  打的是行的下边界值（height=1 时甚至打出 `0`）；改为按行**顶**边界打值，顶格恒为区间
  最大值、中间档位随窗格高度最多三档、基线 `0` 唯一（全零数据时只保留基线）。X 轴桶号
  从柱子左边缘改为居中对齐（`offset + span/2 − text.len/2`），末档贴边时钉在图内不截断；
  合并桶时区间名标注每柱跨度（`当月 · 每柱 N`）。死参数 `span_label` 随 cutover 删除。
- 取证：临时 `examples/dump_tokens.rs`（TestBackend）扫 80×24/21/19/17/15/13 与
  60/80/100/140 宽，确认 bars=4/3/2/1 各档刻度无重复 `0`、顶格为最大值；取证后删除。
- 真实 PTY（tmux 110×34，`t` 切 token 页）：当月 `473M/315M/158M/0M`、当日
  `201M/134M/67M/0M`，X 轴 `1/10/20/30` 居中且末档完整；110×24 降为当日单图
  `201M/100M/0M`；110×20 降柱高保总计；`q` 退出 tmux 会话关闭、无残留进程。
- `cargo test --offline`：92 项通过（含 README 版本一致性回归），`cargo clippy --offline
  --all-targets -- -D warnings`、`cargo fmt --check` 通过；`cargo build --release --offline
  --locked` 后经 `install.sh` 安装（sha256 8fa11237…）。

## 0.2.0

日期：2026-09-11，本机 Linux x86_64。

- `cargo test --offline`：85 项通过，1 项真实 Google 联网测试默认忽略（0.1.8 为 54 项）。
- `cargo clippy --offline --all-targets -- -D warnings`、`cargo fmt --check`：通过。
- 新增 token 页（`src/usage.rs` + `ui.rs`）：只读 `~/.local/share/herdr/usage.db`，
  与系统区 1s 采样解耦的独立 60s 线程，经既有 `mpsc::Sender<Update>` 投递 `Update::Usage`。
- 页脚加 `t 切换token`；窄窗格按宽度降级（依次丢弃滚动提示 → 切换提示），不再与版本号重叠。
- 覆盖率口径：`priced / (all − ignored)`，`ignored ⊆ unpriced`，分子不重复扣减。
  memory sqlite 实测 3 事件（2 ignore + 1 已计价）→ 1.00；2 事件（1 未识别）→ 0.50。
- 模型表按 `COALESCE(alias.model_id, event.model)` 归并：`GROUP BY model` 会绑定到基列
  `e.model`，同一模型跨 client 仍会拆成两行 —— 已改为按表达式分组并写回归。
- 柱状图用 `strftime('%H'/'%d'/'%m', …, 'unixepoch','localtime')` 日历分桶：固定桶宽会让
  `2026-03-01` 落进 2 月桶；当月桶数按实际天数（28/29/30/31），空桶补零。
- 高度不足按既定顺序裁减，总计行最后消失（`the_total_line_survives_the_shortest_pane`）。
- 新增回归：切页重置 `scroll`、两页页脚都含切换提示、DB 缺失显示「未连接」不显示 `$0.00`、
  首页与 token 页同一数字、窄窗格丢弃 THINK/CACHE 但保留 IN/OUT/COST 且不被裁成 `COS`、
  表头与数值按**终端列**对齐、`compact()`/`money()` 边界、空桶不画成实心条。
- 真实 PTY 对照（tmux 110×34 与 34×20，隔离配置指向不存在的凭据路径，无真实账号请求）：
  额度页与 token 页均正常渲染，`t` 切换、滚动、`q` 退出及 termios/备用屏幕恢复正常。


## 0.1.8

日期：2026-09-09，本机 Linux x86_64。

- `cargo test --offline --locked`：54 项通过，1 项真实 Google 联网测试默认忽略。
- `cargo clippy --offline --locked --all-targets -- -D warnings`、`cargo fmt --check`：通过。
- `cargo build --release --offline --locked --bin ai-monitor`：通过。
- 新增 7 项回归测试，覆盖 GPT/Spark 独立池轮询、所有池耗尽时最早重置恢复、空订阅占位与未知额度、账号切换清等待、手动刷新失败标旧、配置刷新周期及过期边界、网卡/磁盘集合变化、单设备计数器回退、采集缺失后的恢复及网络/磁盘故障隔离。
- Release 伪终端对照：80×42、20×10、32×24 缩放，刷新、滚动、q 退出及 termios/备用屏幕恢复通过；新版页脚确认 `v0.1.8`。
- 对照测试使用隔离配置，所有凭据路径指向不存在的临时文件，并移除 OpenRouter Key 环境变量，无真实账号请求。启动 2 秒时，旧版 19 线程、新版 9 线程；RSS 单次快照分别为 5752 kB / 5012 kB。线程差异来自共享 HTTP 客户端，RSS 仅为该隔离场景观察值，不代表长期或联网内存上限。
- 本次未执行真实账号接口验证或长期 CPU/内存压力测试。AGY 双账户隔离、续期、凭据轮换和有界重试由既有离线测试覆盖。
- 安装前保留源码与旧版二进制：`../backups/before-0.1.8-20260909-121039/`。

## 0.1.7

- `cargo test --locked`：47 项通过，1 项联网测试默认忽略。
- `cargo clippy --locked --all-targets -- -D warnings` 与 `cargo fmt --check`：通过。
- Go 整数恢复整数显示（`go_keeps_official_precision_without_padding_integers` 重写）；新增 `footer_shows_version_at_bottom_right`（80×24 末行以版本结尾，版本取自 `CARGO_PKG_VERSION` 不随升级腐烂）。
- 全量审计结论：删三处真冗余（调用方重复 `.min(2)`、`decimals` 重叠整数判断、`SystemSampler::new` 手写 `Default`）；其余如 AGY 占位回退、`percent` 渲染限位、protobuf 显式跳过分支均有独立职责，保留。

## 0.1.6

- `cargo test --locked`：46 项通过，1 项联网测试默认忽略。
- `cargo clippy --locked --all-targets -- -D warnings` 与 `cargo fmt --check`：通过。
- 实测官方 Go 接口返回整数 `percent`（`2`／`1`／`0`，Go 序列化整数 float 无小数点），`go_keeps_one_decimal_place_from_official_percent` 改为整数也保底 1 位；新增 `exhausted_weekly_quota_records_hold_until_reset`（用尽记等待、恢复／授权失效清除）、`exhausted_weekly_source_shows_wait_instead_of_stale`（超 120 秒不标旧、标题显示 `等1d 23h`）。
- 启动时 AGY 双账户续期连接失败为瞬时网络抖动：`http.refresh` 的 send 在 12 秒超时内失败，worker 按既有退避 60 秒后重试成功；与 0.1.5／0.1.6 改动无关。

## 0.1.5

- `cargo test --locked`：44 项通过，1 项联网测试默认忽略（0.1.4 为 38 项）。
- `cargo clippy --locked --all-targets -- -D warnings` 与 `cargo fmt --check`：通过。
- 新增 `percentage_keeps_official_decimal_places`（Go 1 位小数：`100.0%`／`68.8%`／`0.0%`，整数官方保持 `82%`）、`go_keeps_one_decimal_place_from_official_percent`、`agy_fraction_precision_shifts_with_remaining_percent`、`exhausted_weekly_quota_waits_for_reset_instead_of_polling`（5H 将先到期也不提前问，等 6 天周重置）、`weekly_wait_needs_a_known_reset_time`（无重置时间／未用尽／月额度耗尽都不停轮询）。

## 0.1.4

- `cargo test --locked`：38 项通过，1 项联网测试默认忽略。
- `cargo clippy --locked --all-targets -- -D warnings` 与 `cargo fmt --check`：通过。
- 吞吐字段固定为六字符：三位整数、一级单位和 `/s`；覆盖 K→M→G→T 边界。
- 44×42 实机伪终端确认 `NET ↓ 037K/s ↑ 024K/s`、`DSK R 000K/s W 000K/s` 对齐稳定；缩放、滚动、刷新、退出及 termios 恢复通过。
- 白底终端配色（0.1.4 修订）：CPU／MEM／SWP／NET／DSK、每核占用率、额度条与状态文字的前景色对白底全部达到 WCAG AA 4.5:1 以上（旧配色最低仅 1.74:1）；进度条填充对轨道 ≥3:1。
- 新增 `inks_clear_wcag_aa_on_a_white_terminal`、`gauge_fill_and_label_stay_readable_on_the_track`、`gauge_label_is_inked_per_column_across_the_fill_boundary`：38 项通过，1 项联网测试默认忽略。将 AMBER 与 TRACK 还原为旧值时断言失败，可用于防回归。

## 0.1.3

- `cargo test --locked`：35 项通过，1 项联网测试默认忽略。
- `cargo clippy --locked --all-targets -- -D warnings`：通过。
- `cargo fmt --check`：通过。
- 真实 `/proc` 与 `/sys` 采样：默认路由接口下载／上传速度和顶层块设备读取／写入速度均成功显示。
- 44×42 伪终端显示、20×10 缩放、32×24 滚动、手动刷新、退出及 termios 恢复：通过。

## 0.1.2

- `cargo test --locked`：31 项通过，1 项联网测试默认忽略。
- `cargo clippy --locked --all-targets -- -D warnings`：通过。
- `cargo fmt --check`：通过。
- 44×42 伪终端实测：CPU01—CPU12 在总 CPU 趋势左侧逐行显示占用率和强度符号；额度区保持可滚动。
- 20×10 缩放、32×24 滚动、手动刷新、退出及 termios 恢复：通过。

## 0.1.1

日期：2026-09-06，本机 Debian / Linux x86_64。

- `cargo test --locked`：30 项通过，1 项联网测试默认忽略。
- `cargo test --locked live_two_profiles_renew_without_client_or_file_writes -- --ignored --nocapture`：通过。使用两个真实账户，在内存中强制令牌过期以验证 Google 自动续期，每个账户连续查询两次；客户端登录文件字节不变。
- `cargo clippy --locked --all-targets -- -D warnings`：通过。
- `cargo fmt --check`：通过。
- `cargo build --release --locked --bin ai-monitor --example check_sources`：通过。
- Release TUI 伪终端验证：没有可见 AGY／语言服务进程，44×42 窗格成功显示两个账户的 5H／周额度；20×10 缩放、32×24 滚动、手动刷新、退出及 termios 恢复通过。
- 实测 Gemini 周剩余：AGY 48.201433%，AGY2 67.2442%；两账户 5H 剩余均为 100%。这些仅是验证时的快照，程序不硬编码额度。

自动化回归覆盖令牌过期、401 后单次重试、服务端拒绝新令牌、续期凭据轮换、多周期续期、账户切换、客户端凭据更新、文件缺失／损坏、限流退避和双账户隔离。网络／格式失败保留原有本地服务备用路径；授权失效和限流不回退。

SuperGrok 与 OpenRouter 的既有凭据问题不在本次 AGY 优化范围内。
