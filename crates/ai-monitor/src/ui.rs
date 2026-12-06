use crate::{
    model::{SourceState, UsageStats},
    remote::RemoteView,
    system::SystemStats,
};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
    },
};

mod network;
mod quota;
mod resources;
#[cfg(test)]
mod tests;
mod token;

const CYAN: Color = Color::Rgb(11, 93, 107);
const MUTED: Color = Color::Rgb(74, 84, 95);
const GREEN: Color = Color::Rgb(10, 92, 40);
const AMBER: Color = Color::Rgb(124, 67, 0);
const RED: Color = Color::Rgb(163, 22, 22);
const TRACK: Color = Color::Rgb(156, 167, 179);
const INK: Color = Color::Rgb(17, 24, 39);

#[derive(Default)]
pub struct View {
    /// Actual address of the web listener owned by this process.
    pub web_address: Option<std::net::SocketAddr>,
    pub scroll: usize,
    pub max_scroll: usize,
    pub page_size: usize,
    /// Clickable footer hints, `(first column, last column, action)`, in the
    /// footer row. Filled by `draw` so the layout and the hit test cannot drift.
    pub footer_hits: Vec<(u16, u16, FooterAction)>,
    /// The screen row containing the clickable footer hints.
    pub footer_row: Option<u16>,
    /// The scrollable body, so a click or wheel inside it can be routed to the
    /// page. `None` when the pane is too small to draw.
    pub body: Option<Rect>,
}

/// What a footer hint or a mouse gesture asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterAction {
    Refresh,
    ScrollUp,
    ScrollDown,
}

impl FooterAction {
    /// Each hint is `(label, key start, key length, action)`.
    fn row(room: usize, scrollable: bool) -> Vec<(&'static str, usize, usize, FooterAction)> {
        let mut hints = if room >= 30 {
            vec![(" r 刷新   ", 1, 1, FooterAction::Refresh)]
        } else if room >= 20 {
            vec![(" r 刷新  ", 1, 1, FooterAction::Refresh)]
        } else if room >= 10 {
            vec![(" r  ", 1, 1, FooterAction::Refresh)]
        } else {
            vec![]
        };
        if room >= 30 && scrollable {
            hints.push(("↑↓ 滚动   ", 0, 2, FooterAction::ScrollUp));
        }
        hints
    }
}

