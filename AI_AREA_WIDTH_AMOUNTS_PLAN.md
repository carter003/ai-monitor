# 左栏再窄 4 列、右侧金额回到 Token 行下方

## Context

用户截图里的看板：左栏两张系统资源面板占 48 列，右栏「本地消耗 · Token」顶部只显示
`当日 475.3M 本周 8.5B …`，金额不见了。要求：左栏宽度减 4 列，这 4 列全部给右侧 AI 区域；
恢复 Token 区第一行各区间的金额，且金额要显示在对应 token 的**下一行**（`cb7bfcd` 之前
`summary.rs` 的卡片就是「标签 / token / 金额」三行结构，金额在 token 下方；该重构改成单行、
窄到放不下就把金额整列丢掉，`c4ad485` 只是放宽单行金额的阈值，所以当前 120 列终端仍看不到金额）。

终态：120 列终端左栏 44 列、右栏 76 列；右栏顶部第一行为五个区间的标签+token，第二行为
同列对齐的五个金额；更窄的终端也保留金额（按组换行，不溢出）。

## Approach

### 1. 左栏宽度减 4 列（`crates/ai-monitor/src/ui.rs`）

- 只改 `sidebar_width`（当前 388–390 行），保留原有 2/5、28..48、不超过一半的约束，在约束之后减 4：
  ```rust
  fn sidebar_width(width: u16) -> u16 {
      (width * 2 / 5).clamp(28, 48).min(width / 2).saturating_sub(4)
  }
  ```
- 不新增宽度常量、不动 `draw()` 的 `Layout::horizontal([Length(sidebar_width), Min(0)])`
  （106–110 行）：右栏是 `Constraint::Min(0)`，左栏少 4 列后右栏自动多 4 列，所有下游
  （`right_rects`、`bottom_rects`、网络/额度并排阈值）继续按现有宽度自适应，不要另写第二处宽度公式。
- 典型值（供测试断言）：80→28、100→36、115→42、120→44、140→44、160→44。
- 不加新下限：`saturating_sub(4)` 在 26 列终端得到 9 列左栏，与「一律少 4 列」一致；
  极窄面板的内容裁剪由现有 `resources`/`network`/`quota` 逻辑负责。

### 2. Token 摘要改成「token 行 + 金额行」（`crates/ai-monitor/src/ui/token/summary.rs`）

- 文件头注释改为说明两行结构：token 在上、金额在正下方同列，窄窗格按组换行、任何行不溢出。
- `SummaryItem { label, tokens, cost }` 和 `items()`（21–57 行）**不动**：五个金额已经从
  `day_total/week_total/month_total/all_total.cost` 与 `all_total.cost / running_days` 算好，
  格式化继续用 `super::money()` 和原来的 `format!("${average_cost}")`，不新增数据源、不改 `model.rs`。
- `Separator`、`RULE`、`WIDE`、`NARROW`（59–78 行）保留；删除 `item_spans`、`item_width`、
  `row` 和现有 `lines()`（80–198 行）——单行「先塞金额、塞不下就丢金额」的逻辑整体删除。
