use super::{AMBER, GREEN, MUTED, RED, columns, truncate};
use crate::network::{NetworkState, ROUTES};
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use std::time::{Duration, Instant};

fn latency(value: Option<Duration>) -> String {
    value
        .map(|v| format!("{}ms", v.as_millis()))
        .unwrap_or_else(|| "—".into())
}

/// Pad `text` to `width` display columns, never truncating it.
fn fit(text: &str, width: usize, right: bool) -> String {
    let pad = " ".repeat(width.saturating_sub(columns(text)));
    if right {
        format!("{pad}{text}")
    } else {
        format!("{text}{pad}")
    }
}

/// One route's readings, shared by the scrolling list and the tight grid.
struct Cell {
    name: &'static str,
    connect: String,
    response: String,
    rate: String,
    note: Option<String>,
    style: Style,
    connect_style: Style,
}

/// Connect latency: ≤200ms green, 201–500ms amber, >500ms red.
fn connect_style(connect: Option<Duration>, cell: Style) -> Style {
    match connect.map(|value| value.as_millis()) {
        Some(ms) if ms <= 200 => Style::default().fg(GREEN),
        Some(ms) if ms <= 500 => Style::default().fg(AMBER),
        Some(_) => Style::default().fg(RED),
        None => cell,
    }
}

fn cells(state: &NetworkState, now: Instant) -> Vec<Cell> {
    ROUTES
        .iter()
        .enumerate()
        .map(|(index, (name, _))| {
            let route = &state.routes[index];
            let probe = route.current.as_ref();
            let rate = route.rate(now);
            let color = match probe {
                None => MUTED,
                Some(p) if p.status.is_none() => RED,
                Some(p)
                    if p.note.is_some()
                        || p.response.is_some_and(|v| v > Duration::from_millis(1500))
                        || rate.is_some_and(|v| v < 99.) =>
                {
                    AMBER
                }
                _ => GREEN,
            };
            let style = Style::default().fg(color);
            Cell {
                name,
                connect: latency(probe.and_then(|p| p.connect)),
                response: latency(probe.and_then(|p| p.response)),
                rate: rate
                    .map(|v| format!("{v:.1}%"))
                    .unwrap_or_else(|| "采样中".into()),
                note: probe.and_then(|p| p.note.clone()),
                style,
                connect_style: connect_style(probe.and_then(|p| p.connect), style),
            }
        })
        .collect()
}

fn footer(state: &NetworkState, width: usize) -> Vec<Line<'static>> {
    let footer_text = format!("每{}秒探测 · 连通率近5分钟", state.interval.as_secs());
    if columns(&footer_text) <= width {
        vec![Line::styled(footer_text, Style::default().fg(MUTED))]
    } else {
        [
            format!("每{}秒探测", state.interval.as_secs()),
            "连通率近5分钟".into(),
        ]
        .into_iter()
        .map(|text| Line::styled(truncate(&text, width), Style::default().fg(MUTED)))
        .collect()
    }
}