// One argument per panel plus the frame, the view and the clock.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    frame: &mut Frame,
    system: &SystemStats,
    states: &[SourceState],
    usage: &UsageStats,
    network: &crate::network::NetworkState,
    remote: &RemoteView,
    view: &mut View,
    now: i64,
) {
    let area = frame.area();
    if area.width < 26 || area.height < 12 {
        view.footer_hits.clear();
        view.footer_row = None;
        view.body = None;
        frame.render_widget(
            Paragraph::new("ai-monitor\n请拉宽或拉高窗格\nq 退出")
                .style(Style::default().fg(CYAN))
                .alignment(Alignment::Center),
            area,
        );
        return;
    }
    let version = concat!("v", env!("CARGO_PKG_VERSION"));
    let parts = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(area);
    let body = parts[0];

    // Left column: both system panels. Right column: local token usage above,
    // AI routes and remaining quotas side by side below it.
    let columns = Layout::horizontal([
        Constraint::Length(sidebar_width(area.width)),
        Constraint::Min(0),
    ])
    .split(body);
    let right = columns[1];

    let (local_area, remote_area) = left_rects(columns[0], system.cores.len());
    resources::draw_system(frame, local_area, system);
    if let Some(remote_area) = remote_area {
        resources::draw_remote(frame, remote_area, remote);
    }

    let inner_probe = Rect::new(
        right.x + 1,
        right.y + 1,
        right.width.saturating_sub(2),
        u16::MAX,
    );
    let needed = token_panel_lines(usage, inner_probe)
        .len()
        .min(u16::MAX as usize) as u16;
    let (token_area, bottom) = right_rects(right, needed);
    let token_inner = panel(frame, token_area, " 本地消耗 · Token ");
    frame.render_widget(
        Paragraph::new(token_panel_lines(usage, token_inner)),
        token_inner,
    );

    let network_now = std::time::Instant::now();
    let (network_area, quota_area) = bottom.map_or((None, None), |area| {
        bottom_rects(area, network, network_now)
    });
    if let Some(area) = network_area {
        let inner = panel(frame, area, " AI 线路 ");
        frame.render_widget(
            Paragraph::new(network::fitted_lines(
                network,
                inner.width,
                inner.height,
                network_now,
            )),
            inner,
        );
    }
    match quota_area {
        Some(area) => {
            let inner = quota::panel(frame, area, states, now);
            let mut rows = vec![];
            if network.enabled && network_area.is_none() {
                // A short pane shares the quota list's scroll instead of
                // clipping routes or hiding them when a fixed panel cannot fit.
                rows.push(Line::styled("AI 线路", Style::default().fg(CYAN)));
                rows.extend(network::lines(network, inner.width, network_now));
                rows.push(Line::raw(""));
                rows.push(Line::styled("AI 额度 · 剩余", Style::default().fg(CYAN)));
            }
            rows.extend(quota_panel_lines(states, inner, now));
            view.max_scroll = rows.len().saturating_sub(inner.height as usize);
            view.page_size = inner.height.max(1) as usize;
            view.scroll = view.scroll.min(view.max_scroll);
            render_panel_lines(frame, area, inner, rows, view.scroll);
        }
        // No quota panel at all: nothing on screen can scroll.
        None => {
            view.max_scroll = 0;
            view.page_size = 1;
            view.scroll = 0;
        }
    }

    let web_url = view.web_address.map(|address| format!("http://{address}"));
    // Preserve usable quit/refresh hints on narrow terminals; never truncate
    // the URL into a misleading address.
    let web_url = web_url.filter(|url| area.width as usize >= url.len() + version.len() + 16);
    let web_width = web_url.as_ref().map_or(0, |url| url.len() + 2);
    let room = (area.width as usize).saturating_sub(version.len() + web_width + 1);
    let hints = FooterAction::row(room, view.max_scroll > 0);
    let mut footer = String::from(" ");
    let mut hint_spans: Vec<Span<'static>> = vec![Span::raw(" ")];
    let muted = Style::default().fg(MUTED);
    let key = Style::default().fg(CYAN).add_modifier(Modifier::BOLD);
    view.footer_hits.clear();
    for (label, key_start, key_len, action) in hints {
        let start = footer.chars().count();
        let width = label.chars().count();
        footer.push_str(label);
        view.footer_hits.push((
            start as u16,
            (start + width).saturating_sub(1) as u16,
            action,
        ));
        let chars: Vec<char> = label.chars().collect();
        let (head, key_part, tail) = (
            &chars[..key_start],
            &chars[key_start..key_start + key_len],
            &chars[key_start + key_len..],
        );
        hint_spans.push(Span::styled(head.iter().collect::<String>(), muted));
        hint_spans.push(Span::styled(key_part.iter().collect::<String>(), key));
        hint_spans.push(Span::styled(tail.iter().collect::<String>(), muted));
    }
    footer.push_str("q 退出");
    hint_spans.push(Span::styled("q", key));
    hint_spans.push(Span::styled(" 退出", muted));
    let bar = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(web_width as u16),
        Constraint::Length(version.len() as u16),
    ])
    .split(parts[1]);
    view.footer_row = Some(parts[1].y);
    view.body = Some(Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: parts[1].y.saturating_sub(area.y),
    });
    frame.render_widget(Paragraph::new(Line::from(hint_spans)), bar[0]);
    if let Some(url) = web_url {
        frame.render_widget(Paragraph::new(url).style(Style::default().fg(CYAN)), bar[1]);
    }
    frame.render_widget(
        Paragraph::new(version)
            .style(Style::default().fg(MUTED))
            .right_aligned(),
        bar[2],
    );
}

/// The left column holds both system panels: this host first, the remote host
/// below it when the pane can still show the remote panel's metric rows.
fn left_rects(area: Rect, core_count: usize) -> (Rect, Option<Rect>) {
    let local = resources::height(area.height, area.width, core_count);
    let room = area.height.saturating_sub(local);
    if room >= MIN_REMOTE_HEIGHT {
        (
            Rect::new(area.x, area.y, area.width, local),
            Some(Rect::new(area.x, area.y + local, area.width, room)),
        )
    } else {
        (area, None)
    }
}

/// The token panel takes exactly the rows it needs; everything below belongs
/// to the AI routes and quota panels.
fn right_rects(area: Rect, token_rows: u16) -> (Rect, Option<Rect>) {
    if area.height < MIN_TOKEN_HEIGHT + MIN_BOTTOM_HEIGHT {
        return (area, None);
    }
    let height = token_rows
        .saturating_add(2)
        .min(area.height - MIN_BOTTOM_HEIGHT);
    (
        Rect::new(area.x, area.y, area.width, height),
        Some(Rect::new(
            area.x,
            area.y + height,
            area.width,
            area.height - height,
        )),
    )
}

