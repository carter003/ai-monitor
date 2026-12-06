//! System resources: values first, per-core meters second, history last.
//! This module only renders SystemStats; sampling and the other panels are unchanged.
use super::{AMBER, CYAN, GREEN, INK, MUTED, RED, columns, truncate};
use crate::{
    remote::{RemoteStatus, RemoteView},
    system::{SystemStats, gib},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};

#[cfg(test)]
mod tests;

const TRACK: Color = Color::Rgb(205, 214, 221);
const HISTORY_HEIGHT: usize = 4; // heading, at least two plot rows, footer
/// Borders plus CPU/MEM/SWP/NET/DSK/LOAD for the local host.
pub(super) const MIN_LOCAL_HEIGHT: u16 = 8;
/// Plot rows a trend graph needs at minimum, and the most it may grow to.
pub(super) const MIN_PLOT_ROWS: u16 = 2; // HISTORY_HEIGHT minus heading and footer
pub(super) const MAX_PLOT_ROWS: u16 = 16;

fn content_width(width: u16) -> u16 {
    let inner = width.saturating_sub(2);
    inner.saturating_sub(if inner >= 26 { 2 } else { 0 })
}

fn core_columns(width: u16) -> usize {
    if width >= 28 { 2 } else { 1 }
}

/// Rows a panel needs besides its trend plot: borders, metric rows, an
/// optional notice row, the per-core heading, the per-core grid, and the
/// trend heading and footer.
pub(super) fn chrome_rows(width: u16, core_count: usize, disk_row: bool, notice: bool) -> u16 {
    let metrics = if disk_row { 7 } else { 6 };
    let core_rows = core_count
        .max(1)
        .div_ceil(core_columns(content_width(width)));
    (core_rows.min(u16::MAX as usize) as u16)
        .saturating_add(2 + metrics + u16::from(notice) + 1 + 2)
}

/// Slices are always contained in the parent, including zero-sized panes.
fn slice(area: Rect, x: u16, y: u16, width: u16, height: u16) -> Rect {
    Rect::new(
        area.x + x.min(area.width),
        area.y + y.min(area.height),
        width.min(area.width.saturating_sub(x)),
        height.min(area.height.saturating_sub(y)),
    )
}

fn row(area: Rect, y: u16) -> Rect {
    slice(area, 0, y, area.width, 1)
}

fn text(frame: &mut Frame, area: Rect, value: &str, color: Color, bold: bool) {
    let mut style = Style::default().fg(color);
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    frame.render_widget(Paragraph::new(value).style(style), area);
}

/// Never clip a numeric value into a different, apparently valid number.
fn right(frame: &mut Frame, area: Rect, value: &str, color: Color, bold: bool) {
    let value = if columns(value) <= area.width as usize {
        value
    } else {
        "…"
    };
    let mut style = Style::default().fg(color);
    if bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    frame.render_widget(Paragraph::new(value).style(style).right_aligned(), area);
}

fn percentage(value: Option<f64>) -> Option<f64> {
    value
        .filter(|n| n.is_finite() && *n >= 0.)
        .map(|n| n.min(100.))
}

fn used_percent(used: u64, total: u64) -> Option<f64> {
    (total > 0).then(|| (used as f64 / total as f64 * 100.).min(100.))
}

fn usage_color(value: Option<f64>, normal: Color) -> Color {
    match value {
        Some(n) if n >= 95. => RED,
        Some(n) if n >= 85. => AMBER,
        Some(_) => normal,
        None => MUTED,
    }
}

fn thin_bar(frame: &mut Frame, area: Rect, value: Option<f64>, color: Color) {
    let width = area.width as usize;
    let filled = percentage(value)
        .filter(|n| *n > 0.)
        .map_or(0, |n| ((n * width as f64 / 100.).round() as usize).max(1))
        .min(width);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("━".repeat(filled), Style::default().fg(color)),
            Span::styled("─".repeat(width - filled), Style::default().fg(TRACK)),
        ])),
        area,
    );
}

