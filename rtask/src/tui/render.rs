use crate::cli::{cols, pad_cols, progress_bar, truncate_cols, wrap_cols};
use crate::model::{SourceState, TaskRecord, TaskStatus, priority_label};
use crate::tui::layout::compute_layout;
use crate::tui::state::{ActiveView, AppState, DisplayRow, FocusPane, InputMode};
use crate::tui::theme::{
    AMBER, BLUE, CYAN, GREEN, INK, MUTED, PURPLE, RED, SECTION_BG, SEL_BG, TRACK, priority_color,
    scope_color, status_color,
};
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation,
        ScrollbarState, Wrap,
    },
};

pub fn draw(frame: &mut Frame, state: &mut AppState) {
    let area = frame.area();
    if area.width < 32 || area.height < 12 {
        frame.render_widget(
            Paragraph::new("rtask\n请拉宽或拉高 Zellij 窗格\nq 退出")
                .style(Style::default().fg(CYAN))
                .alignment(Alignment::Center),
            area,
        );
        return;
    }

    let layout = compute_layout(
        area,
        state.view,
        state.roadmap_collapsed,
        state.detail_collapsed,
    );
    state.last_layout = layout.clone();

    draw_header(frame, layout.header, state);

    if state.view == ActiveView::Today {
        if let Some(top) = layout.today {
            draw_today_tasks_full(frame, top, state);
        }
        draw_today_git_full(frame, layout.main, state);
    } else {
        if let Some(today_rect) = layout.today {
            draw_today_pulse(frame, today_rect, state);
        }
        if let Some(rm_rect) = layout.roadmap {
            draw_roadmaps(frame, rm_rect, state);
        }
        draw_tasks(frame, layout.main, state);
        if let Some(detail_rect) = layout.detail {
            draw_detail(frame, detail_rect, state);
        }
    }

    draw_footer(frame, layout.footer, state);

    if state.input_mode == InputMode::StatusPicker {
        draw_status_picker_popup(frame, area, state);
    }
}

fn panel(frame: &mut Frame, area: Rect, title: String, focused: bool) -> Rect {
    let border_color = if focused { CYAN } else { TRACK };
    let title_color = if focused { CYAN } else { MUTED };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .title_style(Style::default().fg(title_color).add_modifier(Modifier::BOLD))
        .border_style(Style::default().fg(border_color));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

fn draw_header(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let c = &state.counts;
    let w = area.width as usize;

    // Row 0: Brand + global KPI counts
    let line0 = Line::from(vec![
        Span::styled(
            " rtask ",
            Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
        ),
        Span::styled("· ", Style::default().fg(MUTED)),
        Span::styled(
            if w >= 88 { "全局 " } else { "" },
            Style::default().fg(MUTED),
        ),
        Span::styled(format!("CORE:{} ", c.core_active), Style::default().fg(BLUE)),
        Span::styled(format!("SOFI:{} ", c.sofi_active), Style::default().fg(CYAN)),
        Span::styled(format!("PML:{} ", c.pml_active), Style::default().fg(PURPLE)),
        Span::styled("│ ", Style::default().fg(TRACK)),
        Span::styled(format!("进行:{} ", c.doing), Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled(format!("★焦点:{} ", c.pinned), Style::default().fg(AMBER)),
        Span::styled(format!("待发:{} ", c.ready_release), Style::default().fg(AMBER)),
        Span::styled(format!("待验:{} ", c.verifying), Style::default().fg(BLUE)),
        Span::styled(
            format!("阻塞:{} ", c.blocked),
            Style::default().fg(if c.blocked > 0 { RED } else { MUTED }),
        ),
        Span::styled(format!("Inbox:{}", c.inbox), Style::default().fg(MUTED)),
    ]);

    // Row 1: View tabs + active filter pills (record x positions for mouse click)
    state.tab_hits.clear();
    let mut tab_spans: Vec<Span<'static>> = vec![Span::raw(" ")];
    let mut cursor_x = area.x + 1;

    for v in ActiveView::ALL {
        // 待发/验收页的人数是「待发+待验+阻塞」，和顶栏「待验」不是同一个数。
        // 不在指挥台页签上再挂一个无口径的 (10)，避免和本屏队列抢读。
        let extra = match v {
            ActiveView::Inbox if c.inbox > 0 => format!("({})", c.inbox),
            _ => String::new(),
        };
        let label = format!("[{}]{}{}", v.key_num(), v.label(), extra);
        let width = cols(&label) as u16;
        let is_active = state.view == v;
        let style = if is_active {
            Style::default()
                .fg(CYAN)
                .bg(SEL_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(MUTED)
        };
        tab_spans.push(Span::styled(label, style));
        tab_spans.push(Span::raw(" "));
        state
            .tab_hits
            .push((cursor_x, cursor_x.saturating_add(width), v));
        cursor_x = cursor_x.saturating_add(width + 1);
    }

    // Append filter badges on the right if room permits
    let mut filter_parts = Vec::new();
    if let Some(sc) = state.scope_filter {
        filter_parts.push(format!("域:{}", sc.badge().trim()));
    }
    if let Some(hz) = state.horizon_filter {
        filter_parts.push(format!("期:{}", hz.label_zh()));
    }
    if let Some(ref rmf) = state.roadmap_filter {
        let label = if rmf == "__UNASSIGNED__" {
            "独立任务"
        } else {
            rmf.as_str()
        };
        filter_parts.push(format!("RM:{label}"));
    }
    if !state.search_query.is_empty() {
        filter_parts.push(format!("/{}", state.search_query));
    }
    if !filter_parts.is_empty() && (cursor_x as usize) + 8 < w {
        tab_spans.push(Span::styled("│ ", Style::default().fg(TRACK)));
        tab_spans.push(Span::styled(
            filter_parts.join(" "),
            Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
        ));
    }

    frame.render_widget(Paragraph::new(vec![line0, Line::from(tab_spans)]), area);
}

fn draw_today_pulse(frame: &mut Frame, area: Rect, state: &AppState) {
    let title = format!(" 今日结案 · 非队列 · {} ", state.today_tasks.date);
    let inner = panel(frame, area, title, false);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let w = inner.width as usize;
    let done_n = state.today_tasks.completed_tasks.len();
    let touched_n = state.today_tasks.touched_task_count;
    let git_part = if let Some(err) = &state.today_git.error {
        truncate_cols(err, 24)
    } else {
        format!("Git {}提交", state.today_git.commit_count)
    };
    let summary = format!(" 当日结案 {done_n} · 推进 {touched_n} · {git_part} · [5]完整战报");
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                truncate_cols(&summary, w),
                Style::default().fg(if done_n > 0 { GREEN } else { MUTED }),
            ),
        ])),
        inner,
    );
}

