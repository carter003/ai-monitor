use super::*;
use crate::{
    model::{Card, FetchError, HalfHourUsage, Meter, ModelUsage, Source, UsageTotal},
    remote::{RemoteStatus, RemoteView},
};
use chrono::TimeZone;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
use std::time::{Duration, Instant};
fn draw(
    frame: &mut Frame,
    system: &SystemStats,
    states: &[SourceState],
    usage: &UsageStats,
    view: &mut View,
    now: i64,
) {
    super::draw(
        frame,
        system,
        states,
        usage,
        &crate::network::NetworkState::new(false, Duration::from_secs(10)),
        &remote_fixture(),
        view,
        now,
    );
}

/// A connected second host, so layout tests see the panel the operator sees.
fn remote_fixture() -> RemoteView {
    let mut view = RemoteView::new("debian-test".into(), true);
    view.apply(crate::remote::RemoteUpdate::Sample(Box::new(SystemStats {
        cpu: Some(12.5),
        cores: vec![20., 4., 9., 3.],
        memory_used: (4.8 * 1_073_741_824.) as u64,
        memory_total: (15.4 * 1_073_741_824.) as u64,
        swap_used: (2.2 * 1_073_741_824.) as u64,
        swap_total: (16.0 * 1_073_741_824.) as u64,
        disk_used: (12.3 * 1_073_741_824.) as u64,
        disk_total: (50.0 * 1_073_741_824.) as u64,
        network_rx_per_sec: Some(19.2 * 1024.),
        network_tx_per_sec: Some(8.3 * 1024.),
        disk_read_per_sec: Some(0.),
        disk_write_per_sec: Some(0.),
        load: "1.13  1.15  1.16".into(),
        cpu_history: [12.5, 3., 8., 40., 6., 2.].into_iter().collect(),
        error: None,
    })));
    view
}