- 新增固定列宽布局，保证上下两行每个区间的数值起点相同：
  ```rust
  fn cell_width(item: &SummaryItem) -> usize {
      columns(&item.label) + 1 + columns(&item.tokens).max(columns(&item.cost))
  }

  fn metrics_row(
      items: &[SummaryItem],
      widths: &[usize],
      money_row: bool,
      separator: Separator,
      width: usize,
  ) -> Line<'static> {
      let mut spans = Vec::new();
      for (index, item) in items.iter().enumerate() {
          let cell = widths[index];
          let raw_label = if money_row {
              " ".repeat(columns(&item.label))
          } else {
              item.label.clone()
          };
          let label = truncate(&raw_label, cell.saturating_sub(1));
          let raw_value = if money_row { item.cost.clone() } else { item.tokens.clone() };
          let value = truncate(&raw_value, cell.saturating_sub(columns(&label) + 1));
          let color = if money_row { CYAN } else { INK };
          spans.push(Span::styled(label, Style::default().fg(MUTED)));
          spans.push(Span::raw(" "));
          spans.push(Span::styled(
              value,
              Style::default().fg(color).add_modifier(Modifier::BOLD),
          ));
          let pad = cell.saturating_sub(columns(&label) + 1 + columns(&value));
          if pad > 0 {
              spans.push(Span::raw(" ".repeat(pad)));
          }
          if index + 1 < items.len() {
              spans.push(if separator.muted {
                  Span::styled(separator.text, Style::default().fg(MUTED))
              } else {
                  Span::raw(separator.text)
              });
          }
      }
      let used: usize = widths.iter().sum::<usize>()
          + columns(separator.text) * items.len().saturating_sub(1);
      if let Some(rest) = width.checked_sub(used) {
          if rest > 0 {
              spans.push(Span::raw(" ".repeat(rest)));
          }
      }
      Line::from(spans)
  }

  fn push_group(
      items: &[SummaryItem],
      widths: &[usize],
      width: usize,
      result: &mut Vec<Line<'static>>,
  ) {
      result.push(metrics_row(items, widths, false, NARROW, width));
      result.push(metrics_row(items, widths, true, NARROW, width));
  }
  ```
  样式沿用旧值：标签 `MUTED`、token `INK`+BOLD、金额 `CYAN`+BOLD、`RULE` 分隔符 `MUTED`。
  `money_row=true` 时标签位置填与标签等宽的空白，因此金额从与 token 相同的列开始；
  `truncate` 保证单格超宽时整格内容被裁掉而不把行顶出边框。
- `pub(super) fn lines(usage: &UsageStats, width: usize) -> Vec<Line<'static>>` 新实现：
  ```rust
  if width == 0 { return vec![]; }
  let totals = items(usage);
  for separator in [RULE, WIDE, NARROW] {
      let widths: Vec<usize> = totals.iter().map(cell_width).collect();
      let used = widths.iter().sum::<usize>()
          + columns(separator.text) * (totals.len() - 1);
      if used <= width {
          return vec![
              metrics_row(&totals, &widths, false, separator, width),
              metrics_row(&totals, &widths, true, separator, width),
          ];
      }
  }
  let sep_width = columns(NARROW.text);
  let mut result = Vec::new();
  let mut group: Vec<SummaryItem> = Vec::new();
  let mut widths: Vec<usize> = Vec::new();
  let mut used = 0usize;
  for item in totals {
      let cell = cell_width(&item).min(width);
      if !group.is_empty() && used + sep_width + cell > width {
          push_group(&group, &widths, width, &mut result);
          group.clear();
          widths.clear();
          used = 0;
      }
      used += cell + usize::from(!group.is_empty()) * sep_width;
      group.push(item);
      widths.push(cell);
  }
  if !group.is_empty() {
      push_group(&group, &widths, width, &mut result);
  }
  result
  ```
  语义：优先用 ` │ `、双空格、单空格让五个区间排在同一对行上；放不下时用单空格把整组
  「token 行 + 金额行」按原顺序换行；单格比窗格还宽时裁到窗格宽；`width=0` 仍返回空。
- `crates/ai-monitor/src/ui/token.rs` **不改**：`lines()` 用 `summary::lines(usage, width).len()`
  计算行预算，摘要由 1 行变 2 行后模型表自动少一行；`money()` 保留，仍供 `summary.rs` 与
  `model_table.rs` 使用。

### 3. 测试更新（`crates/ai-monitor/src/ui/token/summary/tests.rs`）

fixture（`usage()`，5–26 行）不变：当日 `$146.3`、其余三个总量 `$548.8`、平均 `$137`，
token 为 `1.0B` / `4.2B` / `1.1B`。