fn draw_roadmaps(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let focused = state.focus == FocusPane::Roadmap;
    let title = format!(
        " ROADMAP 整体大方向 ({}) · Tab切区 Enter按方向过滤 z折叠 ",
        state.roadmaps.len()
    );
    let inner = panel(frame, area, title, focused);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if state.roadmaps.is_empty() && state.counts.unassigned_active == 0 {
        frame.render_widget(
            Paragraph::new(Line::styled(
                " 暂无 Roadmap。用 CLI 创建：rtask roadmap add RM-ARCH \"去公司化装配\" --scope core --horizon long",
                Style::default().fg(MUTED),
            )),
            inner,
        );
        return;
    }

    let h = inner.height as usize;
    if state.roadmap_idx < state.roadmap_scroll {
        state.roadmap_scroll = state.roadmap_idx;
    } else if state.roadmap_idx >= state.roadmap_scroll + h {
        state.roadmap_scroll = state.roadmap_idx + 1 - h;
    }

    let w = inner.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let total_rows = state.roadmap_row_count();

    for row_i in state.roadmap_scroll..(state.roadmap_scroll + h).min(total_rows) {
        let is_selected = focused && row_i == state.roadmap_idx;
        let bg_style = if is_selected {
            Style::default().bg(SEL_BG)
        } else {
            Style::default()
        };

        if row_i < state.roadmaps.len() {
            let r = &state.roadmaps[row_i];
            let is_filtered = state
                .roadmap_filter
                .as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case(&r.roadmap.code));
            let marker = if is_filtered {
                "●"
            } else if is_selected {
                "▸"
            } else {
                " "
            };
            let bar = progress_bar(r.progress_ratio(), 10);
            let ratio_s = format!("{:>2}/{:<2}", r.done_tasks, r.total_tasks);
            let mut alerts = String::new();
            if r.ready_release_tasks > 0 {
                alerts.push_str(&format!(" 待发:{}", r.ready_release_tasks));
            }
            if r.blocked_tasks > 0 {
                alerts.push_str(&format!(" 阻:{}", r.blocked_tasks));
            }
            if r.doing_tasks > 0 {
                alerts.push_str(&format!(" 进行:{}", r.doing_tasks));
            }

            let fixed_w = 2 + 10 + 11 + 13 + 6 + cols(&alerts) + 2;
            let title_w = w.saturating_sub(fixed_w).max(12);

            let line = Line::from(vec![
                Span::styled(
                    format!("{marker} "),
                    bg_style.fg(if is_filtered { AMBER } else { CYAN }).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    pad_cols(&r.roadmap.code, 10),
                    bg_style.fg(CYAN).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("[{}|{}] ", r.roadmap.horizon.label_zh(), r.roadmap.scope.badge()),
                    bg_style.fg(MUTED),
                ),
                Span::styled(
                    pad_cols(&truncate_cols(&r.roadmap.title, title_w), title_w),
                    bg_style.fg(INK).add_modifier(if is_selected { Modifier::BOLD } else { Modifier::empty() }),
                ),
                Span::styled(" [", bg_style.fg(TRACK)),
                Span::styled(
                    bar,
                    bg_style.fg(if r.blocked_tasks > 0 {
                        AMBER
                    } else if r.progress_ratio() >= 0.8 {
                        GREEN
                    } else {
                        CYAN
                    }),
                ),
                Span::styled("] ", bg_style.fg(TRACK)),
                Span::styled(ratio_s, bg_style.fg(INK)),
                Span::styled(
                    alerts,
                    bg_style.fg(if r.blocked_tasks > 0 { RED } else { AMBER }),
                ),
            ]);
            lines.push(line);
        } else {
            // Virtual unassigned row
            let is_filtered = state.roadmap_filter.as_deref() == Some("__UNASSIGNED__");
            let marker = if is_filtered {
                "●"
            } else if is_selected {
                "▸"
            } else {
                " "
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{marker} "),
                    bg_style.fg(if is_filtered { AMBER } else { MUTED }),
                ),
                Span::styled(pad_cols("(独立任务)", 10), bg_style.fg(MUTED)),
                Span::styled("[短期|全部] ", bg_style.fg(MUTED)),
                Span::styled(
                    format!("未归属 Roadmap 的短期/临时任务  ({} 项活跃)", state.counts.unassigned_active),
                    bg_style.fg(MUTED),
                ),
            ]));
        }
    }

    frame.render_widget(Paragraph::new(lines), inner);
    render_scrollbar(frame, area, total_rows, state.roadmap_scroll, h);
}