/// Render the route panel as `(header, blocks, footer)`.
///
/// `blocks[i]` holds route `i`'s data row plus its optional diagnostic note.
fn parts(
    state: &NetworkState,
    width: u16,
    now: Instant,
) -> (
    Vec<Line<'static>>,
    Vec<Vec<Line<'static>>>,
    Vec<Line<'static>>,
) {
    let width = width as usize;
    let cells = cells(state, now);
    let max_columns = |pick: fn(&Cell) -> usize| cells.iter().map(pick).max().unwrap_or(0);
    let c0 = max_columns(|c| columns(c.name));
    let c1 = max_columns(|c| columns(&c.connect)).max(4);
    let c2 = max_columns(|c| columns(&c.response)).max(4);
    let c3 = max_columns(|c| columns(&c.rate)).max(6);
    let aligned = width >= 36 && width >= c0 + c1 + c2 + c3 + 3;
    let (gap0, gap1, gap2) = if aligned {
        let free = width - (c0 + c1 + c2 + c3);
        let base = free / 3;
        let extra = free % 3;
        (
            " ".repeat(base + usize::from(extra > 0)),
            " ".repeat(base + usize::from(extra > 1)),
            " ".repeat(base),
        )
    } else {
        (String::new(), String::new(), String::new())
    };

    let mut header = vec![];
    if width >= 24 {
        header.push(Line::styled(
            if aligned {
                format!(
                    "{}{gap0}{}{gap1}{}{gap2}{}",
                    fit("", c0, false),
                    fit("建连", c1, true),
                    fit("响应", c2, true),
                    fit("连通率", c3, true),
                )
            } else if width >= 36 {
                "              建连    响应   连通率".into()
            } else {
                "   建连    响应   连通率".into()
            },
            Style::default().fg(MUTED),
        ));
    }

    let mut blocks = vec![];
    for Cell {
        name,
        connect,
        response,
        rate,
        note,
        style,
        connect_style,
    } in cells
    {
        let mut block = vec![];
        if aligned {
            block.push(
                Line::from(vec![
                    Span::styled(fit(name, c0, false), style),
                    Span::raw(gap0.clone()),
                    Span::styled(fit(&connect, c1, true), connect_style),
                    Span::raw(gap1.clone()),
                    Span::styled(fit(&response, c2, true), style),
                    Span::raw(gap2.clone()),
                    Span::styled(fit(&rate, c3, true), style),
                ])
                .style(style),
            );
        } else {
            let values_tail = format!(
                " {response:>7} {}{rate}",
                " ".repeat(7usize.saturating_sub(columns(&rate)))
            );
            if width >= 36 {
                block.push(
                    Line::from(vec![
                        Span::styled(format!("{name:<12}"), style),
                        Span::styled(format!("{connect:>6}"), connect_style),
                        Span::styled(values_tail, style),
                    ])
                    .style(style),
                );
            } else if width >= 24 {
                block.push(Line::styled(name.to_string(), style));
                block.push(
                    Line::from(vec![
                        Span::styled(format!("{connect:>6}"), connect_style),
                        Span::styled(values_tail, style),
                    ])
                    .style(style),
                );
            } else {
                block.push(Line::styled(truncate(name, width), style));
                for (label, value, value_style) in [
                    ("建连", connect, connect_style),
                    ("响应", response, style),
                    ("连通率", rate, style),
                ] {
                    let text = format!("{label} {value}");
                    if columns(&text) <= width {
                        block.push(
                            Line::from(vec![
                                Span::styled(format!("{label} "), style),
                                Span::styled(value, value_style),
                            ])
                            .style(style),
                        );
                    } else {
                        block.push(Line::styled(truncate(label, width), style));
                        // Never turn a clipped numeric reading into a different number.
                        block.push(Line::styled(
                            if columns(&value) <= width {
                                value
                            } else {
                                "—".into()
                            },
                            value_style,
                        ));
                    }
                }
            }
        }
        if let Some(note) = note {
            block.push(Line::styled(truncate(&note, width), style));
        }
        blocks.push(block);
    }

    (header, blocks, footer(state, width))
}

pub(super) fn lines(state: &NetworkState, width: u16, now: Instant) -> Vec<Line<'static>> {
    let (header, blocks, footer) = parts(state, width, now);
    let mut rows = header;
    rows.extend(blocks.into_iter().flatten());
    rows.extend(footer);
    rows
}