fn metric(
    frame: &mut Frame,
    area: Rect,
    name: &str,
    value: Option<f64>,
    detail: &str,
    color: Color,
) {
    text(frame, slice(area, 0, 0, 4, 1), name, MUTED, false);
    let value = percentage(value);
    let percent = value.map_or_else(|| "—".into(), |n| format!("{n:.1}%"));
    let detail_width = columns(detail).max(13);
    let reserved = 4 + 2 + detail_width + 1 + 6;
    if area.width >= 40 && area.width as usize >= reserved + 4 {
        let bar_width = area.width - reserved as u16;
        thin_bar(
            frame,
            slice(area, 4, 0, bar_width, 1),
            value,
            usage_color(value, color),
        );
        right(
            frame,
            slice(area, 4 + bar_width + 2, 0, detail_width as u16, 1),
            detail,
            INK,
            false,
        );
        right(
            frame,
            slice(area, area.width - 6, 0, 6, 1),
            &percent,
            INK,
            true,
        );
    } else {
        let values = slice(area, 4, 0, area.width, 1);
        let full = format!("{detail}  {percent}");
        let compact = format!(
            "{} {percent}",
            detail.replace(" GiB", "G").replace(" 逻辑核", "核")
        );
        let selected = if value.is_none() {
            detail
        } else if columns(&full) <= values.width as usize {
            &full
        } else if columns(&compact) <= values.width as usize {
            &compact
        } else {
            &percent
        };
        right(frame, values, selected, INK, true);
    }
}

/// Binary units, no leading zeroes. Unknown/invalid is distinct from zero.
fn throughput(bytes: Option<f64>, compact: bool) -> String {
    let Some(mut value) = bytes.filter(|n| n.is_finite() && *n >= 0.) else {
        return "—".into();
    };
    let units = if compact {
        ["B/s", "K/s", "M/s", "G/s", "T/s", "P/s", "E/s"]
    } else {
        [
            " B/s", " KiB/s", " MiB/s", " GiB/s", " TiB/s", " PiB/s", " EiB/s",
        ]
    };
    let mut unit = 0;
    while value >= 1024. && unit < units.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    // Promote when integer rounding would print 1024 in the smaller unit.
    if value.round() >= 1024. && unit < units.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit > 0 && value < 100. {
        format!("{value:.1}{}", units[unit])
    } else {
        format!("{value:.0}{}", units[unit])
    }
}

fn io_row(
    frame: &mut Frame,
    area: Rect,
    name: &str,
    rates: [(&str, Option<f64>); 2],
    color: Color,
) {
    text(frame, slice(area, 0, 0, 4, 1), name, MUTED, false);
    let values = slice(area, 4, 0, area.width, 1);
    let gap = if values.width >= 24 { 2 } else { 1 };
    let width = values.width.saturating_sub(gap) / 2;
    for (index, (tag, rate)) in rates.into_iter().enumerate() {
        let cell = slice(values, index as u16 * (width + gap), 0, width, 1);
        text(frame, slice(cell, 0, 0, 1, 1), tag, color, true);
        let value_area = slice(cell, 2, 0, cell.width, 1);
        // Select units by column width so both directions change together,
        // rather than oscillating between KiB/s and K/s with each sample.
        let value = throughput(rate, width < 12);
        right(frame, value_area, &value, color, false);
    }
}

fn load_row(frame: &mut Frame, area: Rect, load: &str) {
    text(frame, slice(area, 0, 0, 4, 1), "LOAD", MUTED, false);
    let mut parts = load.split_whitespace();
    let values: Vec<_> = (0..3).map(|_| parts.next().unwrap_or("—")).collect();
    let details = slice(area, 5, 0, area.width, 1);
    let labels = ["1m", "5m", "15m"];
    let cell_width = details.width / 3;
    if area.width >= 38
        && labels
            .iter()
            .zip(&values)
            .all(|(label, value)| columns(label) + columns(value) + 1 < cell_width as usize)
    {
        for (index, (label, value)) in labels.iter().zip(&values).enumerate() {
            let cell = slice(details, index as u16 * cell_width, 0, cell_width, 1);
            text(frame, cell, label, MUTED, false);
            text(
                frame,
                slice(cell, label.len() as u16 + 1, 0, cell.width, 1),
                value,
                INK,
                true,
            );
        }
    } else {
        let all = values.join(" · ");
        if columns(&all) <= details.width as usize {
            right(frame, details, &all, INK, true);
        } else {
            right(frame, details, &format!("1m {}", values[0]), INK, true);
        }
    }
}

