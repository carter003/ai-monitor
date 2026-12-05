# 全局 Codex CLI 升级报告

本补丁基于 OpenAI Codex 的 `rust-v0.174.0`，提交 `2d42293d1d32079068f1e4ed8aa70fdbf146ec01`。0.173.0 的补丁不能原样应用：`prepare_fresh_session` 改为消费 `load_new_session_config` 的三元组并通过 `start_thread_with_environment` 启动线程，`start_fresh_session` 与退出路径的上下文也发生变化，已按新实现迁移。它适用于当前 Linux 用户在各目录启动的原生交互式 CLI。

- 手动执行 `/clear` 或 `/clear 名称` 时，TUI 将当前线程实际生效的模型和推理强度交给新线程。数据只来自触发命令的会话。`/new` 和批准计划时的“清空并执行”继续使用原有流程。Cloud 线程的启动设置由服务端决定。
- 用 `/plan` 或模式切换键进入 Plan 时保留当前模型。Plan 的推理强度继续按原有配置解析。在 Plan 中手动清空会继承清空时生效的强度。0.174.0 已删除这部分补丁：上游 `models-manager/src/collaboration_mode_presets.rs` 的内置 Plan 预设 `model: None`，`list_collaboration_modes` 只返回这些内置预设，因此 TUI 的 Plan 掩码不带模型，`apply_mask` 保留当前模型。补丁只保留回归用例 `entering_plan_keeps_selected_model_with_builtin_preset`（使用真实内置预设，不再人为改写目录），并同时运行上游用例 `mode_switch_surfaces_reasoning_change_notification_when_model_stays_same` 作为等价性证据。
- 在 Herdr 环境中运行时（`HERDR_ENV=1` 且 `HERDR_PANE_ID`/`HERDR_SOCKET_PATH` 非空），TUI 在会话启动、切换、模型变更及退出时以自身面板环境异步触发 `$CODEX_HOME/herdr-tps-hook`（并在连接共享 `app-server-daemon` 时同步触发 `$CODEX_HOME/herdr-agent-state.sh session`），解决共享 daemon 进程不携带各 TUI 面板环境变量导致侧栏 `$model`/`$tps` 与会话绑定缺失的问题。

`/clear` 和 Herdr 同步都需要编译。不编译的替代做法是在 Herdr 面板中用 `--no-daemon` 启动，让原生 `SessionStart`/`SessionEnd` hook 拿到面板环境；实测可行，但每个面板的 TUI 约 203 MiB，连接共享 daemon 时为 35–79 MiB，因此不采用。

## 如何升级

1. **更新官方 CLI。** 在终端运行 `codex update`。若用户已经更新，直接读取已安装的官方版本。旧补丁绑定旧版，官方升级后需为新版重新安装补丁。
2. **准备匹配的源码。** 从本仓库开始执行下面的命令。按官方二进制的实际版本选择 tag，并使用独立目录保留旧工作区。

```sh
integration="$(git rev-parse --show-toplevel)/integrations/codex-cli-local"
official="$HOME/.codex/packages/standalone/current/bin/codex"
version=$("$official" --version | awk '{print $NF}')
mkdir -p "$HOME/.local/src"
source_dir=$(mktemp -d "$HOME/.local/src/codex-cli-$version.XXXXXX")
git clone --depth 1 --branch "rust-v$version" https://github.com/openai/codex.git "$source_dir"
cd "$source_dir"
git rev-parse HEAD
git apply --check "$integration/local-fixes.patch"
```

3. **迁移、构建和测试。** 兼容性检查通过后，按下面的命令应用补丁。如果检查失败，按下方代码位置迁移到新实现，用回归用例验证，再从目标 tag 导出更新后的补丁。使用 `codex-rs/rust-toolchain.toml` 指定的工具链和上游 Linux 构建依赖。