const ACTION_PREFIX_W: usize = 9;

fn task_fixed_width(show_horizon: bool) -> usize {
    9 + 5 + if show_horizon { 5 } else { 0 } + 5 + 4
}

fn task_action(t: &TaskRecord) -> Option<(bool, String)> {
    if t.status == TaskStatus::Blocked {
        t.blocker
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| t.next_action.clone().filter(|s| !s.is_empty()))
            .map(|text| (true, text))
    } else {
        t.next_action
            .clone()
            .filter(|s| !s.is_empty())
            .map(|text| (false, text))
    }
}

fn action_prefix(blocked: bool) -> String {
    if blocked {
        pad_cols("  阻塞", ACTION_PREFIX_W)
    } else {
        pad_cols("  下一步", ACTION_PREFIX_W)
    }
}

fn action_wrap_count(text: &str, width: usize) -> usize {
    let text_w = width.saturating_sub(ACTION_PREFIX_W).max(1);
    wrap_cols(text, text_w).len().max(1)
}

/// First give every non-empty action one line, then spend the rest on the
/// selected task, then on the rows above it. `desired` is 0 for headers.
fn allocate_action_lines(desired: &[usize], selected: Option<usize>, spare: usize) -> Vec<usize> {
    let mut given = vec![0usize; desired.len()];
    let mut left = spare;
    for (i, &need) in desired.iter().enumerate() {
        if need > 0 && left > 0 {
            given[i] = 1;
            left -= 1;
        }
    }
    if let Some(i) = selected {
        grant_remaining(&mut given, desired, i, &mut left);
    }
    for i in 0..desired.len() {
        if Some(i) == selected {
            continue;
        }
        grant_remaining(&mut given, desired, i, &mut left);
        if left == 0 {
            break;
        }
    }
    given
}

fn grant_remaining(given: &mut [usize], desired: &[usize], idx: usize, left: &mut usize) {
    if idx >= desired.len() || *left == 0 {
        return;
    }
    let room = desired[idx].saturating_sub(given[idx]);
    let n = room.min(*left);
    given[idx] += n;
    *left -= n;
}

fn action_line_strings(text: &str, width: usize, max_lines: usize, blocked: bool) -> Vec<String> {
    if max_lines == 0 || text.is_empty() || width == 0 {
        return Vec::new();
    }
    let prefix = action_prefix(blocked);
    let text_w = width.saturating_sub(ACTION_PREFIX_W).max(1);
    let wrapped = wrap_cols(text, text_w);
    let truncated = wrapped.len() > max_lines;
    let mut out = Vec::new();
    for (i, seg) in wrapped.into_iter().enumerate().take(max_lines) {
        let line = if i == 0 {
            format!("{prefix}{seg}")
        } else {
            format!("{}{seg}", " ".repeat(ACTION_PREFIX_W))
        };
        out.push(line);
    }
    if truncated && let Some(last) = out.last_mut() {
        *last = truncate_cols(&format!("{last}…"), width);
    }
    out
}

fn dep_badge(t: &TaskRecord, doc_newer: bool) -> String {
    let mut badge = String::new();
    if t.upstream_count > 0 {
        badge.push_str(&format!(" ↑{}", t.upstream_count));
    }
    if t.downstream_count > 0 {
        badge.push_str(&format!(" ↓{}", t.downstream_count));
    }
    if t.source_state == SourceState::Archived {
        badge.push_str(" [归档]");
    } else if doc_newer {
        badge.push_str(" [文新]");
    }
    badge
}

