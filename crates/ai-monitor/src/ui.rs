use crate::{
    model::{SourceState, UsageStats},
    remote::{RemoteStatus, RemoteView},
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
mod usage_chart;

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

    let (local_area, remote_area) = left_rects(columns[0], system, remote);
    let plot_rows = local_area.height.saturating_sub(resources::chrome_rows(
        local_area.width,
        system.cores.len(),
        system.error.is_some(),
    ));
    resources::draw_system(frame, local_area, system, plot_rows);
    if let Some(remote_area) = remote_area {
        resources::draw_remote(frame, remote_area, remote, plot_rows);
    }

    let inner_probe = Rect::new(
        right.x + 1,
        right.y + 1,
        right.width.saturating_sub(2),
        u16::MAX,
    );
    let full_lines = token_panel_lines(usage, inner_probe);
    let needed = full_lines.len().min(u16::MAX as usize) as u16;
    let (token_area, bottom) = right_rects(right, needed);
    let token_inner = panel(frame, token_area, " 本地消耗 · Token ");
    let lines = if full_lines.len() <= usize::from(token_inner.height) {
        full_lines
    } else {
        token_panel_lines(usage, token_inner)
    };
    frame.render_widget(Paragraph::new(lines), token_inner);

    let network_now = std::time::Instant::now();
    let (trend_area, network_area, quota_area) = bottom.map_or((None, None, None), |area| {
        let rects = bottom_rects(area, usage, network, network_now);
        (rects.trend, rects.network, rects.quota)
    });
    if let Some(area) = trend_area {
        let inner = panel(frame, area, " Token 趋势 · 半小时 ");
        frame.render_widget(
            Paragraph::new(usage_chart::lines(
                usage,
                inner.width,
                inner.height as usize,
            )),
            inner,
        );
    }
    if let Some(area) = network_area {
        let title = format!(" AI 线路 · {}秒/次 连通5分钟 ", network.interval.as_secs());
        let inner = panel(frame, area, &title);
        frame.render_widget(
            Paragraph::new(network::grid_lines(network, inner.width, network_now)),
            inner,
        );
    }
    match quota_area {
        Some(area) => {
            let inner = quota::panel(frame, area, states, now);
            let mut rows = vec![];
            if trend_area.is_none() {
                // Without a dedicated panel the half-hour trend joins the quota
                // list's scroll instead of being hidden.
                rows.push(Line::styled(
                    "Token 趋势 · 半小时",
                    Style::default().fg(CYAN),
                ));
                rows.extend(usage_chart::lines(
                    usage,
                    inner.width,
                    (inner.height as usize).clamp(1, FALLBACK_TREND_HEIGHT),
                ));
                rows.push(Line::raw(""));
            }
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
/// below it. Use every body row, including an odd remainder. The renderer
/// shares the local plot budget with the remote host to keep both scales equal.
fn left_rects(area: Rect, system: &SystemStats, remote: &RemoteView) -> (Rect, Option<Rect>) {
    let local_chrome =
        resources::chrome_rows(area.width, system.cores.len(), system.error.is_some());
    let remote_capable = remote.configured && remote.has_data();
    let remote_notice =
        matches!(remote.status, RemoteStatus::Failed(_)) || remote.stats.error.is_some();
    let remote_chrome = resources::chrome_rows(area.width, remote.stats.cores.len(), remote_notice);
    let both = local_chrome
        .saturating_add(remote_chrome)
        .saturating_add(2 * resources::MIN_PLOT_ROWS);
    if remote_capable && area.height >= both {
        let plot = (area.height - local_chrome - remote_chrome) / 2;
        let local = local_chrome + plot;
        return (
            Rect::new(area.x, area.y, area.width, local),
            Some(Rect::new(
                area.x,
                area.y + local,
                area.width,
                area.height - local,
            )),
        );
    }
    if remote_capable && area.height >= MIN_LOCAL_HEIGHT * 2 {
        let local = area.height - MIN_LOCAL_HEIGHT;
        return (
            Rect::new(area.x, area.y, area.width, local),
            Some(Rect::new(
                area.x,
                area.y + local,
                area.width,
                MIN_LOCAL_HEIGHT,
            )),
        );
    }
    if !remote_capable && area.height >= MIN_LOCAL_HEIGHT + MIN_REMOTE_NOTICE_HEIGHT {
        let local = area.height - MIN_REMOTE_NOTICE_HEIGHT;
        return (
            Rect::new(area.x, area.y, area.width, local),
            Some(Rect::new(
                area.x,
                area.y + local,
                area.width,
                MIN_REMOTE_NOTICE_HEIGHT,
            )),
        );
    }
    (area, None)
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

/// The lower region: half-hour token trend above a two-column route grid that is
/// pinned to the bottom, with quotas beside both. Narrow or short regions
/// fall back to one scrolling list.
struct BottomRects {
    trend: Option<Rect>,
    network: Option<Rect>,
    quota: Option<Rect>,
}

fn bottom_rects(
    area: Rect,
    _usage: &UsageStats,
    network: &crate::network::NetworkState,
    now: std::time::Instant,
) -> BottomRects {
    if !network.enabled {
        return BottomRects {
            trend: None,
            network: None,
            quota: Some(area),
        };
    }
    if area.width >= NETWORK_NARROW + PANEL_GAP + QUOTA_MIN_WIDTH
        && area.height >= MIN_TREND_HEIGHT + 5
    {
        // Reserve the compact chart's 48 half-hour columns before tightening
        // quotas. Wider panes keep the usual quota width; narrower ones give
        // up quota decoration before falling back to a smaller time scale.
        // When the usual quota floor still leaves the trend short of its
        // fixed width, quotas stack into the narrow column the quota module
        // already supports instead of shrinking the chart to half its span.
        let trend_width = usage_chart::MIN_FIXED_INNER_WIDTH + 2;
        let quota_min = if area.width >= trend_width + PANEL_GAP + QUOTA_STACKED_MIN_WIDTH {
            QUOTA_STACKED_MIN_WIDTH
        } else {
            QUOTA_MIN_WIDTH
        };
        let quota_width = area
            .width
            .saturating_sub(PANEL_GAP + trend_width)
            .clamp(quota_min, QUOTA_PREFERRED_WIDTH);
        let network_width = area.width - PANEL_GAP - quota_width;
        let grid_width = network_width.saturating_sub(2);
        let network_rows = network::grid_lines(network, grid_width, now)
            .len()
            .saturating_add(2)
            .min(u16::MAX as usize) as u16;
        // The route grid is pinned to the bottom at its natural height; every
        // remaining row goes to the trend chart above it.
        let network_height = network_rows.min(area.height.saturating_sub(MIN_TREND_HEIGHT));
        let trend_height = area.height - network_height;
        if trend_height >= MIN_TREND_HEIGHT && network_height >= network_rows {
            let quota_width = area.width - network_width - PANEL_GAP;
            return BottomRects {
                trend: Some(Rect::new(area.x, area.y, network_width, trend_height)),
                network: Some(Rect::new(
                    area.x,
                    area.bottom() - network_height,
                    network_width,
                    network_height,
                )),
                quota: Some(Rect::new(
                    area.x + network_width + PANEL_GAP,
                    area.y,
                    quota_width,
                    area.height,
                )),
            };
        }
    }
    BottomRects {
        trend: None,
        network: None,
        quota: Some(area),
    }
}

/// Borders plus one summary row.
const MIN_TOKEN_HEIGHT: u16 = 3;
/// Minimum lower region for quotas and a scrolling route fallback.
const MIN_BOTTOM_HEIGHT: u16 = 8;
/// Borders plus peak, axis and labels.
const MIN_TREND_HEIGHT: u16 = 5;
/// Compact plot used when the trend shares the quota list's scroll.
const FALLBACK_TREND_HEIGHT: usize = 8;
/// Inner width 28: two rows per route in the scrolling fallback.
const NETWORK_NARROW: u16 = 30;
/// Usual quota width, including its borders and comfortable column spacing.
const QUOTA_PREFERRED_WIDTH: u16 = 26;
/// Compact quotas drop margins and use the actual field widths first.
const QUOTA_MIN_WIDTH: u16 = 19;
/// Borders plus the quota module's 11-column stacked inner width. Meters
/// stack to separate rows there, but values and reset times stay complete.
const QUOTA_STACKED_MIN_WIDTH: u16 = 13;
// Adjacent border cells keep their strokes one column apart. Reclaim the
// former empty gutter for the trend's independent Y-axis column.
const PANEL_GAP: u16 = 0;
/// Borders plus one notice row for a host that is not configured or has not
/// reported yet.
const MIN_REMOTE_NOTICE_HEIGHT: u16 = 3;
const MIN_LOCAL_HEIGHT: u16 = resources::MIN_LOCAL_HEIGHT;

/// Narrowest left resources panel: below this the core grid and meters
/// lose more than the right column gains.
const MIN_SIDEBAR_WIDTH: u16 = 32;

fn sidebar_width(width: u16) -> u16 {
    let desired = (width * 2 / 5)
        .clamp(28, 48)
        .min(width / 2)
        .saturating_sub(4);
    // The right column needs the fixed trend width plus a one-row quota
    // panel. Shrink the left panel toward its floor before quotas stack,
    // so the common ~105-column pane keeps both at full readability.
    let full_right = usage_chart::MIN_FIXED_INNER_WIDTH + 2 + QUOTA_MIN_WIDTH;
    if desired > MIN_SIDEBAR_WIDTH {
        desired
            .min(width.saturating_sub(full_right))
            .max(MIN_SIDEBAR_WIDTH)
    } else {
        desired
    }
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
    let line_count = lines.len();
    frame.render_widget(
        Paragraph::new(lines).scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
    let max = line_count.saturating_sub(inner.height as usize);
    if max > 0 {
        let mut bar = ScrollbarState::new(line_count)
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