/// Four routes in a two-column table with cross-rule separators. Diagnostics
/// never lose text; numeric readings are never clipped.
pub(super) fn grid_lines(state: &NetworkState, width: u16, now: Instant) -> Vec<Line<'static>> {
    if width < 24 {
        return lines(state, width, now);
    }
    let cells = cells(state, now);
    let ws = width as usize;
    // One column for the vertical rule; the rest splits between two cells,
    // each with one column of padding on either side of the text.
    let gutter = 1usize;
    let left_col = (ws - 1) / 2;
    let right_col = ws - 1 - left_col;
    let left_inner = left_col.saturating_sub(2 * gutter);
    let right_inner = right_col.saturating_sub(2 * gutter);
    let muted = Style::default().fg(MUTED);

    let block = |cell: &Cell, col_width: usize| {
        let mut rows = Vec::new();
        let name_width = columns(cell.name);
        let rate_width = columns(&cell.rate);
        // Keep the rate unclipped. When the name and rate cannot share the
        // column with a gap, put the rate on the next row.
        if rate_width <= col_width && name_width + 1 + rate_width <= col_width {
            rows.push(Line::styled(
                format!(
                    "{}{}",
                    fit(cell.name, col_width - rate_width, false),
                    cell.rate
                ),
                cell.style,
            ));
        } else {
            rows.push(Line::styled(
                if name_width <= col_width {
                    cell.name.to_string()
                } else {
                    truncate(cell.name, col_width)
                },
                cell.style,
            ));
            if !cell.rate.is_empty() {
                rows.push(Line::styled(
                    if rate_width <= col_width {
                        fit(&cell.rate, col_width, true)
                    } else {
                        cell.rate.clone()
                    },
                    cell.style,
                ));
            }
        }
        let together = format!("连 {} 响 {}", cell.connect, cell.response);
        if columns(&together) <= col_width {
            rows.push(
                Line::from(vec![
                    Span::styled("连 ".to_string(), cell.style),
                    Span::styled(cell.connect.clone(), cell.connect_style),
                    Span::styled(" 响 ".to_string(), cell.style),
                    Span::styled(cell.response.clone(), cell.style),
                ])
                .style(cell.style),
            );
        } else {
            rows.push(
                Line::from(vec![
                    Span::styled("连 ".to_string(), cell.style),
                    Span::styled(cell.connect.clone(), cell.connect_style),
                ])
                .style(cell.style),
            );
            rows.push(Line::styled(format!("响 {}", cell.response), cell.style));
        }
        if let Some(note) = &cell.note {
            rows.push(Line::styled(truncate(note, col_width), cell.style));
        }
        rows
    };

    // Each data row: [pad | left text (padded) | pad | │ | pad | right text | pad]
    let row_with_rule =
        |lhs: Option<&Line<'static>>, rhs: Option<&Line<'static>>| -> Line<'static> {
            let mut spans: Vec<Span<'static>> = Vec::new();
            spans.push(Span::raw(" ".repeat(gutter)));
            if let Some(line) = lhs {
                for span in &line.spans {
                    spans.push(Span::styled(span.content.clone(), span.style));
                }
                let used = columns(&line.to_string());
                spans.push(Span::raw(" ".repeat(left_inner.saturating_sub(used))));
            } else {
                spans.push(Span::raw(" ".repeat(left_inner)));
            }
            spans.push(Span::raw(" ".repeat(gutter)));
            spans.push(Span::styled("│".to_string(), muted));
            spans.push(Span::raw(" ".repeat(gutter)));
            if let Some(line) = rhs {
                for span in &line.spans {
                    spans.push(Span::styled(span.content.clone(), span.style));
                }
                let used = columns(&line.to_string());
                spans.push(Span::raw(" ".repeat(right_inner.saturating_sub(used))));
            } else {
                spans.push(Span::raw(" ".repeat(right_inner)));
            }
            spans.push(Span::raw(" ".repeat(gutter)));
            Line::from(spans)
        };

    let mut rule = "─".repeat(left_col);
    rule.push('┼');
    rule.push_str(&"─".repeat(right_col));
    let cross = Line::styled(rule, muted);

    let mut rows = Vec::new();
    for (group_index, group) in cells.chunks(2).enumerate() {
        if group_index > 0 {
            rows.push(cross.clone());
        }
        let lhs = block(&group[0], left_inner);
        let rhs = group.get(1).map(|cell| block(cell, right_inner));
        let height = lhs.len().max(rhs.as_ref().map_or(0, Vec::len));
        for index in 0..height {
            rows.push(row_with_rule(
                lhs.get(index),
                rhs.as_ref().and_then(|r| r.get(index)),
            ));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Card, Source, SourceState, UsageStats},
        network::{NetworkUpdate, Probe},
        system::SystemStats,
        ui::{self, View},
    };
    use ratatui::{Terminal, backend::TestBackend, style::Color, widgets::Paragraph};
    fn sample() -> NetworkState {
        let mut state = NetworkState::new(true, Duration::from_secs(10));
        for route in 0..ROUTES.len() {
            for _ in 0..3 {
                state.apply(NetworkUpdate {
                    route,
                    at: Instant::now(),
                    probe: Probe {
                        connect: Some(Duration::from_millis(1220)),
                        response: Some(Duration::from_millis(4580)),
                        status: Some(200),
                        note: None,
                        retry_after: Duration::ZERO,
                    },
                });
            }
        }
        state
    }
    #[test]
    fn widths_and_chinese_never_clip_numeric_readings() {
        let state = sample();
        for width in 1..=80 {
            let rows = lines(&state, width, Instant::now());
            assert!(
                rows.iter().all(|row| row.width() <= width as usize),
                "width={width}: {rows:?}"
            );
            let mut terminal = Terminal::new(TestBackend::new(width, rows.len() as u16)).unwrap();
            terminal
                .draw(|f| f.render_widget(Paragraph::new(rows.clone()), f.area()))
                .unwrap();
            if width >= 13 {
                let text = format!("{:?}", terminal.backend().buffer());
                assert!(text.contains("1220ms"));
                assert!(text.contains("4580ms"));
                assert!(text.contains("100.0%"));
            }
        }
    }
    #[test]
    fn route_panels_keep_every_narrow_row_and_diagnostic() {
        let mut state = sample();
        for (index, route) in state.routes.iter_mut().enumerate() {
            route.current.as_mut().unwrap().note = Some(format!("diagnostic-{index}"));
        }
        for (width, height) in [(52, 60), (110, 30)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut view = View::default();
            terminal
                .draw(|frame| {
                    ui::draw(
                        frame,
                        &SystemStats::default(),
                        &[],
                        &UsageStats::default(),
                        &state,
                        &crate::remote::RemoteView::new(String::new(), false),
                        &mut view,
                        100,
                    )
                })
                .unwrap();
            let text = crate::ui::tests::buffer_text(terminal.backend().buffer());
            for (index, (name, _)) in ROUTES.iter().enumerate() {
                assert!(
                    text.contains(name),
                    "{width}x{height} missing {name}: {text}"
                );
                let diagnostic = format!("diagnostic-{index}");
                assert!(text.contains(&diagnostic), "{width}x{height}: {text}");
            }
            assert_eq!(text.matches("4580ms").count(), ROUTES.len(), "{text}");
            assert!(text.contains("5分钟"), "{width}x{height}: {text}");
        }
    }
    #[test]
    fn short_route_panels_keep_all_routes_reachable_by_scrolling() {
        let mut state = sample();
        for (index, route) in state.routes.iter_mut().enumerate() {
            route.current.as_mut().unwrap().note = Some(format!("note-{index}"));
        }
        let mut quota = SourceState::new(Source::Go, Duration::from_secs(60));
        quota.fetched_at = Some(100);
        quota.refreshing = false;
        quota.cards = vec![Card {
            title: "quota-end".into(),
            meters: vec![],
            balance: None,
            note: None,
        }];
        for (width, height) in [(26, 12), (80, 24), (110, 18), (160, 18)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut view = View::default();
            let mut seen = String::new();
            loop {
                terminal
                    .draw(|frame| {
                        ui::draw(
                            frame,
                            &SystemStats::default(),
                            std::slice::from_ref(&quota),
                            &UsageStats::default(),
                            &state,
                            &crate::remote::RemoteView::new(String::new(), false),
                            &mut view,
                            100,
                        )
                    })
                    .unwrap();
                seen.push_str(&crate::ui::tests::buffer_text(terminal.backend().buffer()));
                seen.push('\n');
                if view.scroll == view.max_scroll {
                    break;
                }
                view.scroll += 1;
            }
            for (index, (name, _)) in ROUTES.iter().enumerate() {
                assert!(
                    seen.contains(name),
                    "{width}x{height} missing {name}: {seen}"
                );
                let diagnostic = format!("note-{index}");
                assert!(seen.contains(&diagnostic), "{width}x{height}: {seen}");
            }
            assert!(seen.contains("4580ms"), "{width}x{height}: {seen}");
            assert!(seen.contains("quota-end"), "{width}x{height}: {seen}");
        }
    }
    #[test]
    fn fixed_panel_and_short_scroll_fallback() {
        let state = sample();
        for (width, height) in [(120, 40), (80, 40), (40, 60), (26, 12)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut view = View::default();
            let render = |terminal: &mut Terminal<TestBackend>, view: &mut View| {
                terminal
                    .draw(|f| {
                        ui::draw(
                            f,
                            &SystemStats::default(),
                            &[],
                            &UsageStats::default(),
                            &state,
                            &crate::remote::RemoteView::new(String::new(), false),
                            view,
                            100,
                        )
                    })
                    .unwrap();
            };
            render(&mut terminal, &mut view);
            let text = format!("{:?}", terminal.backend().buffer());
            assert!(text.contains("AI 线路"), "{width}x{height}: {text}");
            if width >= 80 {
                for expected in ["SuperGrok", "AGY", "4580ms"] {
                    assert!(text.contains(expected), "{width}x{height}: {text}");
                }
            }
            view.scroll = usize::MAX;
            render(&mut terminal, &mut view);
            assert!(view.scroll <= view.max_scroll, "{width}x{height}");
        }
    }
    #[test]
    fn failures_show_no_old_latency_and_service_notes_are_visible() {
        let mut state = sample();
        state.apply(NetworkUpdate {
            route: 0,
            at: Instant::now(),
            probe: Probe {
                connect: None,
                response: None,
                status: None,
                note: Some("TLS失败".into()),
                retry_after: Duration::ZERO,
            },
        });
        let rows = lines(&state, 36, Instant::now());
        assert!(!rows[1].to_string().contains("1220ms"));
        assert!(rows[1].to_string().contains('—'));
        assert_eq!(rows[1].style.fg, Some(RED));
        assert!(rows.iter().any(|r| r.to_string().contains("TLS失败")));
        assert_eq!(rows[3].style.fg, Some(AMBER));
    }
    #[test]
    fn grid_layout_puts_two_routes_on_each_row() {
        let rows = grid_lines(&sample(), 43, Instant::now());
        // Two route rows per group plus one cross rule between them.
        assert_eq!(rows.len(), 5, "{rows:?}");
        assert!(
            rows.iter().all(|row| row.width() <= 43),
            "a row overflowed: {rows:?}"
        );
        let headings: Vec<_> = rows.iter().map(Line::to_string).collect();
        assert!(
            headings
                .iter()
                .any(|row| row.contains("Codex") && row.contains("OpenCode Go")),
            "{headings:?}"
        );
        assert!(
            headings
                .iter()
                .any(|row| row.contains("SuperGrok") && row.contains("AGY")),
            "{headings:?}"
        );
        let text = headings.join("\n");
        assert_eq!(text.matches("100.0%").count(), 4, "{text}");
        assert_eq!(text.matches("1220ms").count(), 4, "{text}");
        assert_eq!(text.matches("4580ms").count(), 4, "{text}");
        // Cross rule with vertical divider between the two columns.
        assert!(text.contains('┼'), "{text}");
        assert!(text.contains('│'), "{text}");
    }
    #[test]
    fn grid_layout_keeps_diagnostic_notes_inside_their_column() {
        let mut state = sample();
        for index in [0, 2] {
            state.routes[index].current.as_mut().unwrap().note = Some(format!("grid-note-{index}"));
        }
        let rows = grid_lines(&state, 43, Instant::now());
        // Two groups: 3 rows each (heading, values, note) + 1 cross rule = 7.
        assert_eq!(rows.len(), 7, "{rows:?}");
        assert!(
            rows.iter().all(|row| row.width() <= 43),
            "a row overflowed: {rows:?}"
        );
        let text = rows
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("grid-note-0"), "{text}");
        assert!(text.contains("grid-note-2"), "{text}");
    }

    #[test]
    fn grid_layout_keeps_right_hand_rows_when_the_left_block_is_shorter() {
        let mut state = sample();
        state.routes[1].current.as_mut().unwrap().note = Some("HTTP 429".into());
        let rows = grid_lines(&state, 42, Instant::now());
        let text = rows
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("HTTP 429"), "{text}");
        assert!(
            rows.iter().all(|row| row.width() <= 42),
            "a row overflowed: {rows:?}"
        );
    }

    #[test]
    fn grid_layout_fits_name_and_rate_in_a_narrow_column() {
        let mut state = sample();
        state.routes[1].current.as_mut().unwrap().note = Some("HTTP 429".into());
        for width in [28u16, 30, 42] {
            let rows = grid_lines(&state, width, Instant::now());
            assert!(
                rows.iter().all(|row| row.width() <= width as usize),
                "width={width}: {rows:?}"
            );
            let text = rows
                .iter()
                .map(Line::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(text.contains("OpenCode Go"), "{width}: {text}");
            assert!(text.contains("100.0%"), "{width}: {text}");
            assert!(text.contains("HTTP 429"), "{width}: {text}");
            assert_eq!(
                text.matches("4580ms").count(),
                ROUTES.len(),
                "{width}: {text}"
            );
        }
    }

    fn fg_of(rows: &[Line], needle: &str) -> Option<Color> {
        for row in rows {
            for span in &row.spans {
                if span.content.contains(needle) {
                    return span.style.fg.or(row.style.fg);
                }
            }
        }
        None
    }

    #[test]
    fn connect_latency_uses_band_colors() {
        let mut state = NetworkState::new(true, Duration::from_secs(10));
        for (route, ms) in [150u64, 200, 500, 800].into_iter().enumerate() {
            state.apply(NetworkUpdate {
                route,
                at: Instant::now(),
                probe: Probe {
                    connect: Some(Duration::from_millis(ms)),
                    response: Some(Duration::from_millis(100)),
                    status: Some(200),
                    note: None,
                    retry_after: Duration::ZERO,
                },
            });
        }
        let now = Instant::now();
        let rows = lines(&state, 36, now);
        assert_eq!(fg_of(&rows, "150ms"), Some(GREEN), "{rows:?}");
        assert_eq!(fg_of(&rows, "200ms"), Some(GREEN), "{rows:?}");
        assert_eq!(fg_of(&rows, "500ms"), Some(AMBER), "{rows:?}");
        assert_eq!(fg_of(&rows, "800ms"), Some(RED), "{rows:?}");
        let grid = grid_lines(&state, 42, now);
        assert_eq!(fg_of(&grid, "150ms"), Some(GREEN), "{grid:?}");
        assert_eq!(fg_of(&grid, "200ms"), Some(GREEN), "{grid:?}");
        assert_eq!(fg_of(&grid, "500ms"), Some(AMBER), "{grid:?}");
        assert_eq!(fg_of(&grid, "800ms"), Some(RED), "{grid:?}");
    }
}