- **锁文件。** 发布 tag 的 `Cargo.lock` 有时仍把 workspace 包记为 `0.0.0`，`--locked` 会报 “cannot update the lock file”。用 `cargo update --workspace` 只同步 workspace 包版本，再确认 diff 只有这些版本行，第三方依赖不变。
- **构建依赖。** 编译需要 OpenSSL、ALSA、libseccomp 的开发头文件和 libclang，以及 cmake/ninja。没有 sudo 时，用 `apt-get download` 取得 `libssl-dev`、`libasound2-dev`、`libseccomp-dev`、`libclang1-19`，以 `dpkg -x` 解包到用户目录，再通过 `PKG_CONFIG_PATH`、`CPATH`、`LIBRARY_PATH`、`LIBCLANG_PATH` 指向它；cmake/ninja 装在 venv 里加入 `PATH`。本机现成的一套在 `~/.local/src/codex-cli-0.172.0.KCHTdJ/build-deps/environment`，同时设置了本地 release 配置（`LTO=false`、`opt-level=2`、`codegen-units=32`、`debug=0`）。构建和测试必须在同一套环境变量下运行，否则缓存失效、从头重编。
- **一次编译。** 不要先 `cargo build` 再 `cargo test -p codex-tui`：两条命令的 feature 解析不同（`clap`、`zeroize`、`similar`、`predicates`），测试会把 `codex-core`、`codex-app-server`、`codex-tui` 等全部 workspace crate 再编一遍。下面第一条命令一次产出正常构建模式的 `target/release/codex` 和测试二进制；`--test update` 只是为了让 cargo 同时构建 `codex` bin。第二条命令选择相同的包，不再编译，一次运行三个回归过滤器。
- **耗时。** 0.173.0 在本机（12 线程、19 GiB 内存）上合并编译用了 29 分 38 秒，最长的单元是测试模式的 `codex-tui`（约 17 分钟）；随后的测试运行 8 秒，没有重编。编译要作为不设超时的后台任务运行，中途被终止会作废正在编译的重量级 crate。

```sh
git apply "$integration/local-fixes.patch"
cd codex-rs
cargo update --workspace
git diff --stat Cargo.lock
cargo test --release --locked -p codex-cli -p codex-tui --lib --test update --no-run
RUST_MIN_STACK=33554432 cargo test --release --locked -p codex-cli -p codex-tui --lib -- \
  app::herdr_tps::tests \
  replacement_uses_server_defaults_and_preserves_explicit_launch_settings \
  entering_plan_keeps_selected_model_with_builtin_preset \
  mode_switch_surfaces_reasoning_change_notification_when_model_stays_same
```

发布用的 `codex` 与测试共用一套 feature：和单独 `cargo build -p codex-cli` 相比，只有 `predicates`、`similar` 多启用了几项 feature，二进制 SHA-256 因此不同。验收记录以实际安装的二进制为准。

4. **安装并验收全局入口。** 确认 `codex_tui` 的测试输出里 `app::herdr_tps::tests` 的 3 项、`replacement_uses_server_defaults_and_preserves_explicit_launch_settings`、`entering_plan_keeps_selected_model_with_builtin_preset` 和上游的 `mode_switch_surfaces_reasoning_change_notification_when_model_stays_same` 共 6 项都实际运行并通过（`codex_cli` 运行 0 项属正常），再在同一目录执行以下命令。然后从全局入口新开两个会话，按文末的双会话场景核对清空后首个用户请求及 Plan 切换，记录新 tag、提交、补丁和二进制 SHA-256。

```sh
package=$("$integration/install.sh" target/release/codex)
test "$(readlink -f "$(command -v codex)")" = "$package/launch"
test "$package/upstream" -ef "$official"
sha256sum "$integration/local-fixes.patch" "$package/bin/codex"
```

## 实现和代码位置

| 位置 | 维护内容 |
| --- | --- |
| [local-fixes.patch](local-fixes.patch) | 仓库中可迁移的 Rust 源码和回归用例。以下源码路径相对于上游 `codex-rs/tui/src/`。 |
| `app/session_lifecycle.rs` | `start_fresh_session` 识别手动清空；`prepare_fresh_session` 在创建线程前，把当前会话的模型和有效推理强度写入 `StartupLaunchChoices`（0.174 起 `thread/start` 的 `model` 与 `config.model_reasoning_effort` 来自 launch choices，只改 `Config` 不再生效）并同步到 `Config`。 |
| `app.rs`、`app/herdr_tps.rs`、`app/startup.rs` | Herdr 面板下由 TUI 进程直接触发 `$CODEX_HOME/herdr-tps-hook`（启动/切换/模型变更/退出）及非内嵌模式下的 `$CODEX_HOME/herdr-agent-state.sh session`。 |
| `app/tests/new_session_tests.rs`、`chatwidget/tests/plan_mode.rs`、`app/herdr_tps.rs` | 分别验证 `thread/start` 实际参数（含 `/clear` 保留模型与推理强度）、内置 Plan 预设下模型保留及 Herdr 同步快照/去重行为。 |
| [install.sh](install.sh)、[launch](launch) | 安装器校验版本和产物哈希并切换全局入口；启动器按官方基线选择可执行文件，并把 `codex update` 交给官方程序。 |