fn section(frame: &mut Frame, area: Rect, title: &str, suffix: &str) {
    let suffix = format!(" {suffix}");
    let suffix_width = columns(&suffix).min(area.width as usize) as u16;
    let title_room = area.width.saturating_sub(suffix_width + 2);
    let title = truncate(&format!("{title} "), title_room as usize);
    let title_width = columns(&title) as u16;
    text(frame, slice(area, 0, 0, title_width, 1), &title, CYAN, true);
    // Paint only the actual divider area, with one color and weight throughout.
    // Styling a wide title rectangle would recolor/bolden only part of the rule.
    let rule_width = area.width.saturating_sub(title_width + suffix_width);
    text(
        frame,
        slice(area, title_width, 0, rule_width, 1),
        &"─".repeat(rule_width as usize),
        CYAN,
        false,
    );
    right(
        frame,
        slice(area, area.width - suffix_width, 0, suffix_width, 1),
        &suffix,
        MUTED,
        false,
    );
}

fn core(frame: &mut Frame, area: Rect, index: usize, count: usize, value: f64) {
    let digits = count.to_string().len().max(2);
    let label = format!("{:0digits$}", index + 1);
    let value = percentage(Some(value));
    let percent = value.map_or_else(|| "—".into(), |n| format!("{n:.0}%"));
    text(
        frame,
        slice(area, 0, 0, digits as u16, 1),
        &label,
        MUTED,
        false,
    );
    let value_width = 4.min(area.width.saturating_sub(digits as u16 + 1));
    let value_x = area.width.saturating_sub(value_width);
    right(
        frame,
        slice(area, value_x, 0, value_width, 1),
        &percent,
        INK,
        true,
    );
    let bar_x = digits as u16 + 1;
    let bar_width = value_x.saturating_sub(bar_x + 1);
    thin_bar(
        frame,
        slice(area, bar_x, 0, bar_width, 1),
        value,
        usage_color(value, GREEN),
    );
}

fn history(frame: &mut Frame, area: Rect, stats: &SystemStats) {
    if area.height < HISTORY_HEIGHT as u16 || area.width == 0 {
        return;
    }
    // One real sample per column: eighth-block bars have four times the
    // vertical resolution of quadrants. Do not average away short spikes.
    let samples: Vec<_> = stats
        .cpu_history
        .iter()
        .rev()
        .take(area.width as usize)
        .rev()
        .map(|n| percentage(Some(*n)))
        .collect();
    let peak_val = samples.iter().filter_map(|n| *n).reduce(f64::max);
    let peak = peak_val.map_or_else(|| "峰值 —".into(), |n| format!("峰值 {n:.1}%"));
    section(frame, row(area, 0), "CPU 趋势", &peak);
    let graph = slice(area, 0, 1, area.width, area.height - 2);
    if peak_val.is_none() {
        text(frame, row(graph, 0), "采样中", MUTED, false);
    } else {
        let resolution = u64::from(graph.height) * 8;
        let levels: Vec<u64> = samples
            .iter()
            .map(|n| match n {
                Some(n) if *n > 0. => {
                    let level = (*n * resolution as f64 / 100.).round() as u64;
                    level.clamp(1, resolution)
                }
                // Invalid samples remain gaps at their original time positions.
                _ => 0,
            })
            .collect();
        let start_col = graph.width as usize - samples.len();
        const BARS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let bar_style = Style::default().fg(CYAN);
        let reference_style = Style::default().fg(TRACK);
        let mut lines = Vec::with_capacity(graph.height as usize);
        for y in 0..graph.height {
            let from_bottom = graph.height - 1 - y;
            let base_level = u64::from(from_bottom) * 8;
            let reference = from_bottom == graph.height / 2;
            // (char, is_bar) per column; leading columns before the first sample
            // are reference dashes or blanks.
            let mut cells: Vec<(char, bool)> = Vec::with_capacity(graph.width as usize);
            cells.extend(std::iter::repeat_n(
                (if reference { '─' } else { ' ' }, false),
                start_col,
            ));
            for level in &levels {
                let glyph = BARS[level.saturating_sub(base_level).min(8) as usize];
                cells.push(if glyph == ' ' {
                    (if reference { '─' } else { ' ' }, false)
                } else {
                    (glyph, true)
                });
            }
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut run = String::new();
            let mut run_is_bar = false;
            for (glyph, is_bar) in cells {
                if !run.is_empty() && is_bar != run_is_bar {
                    spans.push(Span::styled(
                        std::mem::take(&mut run),
                        if run_is_bar {
                            bar_style
                        } else {
                            reference_style
                        },
                    ));
                }
                run_is_bar = is_bar;
                run.push(glyph);
            }
            if !run.is_empty() {
                spans.push(Span::styled(
                    run,
                    if run_is_bar {
                        bar_style
                    } else {
                        reference_style
                    },
                ));
            }
            lines.push(Line::from(spans));
        }
        frame.render_widget(Paragraph::new(lines), graph);
    }
    let footer = row(area, area.height - 1);
    let count = format!("最近 {} 次采样", samples.len());
    let scale = "0–100%";
    let scale_len = columns(scale) as u16;
    let count_width = footer.width.saturating_sub(scale_len + 1);
    text(
        frame,
        slice(footer, 0, 0, count_width, 1),
        &count,
        MUTED,
        false,
    );
    right(
        frame,
        slice(
            footer,
            footer.width.saturating_sub(scale_len),
            0,
            scale_len,
            1,
        ),
        scale,
        MUTED,
        false,
    );
}