/// Split the lower region into `(AI routes, remaining quotas)`.
///
/// A fixed route panel must fit every rendered row, including narrow layouts
/// and probe diagnostics. Otherwise its rows join the scrolling quota list.
fn bottom_rects(
    area: Rect,
    network: &crate::network::NetworkState,
    now: std::time::Instant,
) -> (Option<Rect>, Option<Rect>) {
    if !network.enabled {
        return (None, Some(area));
    }
    let network_height = |width: u16| {
        network::lines(network, width.saturating_sub(2), now)
            .len()
            .saturating_add(2)
            .min(u16::MAX as usize) as u16
    };
    if area.width >= NETWORK_NARROW + PANEL_GAP + QUOTA_MIN_WIDTH {
        let network_width = area
            .width
            .saturating_sub(PANEL_GAP + QUOTA_BAR_WIDTH)
            .clamp(NETWORK_NARROW, NETWORK_WIDE);
        if area.height >= network_height(network_width) {
            let quota_width = area.width - PANEL_GAP - network_width;
            return (
                Some(Rect::new(area.x, area.y, network_width, area.height)),
                Some(Rect::new(
                    area.x + network_width + PANEL_GAP,
                    area.y,
                    quota_width,
                    area.height,
                )),
            );
        }
    }
    let height = network_height(area.width);
    if area.height >= height.saturating_add(QUOTA_MIN_HEIGHT) {
        return (
            Some(Rect::new(area.x, area.y, area.width, height)),
            Some(Rect::new(
                area.x,
                area.y + height,
                area.width,
                area.height - height,
            )),
        );
    }
    (None, Some(area))
}

/// Borders plus one summary row.
const MIN_TOKEN_HEIGHT: u16 = 3;
/// Minimum lower region for quotas and a scrolling route fallback.
const MIN_BOTTOM_HEIGHT: u16 = 8;
/// Inner width 38: one aligned row per route.
const NETWORK_WIDE: u16 = 40;
/// Inner width 28: two rows per route.
const NETWORK_NARROW: u16 = 30;
/// Outer width 31: the route panel keeps its aligned rows at 120 columns.
/// `quota::Columns` needs inner 34 for progress bars, so the quota side loses
/// them while it is this narrow.
const QUOTA_BAR_WIDTH: u16 = 31;
/// Inner width 24: label, remaining and time to reset.
const QUOTA_MIN_WIDTH: u16 = 26;
const QUOTA_MIN_HEIGHT: u16 = 8;
const PANEL_GAP: u16 = 1;
/// Borders plus CPU/MEM/SWP/硬盘/NET/DSK/LOAD.
const MIN_REMOTE_HEIGHT: u16 = 9;

fn sidebar_width(width: u16) -> u16 {
    (width * 2 / 5).clamp(28, 48).min(width / 2)
}
fn panel(frame: &mut Frame, area: Rect, title: &str) -> Rect {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .title_style(Style::default().fg(CYAN).add_modifier(Modifier::BOLD))
        .border_style(Style::default().fg(CYAN));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

fn quota_panel_lines(states: &[SourceState], inner: Rect, now: i64) -> Vec<Line<'static>> {
    if inner.width == 0 || inner.height == 0 {
        return vec![];
    }
    // Group backgrounds separate accounts without spending extra screen rows.
    quota::lines(states, inner.width, now)
}

fn token_panel_lines(usage: &UsageStats, inner: Rect) -> Vec<Line<'static>> {
    if inner.width == 0 || inner.height == 0 {
        return vec![];
    }
    if usage.error.is_some() {
        return vec![
            Line::styled(" 未连接 usage.db", Style::default().fg(MUTED)),
            Line::styled(" 采集未运行或数据库不存在", Style::default().fg(MUTED)),
        ];
    }
    token::lines(usage, inner.width, inner.height as usize)
}

fn render_panel_lines(
    frame: &mut Frame,
    area: Rect,
    inner: Rect,
    lines: Vec<Line<'static>>,
    scroll: usize,
) {
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    frame.render_widget(
        Paragraph::new(lines.clone()).scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
    let max = lines.len().saturating_sub(inner.height as usize);
    if max > 0 {
        let mut bar = ScrollbarState::new(lines.len())
            .position(scroll)
            .viewport_content_length(inner.height as usize);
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

pub use crate::model::compact;

/// Use the same terminal-width implementation as Ratatui's renderer.
fn columns(text: &str) -> usize {
    Line::raw(text).width()
}

fn truncate(text: &str, width: usize) -> String {
    if columns(text) <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let target_width = width.saturating_sub(1);
    let mut cut = String::new();
    for character in text.chars() {
        let previous_len = cut.len();
        cut.push(character);
        if columns(&cut) > target_width {
            cut.truncate(previous_len);
            break;
        }
    }
    cut.push('…');
    cut
}

fn percent(value: f64, decimals: u8) -> String {
    let min = decimals.min(2) as usize;
    let trimmed = format!("{value:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned();
    let mut number = trimmed;
    if min > 0 {
        match number.find('.') {
            Some(dot) => {
                let have = number.len() - dot - 1;
                number.extend(std::iter::repeat_n('0', min.saturating_sub(have)));
            }
            None => {
                number.push('.');
                number.extend(std::iter::repeat_n('0', min));
            }
        }
    }
    format!("{number}%")
}

fn quota_color(value: Option<f64>) -> Color {
    match value {
        Some(v) if v <= 10. => RED,
        Some(v) if v <= 25. => AMBER,
        Some(_) => GREEN,
        None => MUTED,
    }
}