- `a_wide_pane_keeps_all_five_periods_and_their_money_on_one_line` 改名为
  `a_wide_pane_puts_money_below_the_periods_in_the_same_columns`：
  `rows.len() == 2`；`rows[0]` 中五个标签各 1 次、无 `╭`、无「历史累计」；
  `rows[1]` 以 `$146.3` 开头且不含标签；用现有 `positions()` 断言
  `positions(rows[0], "1.0B")[0] == positions(rows[1], "$146.3")[0]`、
  `positions(rows[0], "4.2B")[0] == positions(rows[1], "$548.8")[0]`，并断言
  `rows[1]` 中 `$548.8` 出现 3 次。
- `a_pane_too_narrow_for_money_drops_only_the_money` 改名为
  `a_narrow_pane_still_prints_money_under_each_period`：宽度 80 下 `rows.len() == 2`，
  第 0 行五个标签仍各 1 次且含 `1.0B`/`4.2B`，第 1 行含 `$146.3`/`$548.8` 且不含标签。
- `money_survives_when_only_single_space_separators_fit` 改名为
  `money_survives_down_to_a_single_space_separator`：对 `width in 50..=88`，
  `rows.len() == 2`、两行 `row.width() == width`、金额行 `$` 计数为 5，且在 120 列断言
  `$146.3`、`$548.8`×3、`$137`。删掉旧的「84 列丢金额」断言。
- `average_is_derived_from_cumulative_total_and_running_days`、`zero_running_days_does_not_divide_by_zero`
  和 `every_supported_width_stays_inside_the_terminal`（0..=240）逻辑不变，继续覆盖新两行输出。
- `label_token_and_money_styles_remain_intact`：把后端改成 `TestBackend::new(120, rows.len() as u16)`，
  标签与 token 的 `positions` 仍取 `rows[0]`，金额的 `positions(&rows[1].to_string(), "$146.3")[0]`
  取 y=1；`MUTED`/`INK`/`CYAN` 与 BOLD 断言不变。

### 4. 测试更新（`crates/ai-monitor/src/ui/token/tests.rs`）

- `summaries_are_peers_above_a_full_width_model_table`：`rendered[0]` 的五个标签断言不变；
  增加 `rendered[1].to_string().contains("$318.6")` 且该行不含「当日」，`text` 中
  `126.3B`/`$318.6` 断言不变（金额换了行，但仍然可见）。
- `an_empty_month_uses_only_space_left_after_recent_models` 与
  `an_empty_recent_period_uses_only_space_left_after_monthly_models`：已用
  `summary::lines(&usage, 120).len()` 推导 `summary_height`，两行摘要后边界仍为 `available >= 7`，
  **不改断言**。`summaries_adapt_to_width_without_overflow`、`model_table_keeps_total_and_cost_on_narrow_views`
  也不改，它们会验证新两行在 1..=220 宽度下不溢出。

### 5. 测试更新与新增（`crates/ai-monitor/src/ui/tests.rs`）

- `the_total_survives_a_short_pane_without_a_double_frame`：删除「80 列放不下金额」的旧注释与
  隐含预期；80×13 与 140×13 都断言全文包含 `$1.25`（当日金额）和 `$318.6`（累计金额），
  其余断言不变。80 列下左栏 28、右栏内宽 50，两行摘要刚好放得下；13 行时 token 面板内高 2，
  正好是这两行。
- `the_layout_splits_system_left_and_ai_right`：把注释改为「五个区间同一行、金额在下一行」；
  原有「当日出现 1 次」断言保留，另加断言：找到含 `$1.25` 的行且该行不含「当日」。
- 新增端到端测试 `the_left_column_loses_four_columns_to_the_ai_side`：
  - 对 `[(80,28),(100,36),(115,42),(120,44),(140,44),(160,44)]` 断言 `sidebar_width(width)`。
  - 用 `TestBackend::new(120, 40)` 调 `super::draw(frame, &SystemStats::default(), &[],
    &sample_usage(), &NetworkState::new(false, Duration::from_secs(10)), &remote_fixture(),
    &mut view, 100)`；断言 `buffer[(43, 0)].symbol() == "╭"`（左栏最后一列）、
    `buffer[(44, 0)].symbol() == "╭"`（右侧面板从 44 列开始），且 `buffer_text` 含 `$1.25`。