fn push_task_block(
    lines: &mut Vec<Line<'static>>,
    t: &TaskRecord,
    is_sel: bool,
    w: usize,
    show_horizon: bool,
    doc_newer: bool,
    inline_next_w: usize,
    action_budget: usize,
) {
    let bg = if is_sel {
        Style::default().bg(SEL_BG)
    } else {
        Style::default()
    };
    let marker = if is_sel {
        "▸"
    } else if t.pinned {
        "★"
    } else {
        " "
    };
    let pin_suffix = if is_sel && t.pinned { "★" } else { " " };
    let code_cell = pad_cols(&format!("{marker}{pin_suffix}{}", t.code), 9);
    let title_with_badge = format!("{}{}", t.title, dep_badge(t, doc_newer));
    let fixed = task_fixed_width(show_horizon);
    let stacked = action_budget > 0;
    let title_w = if stacked || inline_next_w == 0 {
        w.saturating_sub(fixed).max(8)
    } else {
        w.saturating_sub(fixed + 1 + inline_next_w).max(8)
    };

    let mut spans = vec![
        Span::styled(
            code_cell,
            bg.fg(if t.pinned { AMBER } else { CYAN })
                .add_modifier(if is_sel { Modifier::BOLD } else { Modifier::empty() }),
        ),
        Span::styled(pad_cols(t.scope.badge().trim(), 5), bg.fg(scope_color(t.scope))),
    ];
    if show_horizon {
        spans.push(Span::styled(pad_cols(t.horizon.label_zh(), 5), bg.fg(MUTED)));
    }
    spans.push(Span::styled(
        pad_cols(t.status.short_zh(), 5),
        bg.fg(status_color(t.status)).add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(
        pad_cols(priority_label(t.priority), 4),
        bg.fg(priority_color(t.priority)),
    ));
    spans.push(Span::styled(
        pad_cols(&truncate_cols(&title_with_badge, title_w), title_w),
        bg.fg(INK).add_modifier(if is_sel { Modifier::BOLD } else { Modifier::empty() }),
    ));
    if !stacked && inline_next_w > 0 {
        let (hint_text, hint_color) = if t.status == TaskStatus::Blocked {
            let b = t
                .blocker
                .as_deref()
                .map(|s| format!("!{s}"))
                .or_else(|| t.next_action.clone())
                .unwrap_or_default();
            (b, RED)
        } else {
            (t.next_action.clone().unwrap_or_default(), INK)
        };
        spans.push(Span::styled(" ", bg));
        spans.push(Span::styled(
            pad_cols(&truncate_cols(&hint_text, inline_next_w), inline_next_w),
            bg.fg(hint_color),
        ));
    }
    lines.push(Line::from(spans));

    if stacked && let Some((blocked, text)) = task_action(t) {
        let color = if blocked { RED } else { INK };
        for row in action_line_strings(&text, w, action_budget, blocked) {
            lines.push(Line::from(vec![Span::styled(
                pad_cols(&row, w),
                bg.fg(color).add_modifier(Modifier::BOLD),
            )]));
        }
    }
}

fn draw_tasks(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let focused = state.focus == FocusPane::Tasks || state.view != ActiveView::Command;
    let title = match state.view {
        ActiveView::Command => {
            let z = if state.roadmap_collapsed {
                "z路线图"
            } else {
                "z折路线图"
            };
            format!(
                " 本屏队列 ({}) · 非全局 · {z} · Space状态 x完成 p置顶 o文档 ",
                state.visible_tasks.len()
            )
        }
        ActiveView::All => format!(" 全部活跃 · 全局 ({}) ", state.visible_tasks.len()),
        ActiveView::Release => {
            format!(" 待发布/待验收/阻塞 · 全局 ({}) ", state.visible_tasks.len())
        }
        ActiveView::Inbox => {
            format!(" Inbox 待分拣 · 全局 ({}) · Space定状态 ", state.visible_tasks.len())
        }
        ActiveView::Today => String::new(),
    };
    let inner = panel(frame, area, title, focused);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if state.visible_tasks.is_empty() {
        let hint = if state.view == ActiveView::Command && state.counts.inbox > 0 {
            format!(
                " 当前没有进行中或高优下一步任务（Inbox 有 {} 条待分拣）。\n 按 [4] 进入 Inbox 分拣，或用 CLI：`rtask start <CODE>` / `rtask status <CODE> ready_release`",
                state.counts.inbox
            )
        } else if state.counts.total == 0 {
            " 数据库为空。按 [s] 扫描 erp-1123 三个任务目录，或用 CLI：`rtask scan`".to_owned()
        } else {
            " 当前筛选条件下无匹配任务（按 Esc 清空筛选，或按 [2] 查看全部任务）".to_owned()
        };
        frame.render_widget(
            Paragraph::new(hint).style(Style::default().fg(MUTED)).wrap(Wrap { trim: false }),
            inner,
        );
        return;
    }

    let w = inner.width as usize;
    let h = inner.height as usize;

    // Reserve 1 header row if height >= 4
    let show_col_header = h >= 4;
    let body_h = if show_col_header { h - 1 } else { h };

    // Locate display_row index of currently selected task
    let sel_display_idx = state
        .display_rows
        .iter()
        .position(|r| matches!(r, DisplayRow::Task(i) if *i == state.task_idx))
        .unwrap_or(0);

    let show_horizon_col = w >= 64;
    let fixed = task_fixed_width(show_horizon_col);
    let total_display = state.display_rows.len();
    let spare = body_h.saturating_sub(total_display);
    let desired: Vec<usize> = state
        .display_rows
        .iter()
        .map(|row| match row {
            DisplayRow::Task(idx) => state.visible_tasks.get(*idx).and_then(task_action).map_or(0, |(_, text)| {
                action_wrap_count(&text, w)
            }),
            DisplayRow::SectionHeader { .. } => 0,
        })
        .collect();
    let tasks_with_action = desired.iter().filter(|n| **n > 0).count();
    // 行数够给每条动作至少一行时，用空行把下一步折开，而不是在右侧截断。
    let wrap_mode = w >= 40 && tasks_with_action > 0 && spare >= tasks_with_action;
    let action_budget = if wrap_mode {
        allocate_action_lines(&desired, Some(sel_display_idx), spare)
    } else {
        vec![0; total_display]
    };
    let rem = w.saturating_sub(fixed);
    let inline_next_w = if wrap_mode || w < 78 || rem < 18 {
        0
    } else {
        let mut next_w = rem * 62 / 100;
        let max_next = rem.saturating_sub(17);
        if next_w > max_next {
            next_w = max_next;
        }
        if next_w < 24 && rem >= 41 {
            next_w = 24;
        }
        next_w
    };
    let title_w = if wrap_mode || inline_next_w == 0 {
        rem.max(8)
    } else {
        rem.saturating_sub(1 + inline_next_w).max(8)
    };

    if wrap_mode {
        state.task_scroll = 0;
    } else if sel_display_idx < state.task_scroll {
        state.task_scroll = sel_display_idx.saturating_sub(1);
    } else if sel_display_idx >= state.task_scroll + body_h {
        state.task_scroll = sel_display_idx + 1 - body_h;
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    if show_col_header {
        let mut h_spans = vec![
            Span::styled(pad_cols("  ID", 9), Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
            Span::styled(pad_cols("域", 5), Style::default().fg(MUTED).add_modifier(Modifier::BOLD)),
        ];
        if show_horizon_col {
            h_spans.push(Span::styled(
                pad_cols("周期", 5),
                Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
            ));
        }
        h_spans.push(Span::styled(
            pad_cols("状态", 5),
            Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
        ));
        h_spans.push(Span::styled(
            pad_cols("P", 4),
            Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
        ));
        h_spans.push(Span::styled(
            pad_cols(if wrap_mode { "任务" } else { "任务标题" }, title_w),
            Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
        ));
        if inline_next_w > 0 {
            h_spans.push(Span::raw(" "));
            h_spans.push(Span::styled(
                "下一步 / 阻塞",
                Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
            ));
        }
        lines.push(Line::from(h_spans));
    }

    let window = if wrap_mode {
        0..total_display
    } else {
        state.task_scroll..(state.task_scroll + body_h).min(total_display)
    };
    for disp_i in window {
        match &state.display_rows[disp_i] {
            DisplayRow::SectionHeader { title, count, is_now } => {
                let text = format!(" {title} [{count}]");
                let padded = pad_cols(&truncate_cols(&text, w), w);
                let fg = if *is_now { CYAN } else { AMBER };
                lines.push(Line::styled(
                    padded,
                    Style::default()
                        .fg(fg)
                        .bg(SECTION_BG)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            DisplayRow::Task(t_idx) => {
                let t = &state.visible_tasks[*t_idx];
                let is_sel = focused && *t_idx == state.task_idx;
                push_task_block(
                    &mut lines,
                    t,
                    is_sel,
                    w,
                    show_horizon_col,
                    state.doc_newer_codes.contains(&t.code),
                    inline_next_w,
                    action_budget[disp_i],
                );
            }
        }
    }

    frame.render_widget(Paragraph::new(lines), inner);
    render_scrollbar(frame, area, total_display, state.task_scroll, body_h);
}

fn draw_detail(frame: &mut Frame, area: Rect, state: &AppState) {
    // If focused on Roadmap pane in Command view, show Roadmap detail!
    if state.view == ActiveView::Command
        && state.focus == FocusPane::Roadmap
        && let Some(rm) = state.selected_roadmap()
    {
        let title = format!(" ROADMAP 详情 · {} ", rm.roadmap.code);
        let inner = panel(frame, area, title, false);
        let mut lines = vec![
            Line::from(vec![
                Span::styled(
                    format!(" [{}] {} ", rm.roadmap.code, rm.roadmap.title),
                    Style::default().fg(INK).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        "[{} · {} · {} · {}]",
                        rm.roadmap.scope.badge().trim(),
                        rm.roadmap.horizon.label_zh(),
                        rm.roadmap.status.label_zh(),
                        priority_label(rm.roadmap.priority)
                    ),
                    Style::default().fg(CYAN),
                ),
            ]),
            Line::from(vec![
                Span::styled(" 分布   : ", Style::default().fg(MUTED)),
                Span::styled(
                    format!(
                        "共 {} 项 (完成 {} · 进行 {} · 待发 {} · 待验 {} · 阻塞 {}) │ CORE:{} SOFI:{} PML:{}",
                        rm.total_tasks,
                        rm.done_tasks,
                        rm.doing_tasks,
                        rm.ready_release_tasks,
                        rm.verifying_tasks,
                        rm.blocked_tasks,
                        rm.core_tasks,
                        rm.sofi_tasks,
                        rm.pml_tasks,
                    ),
                    Style::default().fg(INK),
                ),
            ]),
        ];
        if let Some(ref win) = rm.roadmap.target_window {
            lines.push(Line::from(vec![
                Span::styled(" 窗口   : ", Style::default().fg(MUTED)),
                Span::styled(win.clone(), Style::default().fg(INK)),
            ]));
        }
        if let Some(ref goal) = rm.roadmap.goal {
            lines.push(Line::from(vec![
                Span::styled(" 目标   : ", Style::default().fg(MUTED)),
                Span::styled(goal.clone(), Style::default().fg(GREEN)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    }

    let inner = panel(frame, area, " 任务详情与依赖 · d折叠 o打开文档 y复制路径 ".into(), false);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let Some(ref detail) = state.selected_detail else {
        frame.render_widget(
            Paragraph::new(" 未选中任务").style(Style::default().fg(MUTED)),
            inner,
        );
        return;
    };

    let t = &detail.task;
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(
            format!(" [{}] {} ", t.code, t.title),
            Style::default().fg(INK).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "[{} · {} · {} · {}]",
                t.scope.badge().trim(),
                t.horizon.label_zh(),
                priority_label(t.priority),
                t.status.label_zh(),
            ),
            Style::default().fg(status_color(t.status)).add_modifier(Modifier::BOLD),
        ),
    ]));

    let rm_str = t
        .roadmap_code
        .as_deref()
        .map(|c| format!("{c} {}", t.roadmap_title.as_deref().unwrap_or("")))
        .unwrap_or_else(|| "独立任务(未归属)".into());
    let domain_str = t.domain.as_deref().unwrap_or("-");
    let affects_str = if t.affects.is_empty() { "-" } else { &t.affects };
    let date_str = t.source_date.as_deref().unwrap_or(&t.updated_at[..10.min(t.updated_at.len())]);
    lines.push(Line::from(vec![
        Span::styled(" 归属   : ", Style::default().fg(MUTED)),
        Span::styled(rm_str, Style::default().fg(CYAN)),
        Span::styled(" │ 影响:", Style::default().fg(MUTED)),
        Span::styled(affects_str.to_owned(), Style::default().fg(INK)),
        Span::styled(" │ 域:", Style::default().fg(MUTED)),
        Span::styled(domain_str.to_owned(), Style::default().fg(INK)),
        Span::styled(" │ 日期:", Style::default().fg(MUTED)),
        Span::styled(date_str.to_owned(), Style::default().fg(MUTED)),
    ]));

    if let Some(ref next) = t.next_action {
        lines.push(Line::from(vec![
            Span::styled(" 下一步 : ", Style::default().fg(MUTED)),
            Span::styled(next.clone(), Style::default().fg(INK).add_modifier(Modifier::BOLD)),
        ]));
    }
    if let Some(ref blk) = t.blocker {
        lines.push(Line::from(vec![
            Span::styled(" 阻  塞 : ", Style::default().fg(RED).add_modifier(Modifier::BOLD)),
            Span::styled(blk.clone(), Style::default().fg(RED)),
        ]));
    }

    if !detail.upstream.is_empty() || !detail.downstream.is_empty() {
        let mut dep_spans = vec![Span::styled(" 依  赖 : ", Style::default().fg(MUTED))];
        if !detail.upstream.is_empty() {
            let up: Vec<String> = detail
                .upstream
                .iter()
                .map(|d| format!("{}[{}]", d.code, d.status.short_zh()))
                .collect();
            dep_spans.push(Span::styled(
                format!("↑前置: {}  ", up.join(", ")),
                Style::default().fg(AMBER),
            ));
        }
        if !detail.downstream.is_empty() {
            let down: Vec<String> = detail
                .downstream
                .iter()
                .map(|d| format!("{}({})", d.code, d.scope.as_str()))
                .collect();
            dep_spans.push(Span::styled(
                format!("↓解锁: {}", down.join(", ")),
                Style::default().fg(GREEN),
            ));
        }
        lines.push(Line::from(dep_spans));
    }

    if let Some(ref path) = t.source_path {
        let state_tag = match t.source_state {
            SourceState::Archived => " [已移入archive]",
            SourceState::Missing => " [文件缺失]",
            _ => "",
        };
        lines.push(Line::from(vec![
            Span::styled(" 文  档 : ", Style::default().fg(MUTED)),
            Span::styled(path.clone(), Style::default().fg(BLUE)),
            Span::styled(state_tag, Style::default().fg(AMBER)),
        ]));
    }

    if !detail.logs.is_empty() {
        let recent: Vec<String> = detail
            .logs
            .iter()
            .take(2)
            .map(|l| {
                let ts = if l.created_at.len() >= 16 {
                    &l.created_at[5..16]
                } else {
                    &l.created_at
                };
                format!("{ts} {}", l.summary)
            })
            .collect();
        lines.push(Line::from(vec![
            Span::styled(" 记  录 : ", Style::default().fg(MUTED)),
            Span::styled(recent.join("  ·  "), Style::default().fg(MUTED)),
        ]));
    }

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_today_tasks_full(frame: &mut Frame, area: Rect, state: &AppState) {
    let title = format!(
        " 今日任务完成与流转 · {} (完成 {} · 推进 {}) ",
        state.today_tasks.date,
        state.today_tasks.completed_tasks.len(),
        state.today_tasks.touched_task_count
    );
    let inner = panel(frame, area, title, false);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    if state.today_tasks.completed_tasks.is_empty() {
        lines.push(Line::styled(
            " 今日暂无已标记完成的任务（CLI: `rtask done <CODE>` 或在 TUI 按 x）",
            Style::default().fg(MUTED),
        ));
    } else {
        for t in &state.today_tasks.completed_tasks {
            let tm = t
                .completed_at
                .as_deref()
                .and_then(|s| s.get(11..16))
                .unwrap_or("");
            lines.push(Line::from(vec![
                Span::styled(format!(" ✓ {tm} "), Style::default().fg(GREEN).add_modifier(Modifier::BOLD)),
                Span::styled(format!("{} ", pad_cols(&t.code, 7)), Style::default().fg(CYAN)),
                Span::styled(format!("[{}] ", t.scope.badge().trim()), Style::default().fg(scope_color(t.scope))),
                Span::styled(t.title.clone(), Style::default().fg(INK)),
            ]));
        }
    }

    if !state.today_tasks.progressed_logs.is_empty() {
        lines.push(Line::styled(
            " ── 今日流转日志 ──",
            Style::default().fg(MUTED),
        ));
        for l in state.today_tasks.progressed_logs.iter().take(12) {
            let tm = l.created_at.get(11..16).unwrap_or("");
            lines.push(Line::from(vec![
                Span::styled(format!(" {tm} "), Style::default().fg(MUTED)),
                Span::styled(
                    format!("{} ", pad_cols(l.task_code.as_deref().unwrap_or("-"), 7)),
                    Style::default().fg(CYAN),
                ),
                Span::styled(l.summary.clone(), Style::default().fg(INK)),
            ]));
        }
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_today_git_full(frame: &mut Frame, area: Rect, state: &AppState) {
    let g = &state.today_git;
    let net = g.net_lines();
    let net_s = if net >= 0 {
        format!("+{net}")
    } else {
        format!("{net}")
    };
    let title = format!(
        " Git 提交明细 · {}@{} · {}次提交 · {}文件 · +{} -{} (净{}) · 未提交:{} ",
        g.repo_name,
        g.branch,
        g.commit_count,
        g.files_changed,
        g.lines_added,
        g.lines_deleted,
        net_s,
        g.dirty_files
    );
    let inner = panel(frame, area, title, true);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if let Some(ref err) = g.error {
        frame.render_widget(
            Paragraph::new(format!(" 读取 Git 统计失败: {err}")).style(Style::default().fg(RED)),
            inner,
        );
        return;
    }

    if g.commits.is_empty() {
        frame.render_widget(
            Paragraph::new(" 今日暂无 Git 提交记录").style(Style::default().fg(MUTED)),
            inner,
        );
        return;
    }

    let w = inner.width as usize;
    let h = inner.height as usize;
    let scroll = state
        .today_scroll
        .min(g.commits.len().saturating_sub(h));
    let mut lines: Vec<Line<'static>> = Vec::new();
    for c in g.commits.iter().skip(scroll).take(h) {
        let stat = format!("+{:<4} -{:<4} {:>2}f ", c.added, c.deleted, c.files);
        let subj_w = w.saturating_sub(18 + cols(&stat));
        lines.push(Line::from(vec![
            Span::styled(format!(" {} ", c.time), Style::default().fg(MUTED)),
            Span::styled(format!("{} ", pad_cols(&c.hash, 10)), Style::default().fg(CYAN)),
            Span::styled(format!("+{:<4} ", c.added), Style::default().fg(GREEN)),
            Span::styled(format!("-{:<4} ", c.deleted), Style::default().fg(RED)),
            Span::styled(format!("{:>2}f ", c.files), Style::default().fg(MUTED)),
            Span::styled(truncate_cols(&c.subject, subj_w), Style::default().fg(INK)),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    render_scrollbar(frame, area, g.commits.len(), scroll, h);
}

fn draw_footer(frame: &mut Frame, area: Rect, state: &AppState) {
    if state.input_mode == InputMode::Search {
        let line = Line::from(vec![
            Span::styled(
                " 搜索 / ",
                Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(state.search_query.clone(), Style::default().fg(INK).add_modifier(Modifier::BOLD)),
            Span::styled("█  (Enter确认 · Esc清空退出)", Style::default().fg(MUTED)),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        return;
    }

    if let Some(flash) = state.active_flash() {
        let line = Line::from(vec![
            Span::styled(" ● ", Style::default().fg(GREEN).add_modifier(Modifier::BOLD)),
            Span::styled(
                truncate_cols(flash, area.width.saturating_sub(4) as usize),
                Style::default().fg(INK),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        return;
    }

    let hint = " ↑↓/jk移动  Tab切区  1-5视图  c切域  h切周期  /搜索  Space状态  x完成  p焦点  o文档  s扫描  r刷新  q退出";
    frame.render_widget(
        Paragraph::new(truncate_cols(hint, area.width as usize)).style(Style::default().fg(MUTED)),
        area,
    );
}

fn draw_status_picker_popup(frame: &mut Frame, area: Rect, state: &AppState) {
    let Some(task) = state.selected_task() else {
        return;
    };
    let popup_w = area.width.clamp(32, 62);
    let popup_h = 5;
    let x = area.x + area.width.saturating_sub(popup_w) / 2;
    let y = area.y + area.height.saturating_sub(popup_h) / 2;
    let rect = Rect::new(x, y, popup_w, popup_h);

    frame.render_widget(Clear, rect);
    let inner = panel(
        frame,
        rect,
        format!(" 切换 [{}] 状态 (按数字键选择 · Esc取消) ", task.code),
        true,
    );

    let row1 = Line::from(vec![
        Span::styled(" 1:", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled("分拣  ", Style::default().fg(status_color(TaskStatus::Inbox))),
        Span::styled("2:", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled("待开工  ", Style::default().fg(status_color(TaskStatus::Planned))),
        Span::styled("3:", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled("进行中  ", Style::default().fg(status_color(TaskStatus::Doing))),
        Span::styled("4:", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled("待发布", Style::default().fg(status_color(TaskStatus::ReadyRelease))),
    ]);
    let row2 = Line::from(vec![
        Span::styled(" 5:", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled("待验收  ", Style::default().fg(status_color(TaskStatus::Verifying))),
        Span::styled("6:", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled("阻塞  ", Style::default().fg(status_color(TaskStatus::Blocked))),
        Span::styled("7:", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled("已完成  ", Style::default().fg(status_color(TaskStatus::Done))),
        Span::styled("8:", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled("放弃", Style::default().fg(status_color(TaskStatus::Dropped))),
    ]);

    frame.render_widget(Paragraph::new(vec![row1, row2]), inner);
}

fn render_scrollbar(frame: &mut Frame, area: Rect, total: usize, pos: usize, viewport: usize) {
    if total > viewport && viewport > 0 {
        let mut bar = ScrollbarState::new(total)
            .position(pos)
            .viewport_content_length(viewport);
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .track_style(Style::default().fg(TRACK))
                .thumb_style(Style::default().fg(MUTED)),
            area,
            &mut bar,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::TuiStartView;
    use crate::config::Config;
    use crate::db::{Db, NewRoadmap, NewTask};
    use crate::model::{Horizon, RoadmapScope, RoadmapStatus, TaskKind, TaskScope};
    use ratatui::{Terminal, backend::TestBackend};
    use tempfile::tempdir;

    #[test]
    fn renders_across_portrait_split_and_compact_zellij_sizes() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("tasks.db");
        let db = Db::open(&db_path).unwrap();
        db.add_roadmap(NewRoadmap {
            code: "RM-ARCH".into(),
            title: "按业务能力装配去公司化".into(),
            scope: RoadmapScope::Core,
            horizon: Horizon::Long,
            status: RoadmapStatus::Active,
            priority: 0,
            target_window: Some("2027-Q1".into()),
            goal: Some("按业务能力静态装配".into()),
            sort_order: 10,
        })
        .unwrap();
        db.add_task(NewTask {
            code: None,
            title: "销售整单取消与共享采购富余清单".into(),
            scope: TaskScope::Core,
            affects: "both".into(),
            roadmap_code: Some("RM-ARCH".into()),
            horizon: Horizon::Short,
            kind: TaskKind::Feature,
            status: TaskStatus::Doing,
            priority: 0,
            domain: Some("sales".into()),
            next_action: Some("完成服务端实现与双产品验收".into()),
            blocker: None,
            source_path: Some("docs-okf/07-system-work/tasks/2026-12-19-sales-cancel-surplus.md".into()),
            source_state: SourceState::Linked,
            source_date: Some("2026-12-19".into()),
            source_mtime: None,
            due_date: None,
            pinned: true,
            notes: None,
        })
        .unwrap();

        let cfg = Config {
            db_path,
            repo_path: dir.path().to_path_buf(),
        };
        let mut state = AppState::new(cfg, TuiStartView::Command, &db).unwrap();

        for (w, h) in [(115, 95), (100, 40), (68, 24), (30, 10)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| draw(f, &mut state)).unwrap();
        }
    }

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            let mut x = 0;
            while x < buf.area.width {
                let sym = buf[(x, y)].symbol();
                out.push_str(sym);
                x += cols(sym).max(1) as u16;
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn portrait_116_shows_full_next_steps_and_scoped_counts() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("tasks.db");
        let db = Db::open(&db_path).unwrap();
        let long_title = "夜间审批巡检：逐项核实与修复计划（2026-12-19）完整标题";
        let long_action = "已于 2026-12-19 在 debian-test 安装并启用每日 03:00（首光）/ 03:15（胖猫来）CST LAN 离机备份 timer 且双产品 preflight 通过；待 2026-12-20 03:00/03:15 首次自动执行后核查 backup:lan list 与 systemctl status，确认成功即结案（COS 维持按需手动留底） ENDMARK";
        db.add_task(NewTask {
            code: Some("C-019".into()),
            title: long_title.into(),
            scope: TaskScope::Core,
            affects: "both".into(),
            roadmap_code: None,
            horizon: Horizon::Short,
            kind: TaskKind::Ops,
            status: TaskStatus::Verifying,
            priority: 1,
            domain: Some("infra".into()),
            next_action: Some(long_action.into()),
            blocker: None,
            source_path: None,
            source_state: SourceState::Manual,
            source_date: None,
            source_mtime: None,
            due_date: None,
            pinned: false,
            notes: None,
        })
        .unwrap();
        for i in 1..7 {
            db.add_task(NewTask {
                code: Some(format!("C-10{i}")),
                title: format!("队列任务{i}标题应当完整"),
                scope: TaskScope::Core,
                affects: "both".into(),
                roadmap_code: None,
                horizon: Horizon::Short,
                kind: TaskKind::Ops,
                status: TaskStatus::Verifying,
                priority: 1,
                domain: None,
                next_action: Some(format!("待现场核查第{i}项自动备份回执并对照 backup:lan list TAIL{i}")),
                blocker: None,
                source_path: None,
                source_state: SourceState::Manual,
                source_date: None,
                source_mtime: None,
                due_date: None,
                pinned: false,
                notes: None,
            })
            .unwrap();
        }

        let cfg = Config {
            db_path,
            repo_path: dir.path().to_path_buf(),
        };
        let mut state = AppState::new(cfg, TuiStartView::Command, &db).unwrap();
        let backend = TestBackend::new(116, 80);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut state)).unwrap();
        let text = buffer_text(&terminal);

        assert!(text.contains("全局"), "header counts need a global scope\n{text}");
        assert!(text.contains("非队列"), "today count must not look like the queue\n{text}");
        assert!(text.contains("本屏队列"), "queue panel must name its own scope\n{text}");
        assert!(text.contains("本屏下一步"), "next section must not claim all verifying\n{text}");
        assert!(!text.contains("待发/验收("), "release tab must not show an unlabeled sum\n{text}");
        assert!(text.contains(long_title), "title truncated\n{text}");
        assert!(text.contains("ENDMARK"), "next action truncated\n{text}");
        assert!(text.contains("COS 维持按需手动留底"), "acceptance clause truncated\n{text}");
        for i in 1..7 {
            assert!(text.contains(&format!("TAIL{i}")), "task {i} next step truncated\n{text}");
            assert!(text.contains(&format!("队列任务{i}标题应当完整")), "task {i} title truncated\n{text}");
        }
    }
}