## 全局入口与回滚

安装器为当前用户的 standalone 安装保留一份版本匹配的资源和辅助程序，通过原子重命名切换 `~/.local/bin/codex`。在匹配的官方版本上，新启动的 CLI 使用补丁。执行 `codex update` 时入口转交官方安装器。若官方 `current` 已切到新版本，入口会使用新官方版本，待补丁迁移后重新安装。现有进程在下次启动时使用新入口。

查看当前入口、补丁包位置及官方基线可以执行以下命令。

```sh
command -v codex
readlink -f ~/.local/bin/codex
readlink -f ~/.codex/packages/standalone/current/bin/codex
```

以下命令可恢复本用户原有的官方动态入口。

```sh
ln -sfnT "$HOME/.codex/packages/standalone/current/bin/codex" "$HOME/.local/bin/codex"
```

## 0.174.0 本机验收

2026-12-05 `codex update` 将官方基线从 0.173.0 升到 0.174.0（`~/.codex/packages/standalone/current` → `0.174.0-x86_64-unknown-linux-musl`）。补丁迁移到 `rust-v0.174.0`（`2d42293d1d32079068f1e4ed8aa70fdbf146ec01`）后重新导出，一次编译并通过 6 项回归（`codex_tui` 运行 6 项，`codex_cli` 0 项），用 `install.sh` 安装。

迁移要点：

- `prepare_fresh_session` 现在拿 `load_new_session_config` 的 `(Config, LocalSettings, StartupLaunchChoices)`，并通过 `start_thread_with_environment` 启动线程；`thread/start` 的 `model` 与 `config.model_reasoning_effort` 来自 `LaunchOverrides::for_launch(choices)`。只改 `Config` 的旧写法在 0.174 不再生效（回归用例的 `clear` 分支会得到 `null`），因此补丁同时写 `choices.model`/`choices.effort` 与 `Config`。
- Plan 保留模型的实现已删除，只保留使用真实内置预设的回归用例，见上文。

实机验收用隔离 `CODEX_HOME` + 本机 mock Responses 服务（记录每个回合的 `model` 与 `reasoning.effort`），在 PTY 中驱动真实 TUI。`/model` 会把选择写回 `config.toml`，所以模型切换不能区分补丁与官方；判别项是 Plan 的有效推理强度（内置 Plan 预设 `medium`，配置为 `low`）。

| 步骤 | 官方 0.174.0 | 补丁版 0.174.0 |
| --- | --- | --- |
| 默认模式回合 | mock-model-a / low | mock-model-a / low |
| Shift+Tab 进入 Plan 后回合 | mock-model-a / medium | mock-model-a / medium |
| 在 Plan 中 `/clear` 后首个请求 | mock-model-a / low | mock-model-a / medium |
| 继续 `/clear fresh`（仍在 Plan） | mock-model-a / low | mock-model-a / medium |

补丁版在 Plan 中手动清空后继承清空时生效的强度，官方回到配置值，确认 `/clear` 补丁仍然需要。模型保留由回归用例在 `thread/start` 参数上断言（`clear` 分支期望 `current-thread-model` / `medium`）。

Herdr 同步用带 `HERDR_ENV=1`、`HERDR_PANE_ID`、`HERDR_SOCKET_PATH` 的隔离环境验证，两种模式都触发：

- 内嵌模式（`--no-daemon`）：`herdr-tps-hook start` 与退出时的 `herdr-tps-hook end` 各一次，payload 带 `session_id`、`transcript_path`、`model`。
- 连接已安装的 managed `app-server-daemon`：`herdr-tps-hook start` 与 `herdr-agent-state.sh session` 都以面板环境（`pane-42`）触发。

已知限制（0.173.0 及更早同样存在，不是本次引入）：在**全新** `CODEX_HOME`（没有已安装的 managed daemon 包）下，补丁版 GNU 二进制无法自行安装 managed daemon 包——`app-server-daemon/src/prepare_install.rs` 要求 `codex-package.json` 的 `target` 与运行可执行文件的平台一致，而安装包沿用官方 musl 清单，报 “the CLI package does not match this platform or executable”。已有 managed daemon（如本机 `~/.codex/packages/app-server-daemon/current`）时正常，否则用 `--no-daemon`。