- `the_lower_region_stays_fixed_when_the_quota_list_scrolls`、`remote_space_is_reserved_only_after_all_local_metric_rows_fit`、
  `both_trend_graphs_share_one_height_and_a_fixed_scale` 都用 `sidebar_width(...)` 推导几何，
  函数改了它们会跟着移动——**不要手改这些测试里的宽度数字**。其余固定宽度渲染测试
  （80/100/115/120/140/160/220）只断言内容存在，不改。

## Critical files & anchors

- `crates/ai-monitor/src/ui.rs:388-390` — `sidebar_width()`，唯一决定左右分栏宽度的函数；
  `draw()` 106–110 行的 `Constraint::Min(0)` 自动把少掉的 4 列交给右栏。
- `crates/ai-monitor/src/ui/token/summary.rs:80-198` — `item_spans`/`item_width`/`row`/`lines`，
  单行金额与「丢金额」逻辑所在，整段替换；`items()` 与 `Separator` 常量保留。
- `crates/ai-monitor/src/ui/token/summary/tests.rs:42-138` — 金额可见性、阈值、样式的全部断言。
- `crates/ai-monitor/src/ui/tests.rs:322-331, 607-648` — 80/115 列下的金额与摘要行断言；
  新增的左栏变窄测试也放这里。
- `cb7bfcd`（0.8.0 重构）之前的 `summary.rs::card()`/`metric()` 是「标签 / token / 金额」的历史依据；
  不要复活 `daily_money.rs` 或 bordered 卡片样式，本次只改顶部这一行摘要。

## Verification

在仓库根目录 `/home/carter003/project/ai-monitor` 执行（工作树已有用户未提交的 CPU 趋势改动，全部保留）：

1. `cargo test --locked -p ai-monitor ui::token::summary` — 新两行布局：120/80/50..88 宽度下
   金额都在 token 正下方、列起点一致、样式正确，0..=240 无溢出。
2. `cargo test --locked -p ai-monitor ui::token` — 含第 1 项及 `token/tests.rs`；
   `summaries_are_peers_above_a_full_width_model_table` 必须在 `rendered[1]` 看到 `$318.6`，
   两张模型表的 `IN(缓存)`/`THINK` 各出现 2 次。
3. `cargo test --locked -p ai-monitor ui::tests` — 含新增的
   `the_left_column_loses_four_columns_to_the_ai_side`（120 列下 43/44 列分界）、
   `the_layout_splits_system_left_and_ai_right`（115 列下金额在下一行）、以及所有小窗格渲染测试。
4. `cargo test --locked -p ai-monitor ui::resources` — 左栏变窄后 `core_columns`/`chrome_rows`
   的降级与等高趋势图仍正常（复用用户未提交的 CPU 趋势改动，不要覆盖）。
5. `cargo clippy --locked -p ai-monitor --all-targets -- -D warnings`。
6. 目视：`cargo test --locked -p ai-monitor layout_preview_fixtures -- --nocapture`，在 120×40
   的 `RATATUI BUFFER` 中确认左栏 0..43、右栏从 44 开始，且「本地消耗 · Token」标题下第一行是
   `当日/本周/…`+token、第二行是同列对齐的 `$…` 金额。

## Assumptions & contingencies

- 「下方增加金额」按 `cb7bfcd` 之前的卡片语义实现：五个区间**都**恢复金额，金额在各自 token
  的下一行；不做「只显示当日/本周金额」的裁剪，也不再在行内塞金额。
- 宽度变化按「一律比原公式少 4 列」实现（`saturating_sub(4)`），不是只改 48 列上限；
  如果用户实机的分栏宽度不是 48，`propose` 后仍按统一减 4 执行，不再询问。
- 金额行固定占 1 行；极窄窗格会按组换行（每组两行），宽度不足以显示 `$` 时该格金额被裁掉，
  这是对不溢出约束的让步，不需要额外降级逻辑。
- README / VERIFICATION 中的历史宽度描述不改：它们是旧版本记录，当前代码是唯一事实来源。
