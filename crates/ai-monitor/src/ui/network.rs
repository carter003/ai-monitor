use super::{AMBER, GREEN, MUTED, RED, columns, truncate};
use crate::network::{NetworkState, ROUTES};
use ratatui::{style::Style, text::Line};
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

/// Render the route panel as `(header, blocks, footer)`.
///
/// `blocks[i]` holds route `i`'s data row plus its optional diagnostic note.
fn parts(
    state: &NetworkState,
    width: u16,
    now: Instant,
) -> (Vec<Line<'static>>, Vec<Vec<Line<'static>>>, Vec<Line<'static>>) {
    let width = width as usize;
    // Column contents and colors first: the layout needs every route's width.
    let mut cells = vec![];
    for (index, (name, _)) in ROUTES.iter().enumerate() {
        let name = *name;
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
        let connect = latency(probe.and_then(|p| p.connect));
        let response = latency(probe.and_then(|p| p.response));
        let rate = rate
            .map(|v| format!("{v:.1}%"))
            .unwrap_or_else(|| "采样中".into());
        cells.push((name, connect, response, rate, Style::default().fg(color)));
    }
    let max_columns = |pick: fn(&(&str, String, String, String, Style)) -> usize| {
        cells.iter().map(pick).max().unwrap_or(0)
    };
    let c0 = max_columns(|c| columns(c.0));
    let c1 = max_columns(|c| columns(&c.1)).max(4);
    let c2 = max_columns(|c| columns(&c.2)).max(4);
    let c3 = max_columns(|c| columns(&c.3)).max(6);
    let aligned = width >= 36 && width >= c0 + c1 + c2 + c3 + 3;
    let (gap0, gap1, gap2) = if aligned {
        let free = width - (c0 + c1 + c2 + c3);
        (
            " ".repeat(free / 3 + usize::from(free % 3 > 0)),
            " ".repeat(free / 3 + usize::from(free % 3 > 1)),
            " ".repeat(free / 3),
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
    for (index, (name, connect, response, rate, style)) in cells.into_iter().enumerate() {
        let mut block = vec![];
        if aligned {
            block.push(Line::styled(
                format!(
                    "{}{gap0}{}{gap1}{}{gap2}{}",
                    fit(name, c0, false),
                    fit(&connect, c1, true),
                    fit(&response, c2, true),
                    fit(&rate, c3, true),
                ),
                style,
            ));
        } else {
            let values = format!(
                "{connect:>6} {response:>7} {}{rate}",
                " ".repeat(7usize.saturating_sub(columns(&rate)))
            );
            if width >= 36 {
                block.push(Line::styled(format!("{name:<12}{values}"), style));
            } else if width >= 24 {
                block.push(Line::styled(name.to_string(), style));
                block.push(Line::styled(values, style));
            } else {
                block.push(Line::styled(truncate(name, width), style));
                for (label, value) in [("建连", connect), ("响应", response), ("连通率", rate)] {
                    let text = format!("{label} {value}");
                    if columns(&text) <= width {
                        block.push(Line::styled(text, style));
                    } else {
                        block.push(Line::styled(truncate(label, width), style));
                        // Never turn a clipped numeric reading into a different number.
                        block.push(Line::styled(
                            if columns(&value) <= width {
                                value
                            } else {
                                "—".into()
                            },
                            style,
                        ));
                    }
                }
            }
        }
        if let Some(note) = state
            .routes[index]
            .current
            .as_ref()
            .and_then(|p| p.note.as_deref())
        {
            block.push(Line::styled(truncate(note, width), style));
        }
        blocks.push(block);
    }

    let footer_text = format!("每{}秒探测 · 连通率近5分钟", state.interval.as_secs());
    let footer = if columns(&footer_text) <= width {
        vec![Line::styled(footer_text, Style::default().fg(MUTED))]
    } else {
        [
            format!("每{}秒探测", state.interval.as_secs()),
            "连通率近5分钟".into(),
        ]
        .into_iter()
        .map(|text| Line::styled(truncate(&text, width), Style::default().fg(MUTED)))
        .collect()
    };
    (header, blocks, footer)
}

pub(super) fn lines(state: &NetworkState, width: u16, now: Instant) -> Vec<Line<'static>> {
    let (header, blocks, footer) = parts(state, width, now);
    let mut rows = header;
    rows.extend(blocks.into_iter().flatten());
    rows.extend(footer);
    rows
}

/// Spread the routes over `height` rows: routes keep their order, adjacent
/// routes are split by a full-width rule, and the footer stays on the last row.
pub(super) fn fitted_lines(
    state: &NetworkState,
    width: u16,
    height: u16,
    now: Instant,
) -> Vec<Line<'static>> {
    let (header, blocks, footer) = parts(state, width, now);
    let content = header.len() + blocks.iter().map(Vec::len).sum::<usize>() + footer.len();
    let separators = blocks.len().saturating_sub(1);
    let gaps = blocks.len() + 1;
    let with_separators = height as usize >= content + separators;
    let required = content + if with_separators { separators } else { 0 };
    if (height as usize) < required {
        return lines(state, width, now);
    }
    let extra = height as usize - required;
    let (base, rem) = (extra / gaps, extra % gaps);
    let blank = |index: usize| (0..base + usize::from(index < rem)).map(|_| Line::raw(""));
    let rule = || Line::styled("─".repeat(width as usize), Style::default().fg(MUTED));
    let mut rows = header;
    rows.extend(blank(0));
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            if with_separators {
                rows.push(rule());
            }
            rows.extend(blank(index));
        }
        rows.extend(block.iter().cloned());
    }
    rows.extend(blank(blocks.len()));
    rows.extend(footer);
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
    use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};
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
            assert!(text.contains("连通率近5分钟"), "{width}x{height}: {text}");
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
    fn fitted_layout_spreads_routes_and_aligns_columns() {
        let now = Instant::now();
        let rows = fitted_lines(&sample(), 36, 18, now);
        assert_eq!(rows.len(), 18);
        let rules: Vec<_> = rows
            .iter()
            .filter(|row| row.to_string().starts_with('─'))
            .collect();
        assert_eq!(rules.len(), 3);
        for rule in &rules {
            assert_eq!(rule.to_string(), "─".repeat(36));
            assert_eq!(rule.style.fg, Some(MUTED));
        }
        let header_text = rows[0].to_string();
        for label in ["建连", "响应", "连通率"] {
            assert!(header_text.contains(label), "{header_text:?}");
        }
        assert!(rows[17].to_string().contains("每10秒探测 · 连通率近5分钟"));
        let ends = |row: &Line<'_>, needles: [&str; 3]| {
            needles.map(|needle| {
                let text = row.to_string();
                let index = text.find(needle).expect("column present");
                columns(&text[..index]) + columns(needle)
            })
        };
        // Right-aligned columns: every route ends each column on the header's column.
        let header = ends(&rows[0], ["建连", "响应", "连通率"]);
        for (index, row) in [3, 7, 11, 15].into_iter().map(|i| &rows[i]).enumerate() {
            let name = ROUTES[index].0;
            assert!(row.to_string().starts_with(name), "{row:?}");
            assert_eq!(row.width(), 36, "{row:?}");
            assert_eq!(ends(row, ["1220ms", "4580ms", "100.0%"]), header);
        }
        assert_eq!(rows[0].width(), 36);
    }
    #[test]
    fn fitted_layout_drops_separators_then_falls_back_to_compact() {
        let now = Instant::now();
        let count_rules = |rows: &[Line<'_>]| {
            rows.iter()
                .filter(|row| row.to_string().starts_with('─'))
                .count()
        };
        let rows = fitted_lines(&sample(), 36, 9, now);
        assert_eq!(rows.len(), 9);
        assert_eq!(count_rules(&rows), 3);
        let rows = fitted_lines(&sample(), 36, 8, now);
        assert_eq!(rows.len(), 8);
        assert_eq!(count_rules(&rows), 0);
        let rows = fitted_lines(&sample(), 36, 6, now);
        let compact = lines(&sample(), 36, now);
        assert_eq!(rows.len(), compact.len());
        for (row, expected) in rows.iter().zip(&compact) {
            assert_eq!(row.to_string(), expected.to_string());
            assert_eq!(row.style.fg, expected.style.fg);
        }
        let _ = fitted_lines(&sample(), 36, 1, now);
        let _ = fitted_lines(&sample(), 36, 0, now);
    }
}