0.173.0 记录的已知问题仍未修复：`/clear` 之后 `herdr-agent-state.sh` 的输入没有 `source` 字段，Herdr 的 `agent_session` 不会换绑到新会话。

补丁 SHA-256 为 `82fbbd7e681a4eaee384c31f32cd0004af484653f7e50a0fbf8dc8f098e5d23b`。本机 Linux GNU 可执行文件 SHA-256 为 `2738d738f75357021d9b68beb195f7a2d7afc910fdd945d6d4eebea1f0214268`，安装在 `~/.codex/packages/standalone/releases/.local-patches/0.174.0-x86_64-unknown-linux-musl-2738d738…/`。

## 0.173.0 本机验收

2026-12-03 `codex update` 将官方基线升到 0.173.0，补丁在 `rust-v0.173.0` 上原样应用，按第 3 步一次编译并通过 5 项回归测试，用 `install.sh` 安装。

双会话场景沿用 0.172.0 的脚本：从全局入口启动两个隔离终端，请求发往本机模拟服务。以下 4 组的实际请求完全一致：内嵌服务端、通过 Unix 套接字连接官方 0.173.0 app-server，各自用 `/plan` 和 Shift+Tab 进入 Plan。

| 步骤 | 请求 |
| --- | --- |
| A 启动 | Astra/low |
| B 回合 | Astra/low |
| A 执行 `/model` 切到 Sol/medium 后执行 `/clear`，首个用户请求 | Sol/medium |
| A 进入 Plan | Sol/high |
| A 在 Plan 中执行 `/clear fresh` | Sol/high |
| B 继续 | Astra/low |

表中省略了 A 在 `/clear` 前的一轮 Sol/low。对照组为官方 0.173.0，`/clear` 后回到 Astra/low，确认 `/clear` 补丁仍然需要。

Plan 补丁另用官方 0.172.0、官方 0.173.0（内嵌和共享 server 两种方式）及补丁版 0.173.0 跑同一序列：`/model` 切到 Sol/medium，`/plan`，Shift+Tab 回 Default，再进 Plan，在 Plan 中 `/model` 切到 Astra/low，回 Default，再 `/plan`。各版本的请求逐项相同。

Herdr 同步在真实 Herdr 面板中验证。两个补丁版 TUI 连接同一个不带 Herdr 环境变量的官方 app-server，结果如下：

- 两个面板在首轮之前就分别上报了各自的 `agent_session` 和 `$model`。
- `/model` 后侧栏立即更新模型，另一个面板不受影响。
- 全程只有一个共享 `codex-herdr-sidecar.js`。
- 一个面板退出只清除该面板。

已知问题：`/clear` 之后，`herdr-tps` 的面板状态已切到新会话，但 Herdr 的 `agent_session` 仍停在旧会话。原因是 `app/herdr_tps.rs` 发给 `herdr-agent-state.sh` 的输入里没有 `source` 字段，脚本因此不带 `session_start_source` 上报，Herdr 不会覆盖已有绑定。手工补报 `session_start_source=clear` 后即可换绑。0.172.0 补丁版存在同样问题，不是本次升级引入的；修复需要改补丁并重新编译。

补丁 SHA-256 为 `786595c435c92a97a1962b9e653a3daa7b418f967bbabea286d49d7814b85143`。本机 Linux GNU 可执行文件 SHA-256 为 `7bacbb7b925163a3d6dabdd33fb4831fe3cc185ca3a4c0bc95e82de52dab4e29`，安装在 `~/.codex/packages/standalone/releases/.local-patches/0.173.0-x86_64-unknown-linux-musl-7bacbb7b…/`。

（0.172.0 的二进制 SHA-256 为 `d2004c5e8703aa9782a15949c841fafa2dab723e4cef78aa439f0882fed38b8d`，`/clear` + Plan 初版补丁为 `6a7e8b3b9f7157004968b987f0a935bab87946686eb79ef0433cc59570af2422`。旧补丁包仍保留在 `.local-patches/` 下。）

本机测试进程使用 `RUST_MIN_STACK=33554432`。