pub(super) fn buffer_text(buffer: &Buffer) -> String {
    (0..buffer.area.height)
        .map(|y| {
            let mut row = String::new();
            let mut x = 0;
            while x < buffer.area.width {
                let symbol = buffer[(x, y)].symbol();
                row.push_str(symbol);
                x += columns(symbol).max(1) as u16;
            }
            row.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render(usage: &UsageStats, width: u16, height: u16) -> (String, View) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut view = View::default();
    terminal
        .draw(|frame| draw(frame, &SystemStats::default(), &[], usage, &mut view, 100))
        .unwrap();
    (buffer_text(terminal.backend().buffer()), view)
}

fn sample_usage() -> UsageStats {
    UsageStats {
        models: (0..6)
            .map(|index| ModelUsage {
                model: format!("provider/model-with-a-long-name-{index}"),
                input_total: 9_600_000,
                cache_read: 8_400_000,
                output: 400_000,
                reasoning: 120_000,
                cost: Some(3.5),
            })
            .collect(),
        half_hourly_24h: (0..48)
            .map(|index| HalfHourUsage {
                start_ms: chrono::Local
                    .with_ymd_and_hms(
                        2026,
                        12,
                        6,
                        u32::from(index / 2),
                        u32::from(index % 2 * 30),
                        0,
                    )
                    .single()
                    .unwrap()
                    .timestamp_millis(),
                hour: index / 2,
                minute: index % 2 * 30,
                tokens: if index == 24 {
                    96_000_000
                } else {
                    1_000_000u64 + u64::from(index) * 250_000
                },
            })
            .collect(),
        month_models: (0..10)
            .map(|index| ModelUsage {
                model: format!("provider/model-{index:02}"),
                input_total: (10 - index) * 100_000_000,
                cache_read: 0,
                output: 0,
                reasoning: 0,
                cost: Some(12.34 + index as f64),
            })
            .collect(),
        day_total: UsageTotal {
            tokens: 1_400_000,
            cost: 1.25,
        },
        week_total: UsageTotal {
            tokens: 4_200_000,
            cost: 6.8,
        },
        month_total: UsageTotal {
            tokens: 18_700_000_000,
            cost: 31.05,
        },
        all_total: UsageTotal {
            tokens: 126_300_000_000,
            cost: 318.62,
        },
        ..UsageStats::default()
    }
}

fn network_fixture() -> crate::network::NetworkState {
    let mut network = crate::network::NetworkState::new(true, Duration::from_secs(10));
    for route in 0..crate::network::ROUTES.len() {
        for _ in 0..3 {
            network.apply(crate::network::NetworkUpdate {
                route,
                at: Instant::now(),
                probe: crate::network::Probe {
                    connect: Some(Duration::from_millis(392)),
                    response: Some(Duration::from_millis(666)),
                    status: Some(200),
                    note: None,
                    retry_after: Duration::ZERO,
                },
            });
        }
    }
    network
}

fn relative_luminance((r, g, b): (u8, u8, u8)) -> f64 {
    let channel = |value: u8| {
        let value = f64::from(value) / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let hi = relative_luminance(a).max(relative_luminance(b));
    let lo = relative_luminance(a).min(relative_luminance(b));
    (hi + 0.05) / (lo + 0.05)
}

fn rgb(color: Color) -> (u8, u8, u8) {
    match color {
        Color::Rgb(r, g, b) => (r, g, b),
        other => panic!("expected RGB, got {other:?}"),
    }
}

#[test]
fn inks_clear_wcag_aa_on_a_white_terminal() {
    for color in [CYAN, MUTED, GREEN, AMBER, RED] {
        assert!(contrast(rgb(color), (255, 255, 255)) >= 4.5);
    }
}

#[test]
fn all_terminal_sizes_render_and_scrolling_is_bounded() {
    let states: Vec<_> = Source::ALL
        .into_iter()
        .map(|source| SourceState::new(source, Duration::from_secs(60)))
        .collect();
    for (width, height) in [
        (1, 1),
        (20, 10),
        (26, 12),
        (32, 24),
        (40, 40),
        (52, 48),
        (80, 24),
        (100, 30),
        (120, 40),
        (160, 50),
        (220, 70),
    ] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut view = View {
            scroll: usize::MAX,
            ..View::default()
        };
        terminal
            .draw(|f| {
                draw(
                    f,
                    &SystemStats::default(),
                    &states,
                    &sample_usage(),
                    &mut view,
                    100,
                )
            })
            .unwrap();
        if width >= 26 && height >= 12 {
            assert!(view.scroll <= view.max_scroll, "{width}x{height}");
        }
    }
}

fn quota_text(state: &SourceState, now: i64) -> String {
    quota::lines(std::slice::from_ref(state), 80, now)
        .iter()
        .map(Line::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn low_monthly_balance_and_reset_wait_are_visible() {
    let mut state = SourceState::new(Source::Go, Duration::from_secs(60));
    state.begin("a".into());
    state.finish(
        Ok(vec![Card {
            meters: vec![Meter::from_used("月", 98., Some(99), 0).unwrap()],
            ..Card::empty("OpenCode Go")
        }]),
        98,
        Instant::now(),
    );
    let text = quota_text(&state, 100);
    assert!(text.contains("2%"));
    assert!(text.contains("待刷新"));
    assert!(!text.contains("100%"));
}

#[test]
fn exhausted_weekly_source_shows_wait_instead_of_stale() {
    let mut state = SourceState::new(Source::Go, Duration::from_secs(60));
    state.begin("a".into());
    state.finish(
        Ok(vec![Card {
            meters: vec![Meter::from_used("周", 100., Some(100 + 2 * 86400), 1).unwrap()],
            ..Card::empty("Go")
        }]),
        100,
        Instant::now(),
    );
    let text = quota_text(&state, 100 + 300);
    assert!(text.contains("等1d 23h"));
    assert!(!text.contains("旧"));
}

#[test]
fn failed_manual_refresh_marks_held_data_stale() {
    let mut state = SourceState::new(Source::Go, Duration::from_secs(60));
    state.begin("a".into());
    state.finish(
        Ok(vec![Card {
            meters: vec![Meter::from_used("周", 100., Some(10000), 0).unwrap()],
            ..Card::empty("A")
        }]),
        100,
        Instant::now(),
    );
    state.finish(Err(FetchError::new("连接超时")), 200, Instant::now());
    assert!(quota_text(&state, 200).contains("旧"));
}

#[test]
fn configured_ten_minute_refresh_is_not_stale_after_two_minutes() {
    let mut state = SourceState::new(Source::Go, Duration::from_secs(600));
    state.begin("a".into());
    state.finish(
        Ok(vec![Card {
            meters: vec![Meter::from_used("周", 20., Some(10000), 0).unwrap()],
            ..Card::empty("Go")
        }]),
        100,
        Instant::now() + Duration::from_secs(600),
    );
    assert!(!quota_text(&state, 221).contains("旧"));
    assert!(!quota_text(&state, 1300).contains("旧"));
    assert!(quota_text(&state, 1301).contains("旧"));
    state.finish(Err(FetchError::new("连接超时")), 222, Instant::now());
    assert!(quota_text(&state, 222).contains("旧"));
}

#[test]
fn percentage_keeps_near_full_precision() {
    assert_eq!(percent(99.97, 0), "99.97%");
    assert_eq!(percent(100., 0), "100%");
    assert_eq!(percent(0., 0), "0%");
}

#[test]
fn percentage_keeps_official_decimal_places() {
    for (value, places, expected) in [
        (100., 1, "100.0%"),
        (68.8, 1, "68.8%"),
        (0., 1, "0.0%"),
        (67.24, 2, "67.24%"),
        (82., 0, "82%"),
    ] {
        assert_eq!(percent(value, places), expected);
    }
}

#[test]
fn footer_shows_version_at_bottom_right() {
    let (text, _) = render(&UsageStats::default(), 80, 24);
    let version = concat!("v", env!("CARGO_PKG_VERSION"));
    assert!(text.lines().last().unwrap().ends_with(version));
}

#[test]
fn the_readme_changelog_matches_the_crate_version() {
    let readme = include_str!("../../README.md");
    let expected = format!("## {} 更新", env!("CARGO_PKG_VERSION"));
    let first = readme
        .lines()
        .find(|line| line.starts_with("## ") && line.ends_with(" 更新"))
        .unwrap();
    assert_eq!(first.trim(), expected);
    assert!(readme.contains(concat!("`v", env!("CARGO_PKG_VERSION"), "`")));
}

#[test]
fn a_missing_database_says_so_instead_of_showing_zeros() {
    let usage = UsageStats {
        error: Some("unable to open database file".into()),
        ..sample_usage()
    };
    let (text, _) = render(&usage, 120, 40);
    assert!(text.contains("未连接 usage.db"));
    assert!(!text.contains("$0.00"));
    assert!(!text.contains("今日 Token"));
}

#[test]
fn fallback_half_hour_trend_stays_within_the_viewport() {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut view = View::default();
    terminal
        .draw(|frame| {
            draw(
                frame,
                &SystemStats::default(),
                &[],
                &sample_usage(),
                &mut view,
                100,
            )
        })
        .unwrap();
    assert!(
        view.max_scroll < 30,
        "fallback chart dominated the scroll: max_scroll={}",
        view.max_scroll
    );
    let text = buffer_text(terminal.backend().buffer());
    assert!(
        text.contains("峰值") || text.contains("Token 趋势"),
        "{text}"
    );
}

#[test]
fn the_total_survives_a_short_pane_without_a_double_frame() {
    let (text, _) = render(&sample_usage(), 80, 13);
    assert!(text.contains('累') && text.contains('计'), "{text}");
    assert!(text.contains("126.3B"), "{text}");
    assert!(text.contains("$1.25") && text.contains("$318.6"), "{text}");
    assert!(!text.contains('╔') && !text.contains('╚'));
    assert!(!text.contains("历史累计"), "{text}");
    let (wide, _) = render(&sample_usage(), 140, 13);
    assert!(wide.contains("126.3B") && wide.contains("$318.6"), "{wide}");
}

#[test]
fn the_lower_region_stays_fixed_when_the_quota_list_scrolls() {
    let usage = sample_usage();
    let states: Vec<_> = (0..30)
        .map(|_| SourceState::new(Source::Go, Duration::from_secs(60)))
        .collect();
    let network = crate::network::NetworkState::new(true, Duration::from_secs(10));
    let right = Rect::new(sidebar_width(160), 0, 160 - sidebar_width(160), 49);
    let needed = token_panel_lines(
        &usage,
        Rect::new(right.x + 1, right.y + 1, right.width - 2, u16::MAX),
    )
    .len() as u16;
    let (_, bottom) = right_rects(right, needed);
    let rects = bottom_rects(
        bottom.expect("lower region"),
        &usage,
        &network,
        Instant::now(),
    );
    let quota_area = rects.quota.expect("quota panel");

    let mut terminal = Terminal::new(TestBackend::new(160, 50)).unwrap();
    let mut view = View::default();
    terminal
        .draw(|f| {
            super::draw(
                f,
                &SystemStats::default(),
                &states,
                &usage,
                &network,
                &remote_fixture(),
                &mut view,
                100,
            )
        })
        .unwrap();
    let before = terminal.backend().buffer().clone();
    view.scroll = usize::MAX;
    terminal
        .draw(|f| {
            super::draw(
                f,
                &SystemStats::default(),
                &states,
                &usage,
                &network,
                &remote_fixture(),
                &mut view,
                100,
            )
        })
        .unwrap();
    let after = terminal.backend().buffer();
    let mut changed = 0;
    for y in 0..49 {
        for x in 0..160 {
            let inside_quota = x >= quota_area.x
                && x < quota_area.right()
                && y >= quota_area.y
                && y < quota_area.bottom();
            if inside_quota {
                changed += usize::from(before[(x, y)] != after[(x, y)]);
            } else {
                assert_eq!(before[(x, y)], after[(x, y)], "moved at {x},{y}");
            }
        }
    }
    assert!(changed > 0, "the quota list did not move");
    assert!(view.max_scroll > 0);
}

#[test]
fn the_ai_column_splits_a_trend_over_a_bottom_aligned_route_grid() {
    let usage = sample_usage();
    let network = network_fixture();
    let right = Rect::new(sidebar_width(120), 0, 120 - sidebar_width(120), 47);
    let needed = token_panel_lines(
        &usage,
        Rect::new(right.x + 1, right.y + 1, right.width - 2, u16::MAX),
    )
    .len() as u16;
    let (_, bottom) = right_rects(right, needed);
    let bottom = bottom.expect("lower region");
    let rects = bottom_rects(bottom, &usage, &network, Instant::now());
    let trend = rects.trend.expect("trend panel");
    let routes = rects.network.expect("route grid panel");
    let quota = rects.quota.expect("quota panel");
    // The route grid sits at the bottom at its natural height; the trend takes
    // every row above it.
    assert_eq!(routes.bottom(), bottom.bottom(), "{routes:?} vs {bottom:?}");
    assert_eq!(trend.height + routes.height, bottom.height);
    assert_eq!(trend.bottom(), routes.y);
    assert!(trend.height > routes.height, "{trend:?} {routes:?}");
    assert_eq!(routes.width, 54, "{routes:?}");
    assert_eq!(quota.width, 22, "{quota:?}");

    let mut terminal = Terminal::new(TestBackend::new(120, 48)).unwrap();
    let mut view = View::default();
    terminal
        .draw(|frame| {
            super::draw(
                frame,
                &SystemStats::default(),
                &[],
                &usage,
                &network,
                &remote_fixture(),
                &mut view,
                100,
            )
        })
        .unwrap();
    let text = buffer_text(terminal.backend().buffer());
    assert_eq!(text.matches("Token 趋势 · 半小时").count(), 1, "{text}");
    // The 24H model table is restored inside the token panel.
    assert_eq!(text.matches("模型用量 · 最近24小时").count(), 1, "{text}");
    let buffer = terminal.backend().buffer();
    let area_text = |area: Rect| {
        (area.y + 1..area.bottom() - 1)
            .map(|y| {
                let mut row = String::new();
                let mut x = area.x + 1;
                while x < area.right() - 1 {
                    let symbol = buffer[(x, y)].symbol();
                    row.push_str(symbol);
                    x += columns(symbol).max(1) as u16;
                }
                row.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let trend_text = area_text(trend);
    assert!(trend_text.contains("峰值 96.0M"), "{trend_text}");
    assert!(trend_text.contains('│'), "{trend_text}");
    let route_text = area_text(routes);
    let route_rows: Vec<_> = route_text.lines().collect();
    assert!(
        route_rows
            .iter()
            .any(|row| row.contains("Codex") && row.contains("OpenCode Go")),
        "{route_text}"
    );
    assert!(
        route_rows
            .iter()
            .any(|row| row.contains("SuperGrok") && row.contains("AGY")),
        "{route_text}"
    );
    // Cross rules separate the four routes like a table.
    assert!(route_text.contains('┼'), "{route_text}");
    assert!(route_text.contains('│'), "{route_text}");
    assert!(!area_text(quota).contains('━'), "{text}");
}

#[test]
fn the_full_day_keeps_48_columns_before_quotas_give_up_width() {
    let mut usage = sample_usage();
    for half_hour in &mut usage.half_hourly_24h {
        half_hour.tokens = 113_800_000;
    }
    let network = network_fixture();
    for (width, quota_width) in [
        (99, 13),
        (100, 14),
        (104, 18),
        (105, 19),
        (111, 19),
        (113, 19),
        (114, 19),
        (115, 19),
        (120, 22),
        (124, 26),
        (160, 26),
    ] {
        let right = Rect::new(sidebar_width(width), 0, width - sidebar_width(width), 47);
        let needed = token_panel_lines(
            &usage,
            Rect::new(right.x + 1, right.y + 1, right.width - 2, u16::MAX),
        )
        .len() as u16;
        let (_, bottom) = right_rects(right, needed);
        let bottom = bottom.expect("lower region");
        let rects = bottom_rects(bottom, &usage, &network, Instant::now());
        let trend = rects.trend.expect("trend panel");
        let quota = rects.quota.expect("quota panel");
        assert!(trend.width >= 54, "{width}: {trend:?}");
        assert_eq!(
            quota.x,
            trend.right(),
            "adjacent frames reclaim the gutter: {width}"
        );
        assert_eq!(quota.width, quota_width, "{width}: {quota:?}");
        assert_eq!(quota.bottom(), bottom.bottom(), "{width}");

        let mut terminal = Terminal::new(TestBackend::new(width, 48)).unwrap();
        let mut view = View::default();
        terminal
            .draw(|frame| {
                super::draw(
                    frame,
                    &SystemStats::default(),
                    &[],
                    &usage,
                    &network,
                    &remote_fixture(),
                    &mut view,
                    100,
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = buffer_text(buffer);
        assert!(
            text.contains("X10M") && text.contains("峰值 113.8M"),
            "{text}"
        );
        assert!(!text.contains("紧凑"), "full day must not shrink: {text}");
        assert_eq!(
            buffer[(quota.right() - 1, quota.y)].symbol(),
            "╮",
            "quota title must not overwrite the corner: {width}: {text}"
        );
        let data: Vec<_> = (trend.x + 1..trend.right() - 1)
            .filter(|&x| {
                let cell = &buffer[(x, trend.bottom() - 4)];
                cell.fg == CYAN && cell.symbol() == "│"
            })
            .collect();
        assert_eq!(data.len(), 48, "{width}: {text}");
        assert!(
            data.windows(2).all(|pair| pair[1] - pair[0] == 1),
            "{width}: {text}"
        );
        let labels: Vec<_> = ["00", "06", "12", "18", "24"]
            .into_iter()
            .map(|label| {
                (trend.x + 1..trend.right() - 2)
                    .find(|&x| {
                        let row = trend.bottom() - 2;
                        buffer[(x, row)].symbol() == &label[..1]
                            && buffer[(x + 1, row)].symbol() == &label[1..]
                    })
                    .unwrap_or_else(|| panic!("{width}: missing {label}: {text}"))
            })
            .collect();
        assert_eq!(labels[4] - labels[0], 48, "{width}: {text}");
        assert!(
            labels.windows(2).all(|pair| pair[1] - pair[0] == 12),
            "{width}: {text}"
        );
        let axis_y = trend.bottom() - 3;
        let y_axis = (trend.x + 1..trend.right() - 1)
            .find(|&x| buffer[(x, axis_y)].symbol() == "└")
            .expect("independent Y-axis");
        assert_eq!(data[0], y_axis + 1, "{width}: {text}");
        let hourly_ticks: Vec<_> = (trend.x + 1..trend.right() - 1)
            .filter(|&x| buffer[(x, axis_y)].symbol() == "┬")
            .collect();
        assert_eq!(hourly_ticks.len(), 25, "{width}: {text}");
        assert!(
            hourly_ticks.windows(2).all(|pair| pair[1] - pair[0] == 2),
            "{width}: {text}"
        );
        for index in 0..4 {
            assert_eq!(data[index * 12], labels[index] + 1, "{width}: {text}");
        }
    }
}

#[test]
fn the_panels_identify_local_usage_cloud_remaining_and_the_remote_host() {
    let (text, _) = render(&sample_usage(), 120, 40);
    for label in [
        "系统资源 · 已用",
        "AI 额度 · 剩余",
        "本地消耗 · Token",
        "最近24小时",
        "本月模型 · Token TOP 10",
        "debian-test · 系统资源 · 已用",
    ] {
        assert!(text.contains(label), "missing {label}: {text}");
    }
    // The monthly charts are gone; their titles must not come back.
    for gone in ["今日 Token", "本月 Token", "本月金额"] {
        assert!(!text.contains(gone), "unexpected {gone}: {text}");
    }
    assert!(!text.contains("Token (24H)"));
}

#[test]
fn the_remote_panel_shows_the_second_host_and_its_metrics() {
    let (text, _) = render(&sample_usage(), 120, 40);
    for value in [
        "4 逻辑核",
        "4.8/15.4 GiB",
        "2.2/16.0 GiB",
        "1.13",
        "CPU 核心",
        "CPU 趋势",
    ] {
        assert!(text.contains(value), "missing {value}: {text}");
    }
}

#[test]
fn a_twelve_row_terminal_keeps_local_cpu_and_memory_visible() {
    let local = SystemStats {
        cpu: Some(37.5),
        memory_used: 3 * 1_073_741_824,
        memory_total: 8 * 1_073_741_824,
        ..SystemStats::default()
    };
    let mut terminal = Terminal::new(TestBackend::new(120, 12)).unwrap();
    let mut view = View::default();
    terminal
        .draw(|frame| draw(frame, &local, &[], &UsageStats::default(), &mut view, 100))
        .unwrap();
    let text = buffer_text(terminal.backend().buffer());
    for value in ["CPU", "37.5%", "MEM", "3.0/8.0 GiB"] {
        assert!(text.contains(value), "missing local {value}: {text}");
    }
    assert!(!text.contains("debian-test"), "{text}");
}

#[test]
fn remote_space_is_reserved_only_after_all_local_metric_rows_fit() {
    let local = SystemStats {
        cpu: Some(37.5),
        cores: vec![0.; 192],
        memory_used: 3 * 1_073_741_824,
        memory_total: 8 * 1_073_741_824,
        load: "0.42  0.43  0.44".into(),
        ..SystemStats::default()
    };
    for height in [12, 16, 18, 19, 24] {
        let mut terminal = Terminal::new(TestBackend::new(120, height)).unwrap();
        let mut view = View::default();
        terminal
            .draw(|frame| draw(frame, &local, &[], &UsageStats::default(), &mut view, 100))
            .unwrap();
        let (local_area, remote_area) = left_rects(
            Rect::new(0, 0, sidebar_width(120), height - 1),
            &local,
            &remote_fixture(),
        );
        let text = buffer_text(terminal.backend().buffer());
        let local_text = text
            .lines()
            .take(local_area.height as usize)
            .collect::<Vec<_>>()
            .join("\n");
        for value in [
            "CPU",
            "37.5%",
            "MEM",
            "3.0/8.0 GiB",
            "SWP",
            "硬盘",
            "NET",
            "DSK",
            "0.42",
        ] {
            assert!(
                local_text.contains(value),
                "height {height} missing {value}: {local_text}"
            );
        }
        assert_eq!(remote_area.is_some(), height >= 19, "height {height}");
    }
}

#[test]
fn both_trend_graphs_share_one_height_and_a_fixed_scale() {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let local = SystemStats {
        cpu: Some(12.),
        cores: vec![5.; 12],
        cpu_history: std::iter::repeat_n(40., 44).collect(),
        ..SystemStats::default()
    };
    let remote = remote_fixture();
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut view = View::default();
    terminal
        .draw(|frame| {
            super::draw(
                frame,
                &local,
                &[],
                &sample_usage(),
                &crate::network::NetworkState::new(false, Duration::from_secs(10)),
                &remote,
                &mut view,
                100,
            )
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text = buffer_text(buffer);
    assert_eq!(text.matches("CPU 趋势").count(), 2, "{text}");
    assert_eq!(text.matches("0–100%").count(), 2, "{text}");
    let column = Rect::new(0, 0, sidebar_width(120), 39);
    let (local_area, remote_area) = left_rects(column, &local, &remote);
    let remote_area = remote_area.expect("remote panel");
    let local_plot =
        local_area.height - resources::chrome_rows(local_area.width, local.cores.len(), false);
    let remote_plot = remote_area.height
        - resources::chrome_rows(remote_area.width, remote.stats.cores.len(), false);
    // The odd remainder row goes to the remote panel; both render the
    // shared local plot budget, as the bar-row assertion proves below.
    assert!(
        remote_plot == local_plot || remote_plot == local_plot + 1,
        "{local_plot} vs {remote_plot}"
    );
    assert!(local_plot >= resources::MIN_PLOT_ROWS);
    let bar_rows = |area: Rect| {
        (area.y..area.bottom())
            .filter(|y| {
                (area.x..area.right())
                    .any(|x| BARS.contains(&buffer[(x, *y)].symbol().chars().next().unwrap()))
            })
            .count()
    };
    // Both hosts peak at 40%, so both graphs fill the same number of rows.
    assert_eq!(bar_rows(local_area), bar_rows(remote_area));
    assert!(bar_rows(local_area) >= 2);
}

#[test]
fn system_and_ai_borders_align_at_odd_even_and_tall_heights() {
    let local = SystemStats {
        cpu: Some(40.),
        cores: vec![5.; 12],
        cpu_history: std::iter::repeat_n(40., 44).collect(),
        ..SystemStats::default()
    };
    let remote = remote_fixture();
    let network = network_fixture();
    for height in [40, 41, 48, 49, 80, 81] {
        let mut terminal = Terminal::new(TestBackend::new(120, height)).unwrap();
        terminal
            .draw(|frame| {
                super::draw(
                    frame,
                    &local,
                    &[],
                    &sample_usage(),
                    &network,
                    &remote,
                    &mut View::default(),
                    100,
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let sidebar = sidebar_width(120);
        assert_eq!(buffer[(0, 0)].symbol(), "╭", "height={height}");
        assert_eq!(buffer[(sidebar, 0)].symbol(), "╭", "height={height}");
        assert_eq!(buffer[(0, height - 2)].symbol(), "╰", "height={height}");
        assert_eq!(
            buffer[(sidebar - 1, height - 2)].symbol(),
            "╯",
            "height={height}"
        );
        assert_eq!(buffer[(119, height - 2)].symbol(), "╯", "height={height}");

        let (local_area, remote_area) =
            left_rects(Rect::new(0, 0, sidebar, height - 1), &local, &remote);
        let plot_height = |area: Rect| {
            let row_contains = |y, needle: &str| {
                let row: String = (area.x..area.right())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect();
                row.contains(needle)
            };
            // CJK continuation cells are spaces in the buffer. Use the ASCII
            // heading prefix and footer scale to measure the actual plot.
            let title = (area.y..area.bottom())
                .find(|&y| row_contains(y, "CPU ") && row_contains(y, "峰"))
                .unwrap_or_else(|| panic!("missing history at {height}: {}", buffer_text(buffer)));
            let footer = (title + 1..area.bottom())
                .find(|&y| row_contains(y, "0–100%"))
                .unwrap();
            assert_eq!(footer, area.bottom() - 2, "height={height}");
            footer - title - 1
        };
        let local_plot = plot_height(local_area);
        let remote_plot = plot_height(remote_area.unwrap());
        assert_eq!(local_plot, remote_plot, "height={height}");
        assert!((resources::MIN_PLOT_ROWS..=resources::MAX_PLOT_ROWS).contains(&local_plot));
    }
}

#[test]
fn an_unconfigured_remote_host_says_how_to_enable_it() {
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut view = View::default();
    let remote = RemoteView::new(String::new(), false);
    terminal
        .draw(|frame| {
            super::draw(
                frame,
                &SystemStats::default(),
                &[],
                &sample_usage(),
                &crate::network::NetworkState::new(false, Duration::from_secs(10)),
                &remote,
                &mut view,
                100,
            )
        })
        .unwrap();
    let text = buffer_text(terminal.backend().buffer());
    assert!(text.contains("未配置"), "{text}");
    assert!(text.contains("remote_ssh_target"), "{text}");
}

#[test]
fn a_failed_remote_host_keeps_its_last_numbers_and_says_why() {
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut view = View::default();
    let mut remote = remote_fixture();
    remote.apply(crate::remote::RemoteUpdate::Status(RemoteStatus::Failed(
        "SSH：Permission denied".into(),
    )));
    terminal
        .draw(|frame| {
            super::draw(
                frame,
                &SystemStats::default(),
                &[],
                &sample_usage(),
                &crate::network::NetworkState::new(false, Duration::from_secs(10)),
                &remote,
                &mut view,
                100,
            )
        })
        .unwrap();
    let text = buffer_text(terminal.backend().buffer());
    assert!(text.contains("连接失败"), "{text}");
    assert!(text.contains("Permission denied"), "{text}");
    assert!(text.contains("4.8/15.4 GiB"), "{text}");
}

#[test]
fn the_layout_splits_system_left_and_ai_right() {
    let mut terminal = Terminal::new(TestBackend::new(115, 48)).unwrap();
    let mut view = View::default();
    terminal
        .draw(|frame| {
            super::draw(
                frame,
                &SystemStats::default(),
                &[],
                &sample_usage(),
                &crate::network::NetworkState::new(true, Duration::from_secs(10)),
                &remote_fixture(),
                &mut view,
                100,
            )
        })
        .unwrap();
    let text = buffer_text(terminal.backend().buffer());
    for label in [
        "系统资源 · 已用",
        "debian-test · 系统资源 · 已用",
        "本地消耗 · Token",
        "AI 线路",
        "AI 额度 · 剩余",
        "硬盘",
    ] {
        assert!(text.contains(label), "missing {label}: {text}");
    }
    // Both the 24H and monthly model tables share the same column format.
    assert_eq!(text.matches("IN(缓存)").count(), 2, "{text}");
    assert_eq!(text.matches("THINK").count(), 2, "{text}");
    // The five periods share two rows: vertical labels beside token/money.
    let rows: Vec<_> = text.lines().collect();
    let summary = rows
        .iter()
        .find(|row| row.contains("1.4M"))
        .unwrap_or_else(|| panic!("no summary row: {text}"));
    for label in ["当", "本", "累", "平"] {
        assert!(summary.contains(label), "missing {label}: {summary}");
    }
    let money = rows
        .iter()
        .find(|row| row.contains("$1.25"))
        .unwrap_or_else(|| panic!("no money row: {text}"));
    for label in ["日", "周", "月", "计", "均", "天"] {
        assert!(money.contains(label), "missing {label}: {money}");
    }
}

#[test]
fn the_left_column_gives_way_to_the_ai_side() {
    for (width, expected) in [
        (80, 28),
        (99, 32),
        (100, 32),
        (105, 32),
        (110, 37),
        (115, 42),
        (120, 44),
        (140, 44),
        (160, 44),
    ] {
        assert_eq!(sidebar_width(width), expected, "width={width}");
    }
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut view = View::default();
    terminal
        .draw(|frame| {
            super::draw(
                frame,
                &SystemStats::default(),
                &[],
                &sample_usage(),
                &crate::network::NetworkState::new(false, Duration::from_secs(10)),
                &remote_fixture(),
                &mut view,
                100,
            )
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(43, 0)].symbol(), "╮");
    assert_eq!(buffer[(44, 0)].symbol(), "╭");
    let text = buffer_text(buffer);
    assert!(text.contains("$1.25"), "{text}");
}

#[test]
fn footer_hints_expose_clickable_regions_that_match_their_text() {
    let (text, view) = render(&sample_usage(), 80, 24);
    let footer = text.lines().last().unwrap();
    assert!(!view.footer_hits.is_empty());
    for (first, last, action) in &view.footer_hits {
        assert!(first <= last);
        let slice: String = footer
            .chars()
            .skip(*first as usize)
            .take((last - first + 1) as usize)
            .collect();
        let expected = match action {
            FooterAction::Refresh => "r",
            FooterAction::ScrollUp => "↑",
            FooterAction::ScrollDown => "↓",
        };
        assert!(slice.contains(expected));
    }
    assert!(!footer.contains("t 切换"));
}

#[test]
fn clicking_the_footer_refresh_region_works_on_a_narrow_pane() {
    for width in [40, 80] {
        let (_, view) = render(&sample_usage(), width, 24);
        assert!(
            view.footer_hits
                .iter()
                .any(|(_, _, action)| *action == FooterAction::Refresh)
        );
    }
}

#[test]
fn a_too_small_frame_clears_stale_mouse_regions() {
    let mut terminal = Terminal::new(TestBackend::new(10, 5)).unwrap();
    let mut view = View {
        footer_hits: vec![(1, 3, FooterAction::Refresh)],
        footer_row: Some(23),
        body: Some(Rect::new(0, 0, 80, 23)),
        ..View::default()
    };
    terminal
        .draw(|f| {
            draw(
                f,
                &SystemStats::default(),
                &[],
                &sample_usage(),
                &mut view,
                100,
            )
        })
        .unwrap();
    assert!(view.footer_hits.is_empty());
    assert!(view.footer_row.is_none());
    assert!(view.body.is_none());
}

#[test]
fn truncate_and_padding_support_wide_and_combining_characters() {
    assert_eq!(truncate("short", 10), "short");
    assert_eq!(truncate("deepseek/deepseek-v4-flash", 12), "deepseek/de…");
    assert_eq!(truncate("abcdef", 0), "");
    assert_eq!(columns("智谱-GLM"), 8);
    assert_eq!(truncate("智谱-GLM", 8), "智谱-GLM");
    assert_eq!(truncate("智谱-GLM", 5), "智谱…");
    assert_eq!(truncate("智谱-GLM", 4), "智…");
    assert_eq!(columns("e\u{301}"), 1);
    assert!(columns(&truncate("智谱-e\u{301}-GLM", 8)) <= 8);
}

#[test]
fn layout_preview_fixtures() {
    for (width, height) in [(80, 24), (120, 40), (160, 50)] {
        let (text, _) = render(&sample_usage(), width, height);
        println!("RATATUI BUFFER {width}x{height}\n{text}\nEND BUFFER");
    }
    let mut terminal = Terminal::new(TestBackend::new(120, 48)).unwrap();
    let mut view = View::default();
    let network = network_fixture();
    terminal
        .draw(|frame| {
            super::draw(
                frame,
                &SystemStats::default(),
                &[],
                &sample_usage(),
                &network,
                &remote_fixture(),
                &mut view,
                100,
            )
        })
        .unwrap();
    println!(
        "RATATUI BUFFER 120x48\n{}\nEND BUFFER",
        buffer_text(terminal.backend().buffer())
    );
    resources::print_preview_fixtures();
    quota::print_preview_fixtures();
}