fn cores_and_history(frame: &mut Frame, area: Rect, stats: &SystemStats, max_plot_rows: u16) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let columns = core_columns(area.width);
    let ideal_rows = stats.cores.len().max(1).div_ceil(columns);
    let show_history = area.height as usize >= 1 + ideal_rows + HISTORY_HEIGHT;
    let rows = ideal_rows.min(area.height.saturating_sub(1) as usize);
    let shown = stats.cores.len().min(rows * columns);
    let suffix = if shown < stats.cores.len() {
        format!("{shown}/{}", stats.cores.len())
    } else {
        "逐核占用".into()
    };
    section(frame, row(area, 0), "CPU 核心", &suffix);
    if stats.cores.is_empty() && rows > 0 {
        text(frame, row(area, 1), "采样中", MUTED, false);
    }
    let gap = if columns == 2 { 2 } else { 0 };
    let cell_width = area.width.saturating_sub(gap) / columns as u16;
    let column_rows = shown.div_ceil(columns).max(1);
    for (index, value) in stats.cores.iter().take(shown).enumerate() {
        let x = (index / column_rows) as u16 * (cell_width + gap);
        let y = (index % column_rows) as u16 + 1;
        core(
            frame,
            slice(area, x, y, cell_width, 1),
            index,
            stats.cores.len(),
            *value,
        );
    }
    if show_history {
        let remaining = slice(area, 0, rows as u16 + 1, area.width, area.height);
        let height = remaining.height.min(max_plot_rows.min(MAX_PLOT_ROWS) + 2);
        // Keep the footer beside the bottom border. An odd shared-layout row
        // or a very tall terminal adds breathing room above the graph, not a
        // different CPU scale or a gap below the panel.
        history(
            frame,
            slice(
                remaining,
                0,
                remaining.height - height,
                remaining.width,
                height,
            ),
            stats,
        );
    }
}

pub(super) fn draw_system(frame: &mut Frame, area: Rect, stats: &SystemStats, max_plot_rows: u16) {
    let (title, color) = if stats.error.is_some() {
        (" 系统资源 · 读取失败 ", AMBER)
    } else if area.width >= 28 {
        (" 系统资源 · 已用 ", CYAN)
    } else {
        (" 系统资源 ", CYAN)
    };
    let inner = panel(frame, area, title, color);
    draw_body(
        frame,
        inner,
        stats,
        false,
        stats.error.as_deref(),
        max_plot_rows,
    );
}

/// A second host, same panel: the remote stream feeds `SystemStats` through
/// the same parsers, so only the title and the connection notice differ.
pub(super) fn draw_remote(frame: &mut Frame, area: Rect, view: &RemoteView, max_plot_rows: u16) {
    let (title, color) = match (&view.status, view.configured) {
        (_, false) => (format!(" {} · 未配置 ", view.label), MUTED),
        (RemoteStatus::Live, _) => (format!(" {} · 系统资源 · 已用 ", view.label), CYAN),
        (RemoteStatus::Connecting, _) => (format!(" {} · 连接中 ", view.label), MUTED),
        (RemoteStatus::Failed(_), _) => (format!(" {} · 连接失败 ", view.label), AMBER),
    };
    let inner = panel(frame, area, &title, color);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if !view.configured {
        text(
            frame,
            row(inner, 0),
            &truncate(
                " 配置 remote_ssh_target 后显示远端主机资源",
                inner.width as usize,
            ),
            MUTED,
            false,
        );
        return;
    }
    if !view.has_data() {
        let notice = match &view.status {
            RemoteStatus::Failed(message) => {
                format!("{message} · 重试中")
            }
            _ => " 正在建立 SSH 连接 …".to_owned(),
        };
        text(
            frame,
            row(inner, 0),
            &truncate(&notice, inner.width as usize),
            if matches!(view.status, RemoteStatus::Failed(_)) {
                AMBER
            } else {
                MUTED
            },
            false,
        );
        return;
    }
    let notice = match &view.status {
        RemoteStatus::Failed(message) => Some(message.as_str()),
        _ => view.stats.error.as_deref(),
    };
    let inner = if let Some(notice) = notice {
        // A failed connection can retain useful metrics. Put the reason before
        // those rows so it survives even the minimum-height remote panel.
        text(
            frame,
            row(inner, 0),
            &truncate(notice, inner.width as usize),
            AMBER,
            false,
        );
        slice(inner, 0, 1, inner.width, inner.height)
    } else {
        inner
    };
    draw_body(frame, inner, &view.stats, true, None, max_plot_rows);
}

fn panel(frame: &mut Frame, area: Rect, title: &str, color: Color) -> Rect {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .title_style(Style::default().fg(color).add_modifier(Modifier::BOLD))
        .border_style(Style::default().fg(MUTED));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

fn draw_body(
    frame: &mut Frame,
    inner: Rect,
    stats: &SystemStats,
    disk_row: bool,
    error: Option<&str>,
    max_plot_rows: u16,
) {
    let pad = if inner.width >= 26 { 1 } else { 0 };
    let inner = slice(
        inner,
        pad,
        0,
        inner.width.saturating_sub(pad * 2),
        inner.height,
    );
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let cpu_detail = if percentage(stats.cpu).is_none() {
        "采样中".into()
    } else if stats.cores.is_empty() {
        "逻辑核未知".into()
    } else {
        format!("{} 逻辑核", stats.cores.len())
    };
    metric(frame, row(inner, 0), "CPU", stats.cpu, &cpu_detail, GREEN);
    let memory = if stats.memory_total == 0 {
        "采样中".into()
    } else {
        format!(
            "{:.1}/{:.1} GiB",
            gib(stats.memory_used),
            gib(stats.memory_total)
        )
    };
    metric(
        frame,
        row(inner, 1),
        "MEM",
        used_percent(stats.memory_used, stats.memory_total),
        &memory,
        CYAN,
    );
    let swap = if stats.swap_total == 0 {
        "未启用".into()
    } else {
        format!(
            "{:.1}/{:.1} GiB",
            gib(stats.swap_used),
            gib(stats.swap_total)
        )
    };
    metric(
        frame,
        row(inner, 2),
        "SWP",
        used_percent(stats.swap_used, stats.swap_total),
        &swap,
        AMBER,
    );
    let mut y = 3;
    if disk_row {
        let disk = if stats.disk_total == 0 {
            "不可用".into()
        } else {
            format!(
                "{:.1}/{:.1} GiB",
                gib(stats.disk_used),
                gib(stats.disk_total)
            )
        };
        metric(
            frame,
            row(inner, y),
            "硬盘",
            used_percent(stats.disk_used, stats.disk_total),
            &disk,
            CYAN,
        );
        y += 1;
    }
    io_row(
        frame,
        row(inner, y),
        "NET",
        [
            ("↓", stats.network_rx_per_sec),
            ("↑", stats.network_tx_per_sec),
        ],
        CYAN,
    );
    y += 1;
    io_row(
        frame,
        row(inner, y),
        "DSK",
        [
            ("R", stats.disk_read_per_sec),
            ("W", stats.disk_write_per_sec),
        ],
        AMBER,
    );
    y += 1;
    load_row(frame, row(inner, y), &stats.load);
    y += 1;
    if let Some(error) = error {
        text(
            frame,
            row(inner, y),
            &truncate(error, inner.width as usize),
            AMBER,
            false,
        );
        y += 1;
    }
    cores_and_history(
        frame,
        slice(inner, 0, y, inner.width, inner.height),
        stats,
        max_plot_rows,
    );
}

#[cfg(test)]
pub(super) fn print_preview_fixtures() {
    tests::print_previews();
}
