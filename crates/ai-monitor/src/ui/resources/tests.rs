use super::*;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

fn fixture() -> SystemStats {
    SystemStats {
        cpu: Some(3.4),
        cores: vec![9., 3., 4., 3., 5., 3., 5., 3., 2., 2., 3., 1.],
        memory_used: (6.7 * 1_073_741_824.) as u64,
        memory_total: (19.5 * 1_073_741_824.) as u64,
        swap_used: (0.4 * 1_073_741_824.) as u64,
        swap_total: 8 * 1_073_741_824,
        network_rx_per_sec: Some(22. * 1024.),
        network_tx_per_sec: Some(7. * 1024.),
        disk_read_per_sec: Some(0.),
        disk_write_per_sec: Some(187. * 1024.),
        load: "0.87  1.14  1.14".into(),
        cpu_history: [
            3, 4, 3, 3, 6, 9, 42, 15, 9, 6, 4, 3, 2, 3, 4, 5, 8, 11, 9, 6, 5, 8, 6, 4, 3, 5, 4, 3,
            4, 11, 4, 3, 10, 13, 16, 5, 4, 3, 5, 6, 3, 4, 3, 3,
        ]
        .into_iter()
        .map(f64::from)
        .collect(),
        ..SystemStats::default()
    }
}

fn render(stats: &SystemStats, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| draw_system(frame, frame.area(), stats, MAX_PLOT_ROWS))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn line(buffer: &Buffer, y: u16) -> String {
    let mut value = String::new();
    let mut x = 0;
    while x < buffer.area.width {
        let symbol = buffer[(x, y)].symbol();
        value.push_str(symbol);
        x += columns(symbol).max(1) as u16;
    }
    value
}

fn text_of(buffer: &Buffer) -> String {
    (0..buffer.area.height)
        .map(|y| line(buffer, y))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn normal_panel_matches_the_approved_groups_and_column_order() {
    let buffer = render(&fixture(), 48, 21);
    let text = text_of(&buffer);
    for value in [
        "12 逻辑核",
        "6.7/19.5 GiB",
        "34.4%",
        "0.4/8.0 GiB",
        "5.0%",
        "22.0 KiB/s",
        "7.0 KiB/s",
        "187 KiB/s",
        "0 B/s",
        "1m 0.87",
        "5m 1.14",
        "15m 1.14",
        "CPU 核心",
        "逐核占用",
        "CPU 趋势",
        "峰值 42.0%",
        "最近 44 次采样",
        "0–100%",
    ] {
        assert!(text.contains(value), "missing {value}:\n{text}");
    }
    for y in 1..=3 {
        assert_eq!(buffer[(45, y)].symbol(), "%");
        assert!(line(&buffer, y).contains('━'));
    }
    // Labels never overlay a colored gauge background.
    assert!(buffer.content.iter().all(|cell| cell.bg == Color::Reset));
    assert!(line(&buffer, 3).contains("SWP"));
    assert!(line(&buffer, 4).contains("硬盘"));
    assert!(line(&buffer, 5).contains("NET"));
    assert!(line(&buffer, 9).contains("01"));
    assert!(line(&buffer, 9).contains("07"));
    assert!(line(&buffer, 14).contains("06"));
    assert!(line(&buffer, 14).contains("12"));
    assert!(line(&buffer, 15).contains("CPU 趋势"));
    assert!(line(&buffer, 16).chars().all(|c| matches!(c, '│' | ' ')));
    assert!(line(&buffer, 17).contains('▂'));
    assert_eq!(buffer[(2, 17)].symbol(), "─");
    assert!(line(&buffer, 18).contains('▄'));
    assert!(line(&buffer, 18).contains('█'));
    assert!(line(&buffer, 19).contains("最近 44 次采样"));
}

#[test]
fn compact_panel_hides_history_before_dropping_cores() {
    let buffer = render(&fixture(), 32, 16);
    let text = text_of(&buffer);
    assert!(!text.contains("CPU 趋势"));
    assert!(text.contains("22.0K/s"));
    assert!(text.contains("7.0K/s"));
    assert!(text.contains("187K/s"));
    assert!(!text.contains("KiB/s"));
    assert!(text.contains("0.87 · 1.14 · 1.14"));
    for y in 1..=3 {
        assert!(!line(&buffer, y).contains('━'));
    }
    assert!(line(&buffer, 9).contains("01"));
    assert!(line(&buffer, 9).contains("07"));
    assert!(line(&buffer, 14).contains("06"));
    assert!(line(&buffer, 14).contains("12"));
    assert!(!text.contains("12/12"));
}

#[test]
fn rates_preserve_units_and_distinguish_missing_from_zero() {
    for (bytes, full, compact) in [
        (0., "0 B/s", "0B/s"),
        (22. * 1024., "22.0 KiB/s", "22.0K/s"),
        (7. * 1024., "7.0 KiB/s", "7.0K/s"),
        (187. * 1024., "187 KiB/s", "187K/s"),
        (1024. * 1024., "1.0 MiB/s", "1.0M/s"),
        (1023.9 * 1024., "1.0 MiB/s", "1.0M/s"),
    ] {
        assert_eq!(throughput(Some(bytes), false), full);
        assert_eq!(throughput(Some(bytes), true), compact);
    }
    for value in [None, Some(-1.), Some(f64::NAN), Some(f64::INFINITY)] {
        assert_eq!(throughput(value, false), "—");
        assert_eq!(throughput(value, true), "—");
        assert_eq!(percentage(value), None);
    }
    assert_eq!(percentage(Some(120.)), Some(100.));
    assert_eq!(used_percent(1, 0), None);
}

#[test]
fn unknown_metrics_and_disabled_swap_are_not_reported_as_zero_usage() {
    let buffer = render(&SystemStats::default(), 48, 20);
    let text = text_of(&buffer);
    assert!(line(&buffer, 1).contains("采样中"));
    assert!(line(&buffer, 2).contains("采样中"));
    assert!(line(&buffer, 3).contains("未启用"));
    assert!(!text.contains("0.0%"));
    assert!(!text.contains("0 B/s"));
}

#[test]
fn errors_are_visible_even_when_there_is_no_room_for_the_core_list() {
    let stats = SystemStats {
        error: Some("系统指标读取失败".into()),
        ..fixture()
    };
    let buffer = render(&stats, 48, 5);
    assert!(line(&buffer, 0).contains("读取失败"));
    let text = text_of(&render(&stats, 48, 20));
    assert!(text.contains("系统指标读取失败"));
}

#[test]
fn error_rows_do_not_drop_cores() {
    let stats = SystemStats {
        cores: vec![4.; 20],
        error: Some("系统指标读取失败".into()),
        ..fixture()
    };
    let buffer = render(&stats, 48, 21);
    let text = text_of(&buffer);
    assert!(text.contains("系统指标读取失败"));
    assert!(!text.contains("18/20"));
    assert!(line(&buffer, 19).contains("10"));
    assert!(line(&buffer, 19).contains("20"));
    assert!(!text.contains("CPU 趋势"));
}

#[test]
fn many_cores_have_an_explicit_visible_total_and_do_not_keep_a_decorative_plot() {
    let stats = SystemStats {
        cores: vec![4.; 192],
        ..fixture()
    };
    let buffer = render(&stats, 48, 16);
    let text = text_of(&buffer);
    assert!(text.contains("12/192"), "{text}");
    assert!(!text.contains("CPU 趋势"));
    assert!(text.contains("001"));
    assert!(text.contains("012"));
}

#[test]
fn odd_core_count_is_column_major_without_repeating_the_last_core() {
    let stats = SystemStats {
        cores: vec![11., 22., 33., 44., 55.],
        ..fixture()
    };
    let buffer = render(&stats, 48, 20);
    assert!(line(&buffer, 9).contains("01"));
    assert!(line(&buffer, 9).contains("04"));
    assert!(line(&buffer, 10).contains("02"));
    assert!(line(&buffer, 10).contains("05"));
    assert!(line(&buffer, 11).contains("03"));
    assert!(!line(&buffer, 11).contains("05"));
}

#[test]
fn history_peak_and_count_describe_the_visible_samples_only() {
    let stats = SystemStats {
        cpu_history: std::iter::once(99.)
            .chain(std::iter::repeat_n(3., 44))
            .collect(),
        ..fixture()
    };
    let buffer = render(&stats, 48, 20);
    let text = text_of(&buffer);
    assert!(text.contains("峰值 3.0%"));
    assert!(!text.contains("99.0%"));
    assert!(text.contains("最近 44 次采样"));
    assert!(text.contains("0–100%"));
    assert_eq!(buffer[(45, 17)].symbol(), "▁");
    assert_eq!(buffer[(45, 16)].symbol(), "─");
}

#[test]
fn startup_history_is_right_aligned() {
    let stats = SystemStats {
        cpu_history: [3., 3., 3., 3.].into(),
        ..fixture()
    };
    let buffer = render(&stats, 48, 21);
    for (x, y, symbol) in [
        (2, 16, " "),
        (2, 17, "─"),
        (2, 18, " "),
        (41, 16, " "),
        (41, 17, "─"),
        (41, 18, " "),
    ] {
        assert_eq!(buffer[(x, y)].symbol(), symbol, "{x},{y}");
    }
    for x in 42..46 {
        assert_eq!(buffer[(x, 16)].symbol(), " ");
        assert_eq!(buffer[(x, 17)].symbol(), "─");
        assert_eq!(buffer[(x, 18)].symbol(), "▁");
    }
}

#[test]
fn extreme_sizes_counts_and_invalid_values_do_not_panic_or_overwrite_the_border() {
    for width in [1, 2, 8, 13, 22, 28, 32, 48, 80] {
        for height in [1, 2, 4, 8, 15, 20, 40] {
            for count in [0, 1, 5, 12, 192, 4096] {
                let stats = SystemStats {
                    cpu: Some(f64::NAN),
                    cores: vec![f64::INFINITY; count],
                    memory_used: u64::MAX,
                    memory_total: 1,
                    network_rx_per_sec: Some(f64::MAX),
                    ..fixture()
                };
                let buffer = render(&stats, width, height);
                if width >= 2 && height >= 2 {
                    assert_eq!(buffer[(width - 1, height - 1)].symbol(), "╯");
                    for y in 1..height - 1 {
                        assert_eq!(buffer[(width - 1, y)].symbol(), "│");
                    }
                }
            }
        }
    }
}

#[test]
fn rendering_stays_inside_an_offset_panel() {
    let mut terminal = Terminal::new(TestBackend::new(64, 30)).unwrap();
    let area = Rect::new(3, 4, 32, 16);
    terminal
        .draw(|frame| draw_system(frame, area, &fixture(), MAX_PLOT_ROWS))
        .unwrap();
    let buffer = terminal.backend().buffer();
    for y in 0..30 {
        for x in 0..64 {
            if x < area.left() || x >= area.right() || y < area.top() || y >= area.bottom() {
                assert_eq!(buffer[(x, y)].symbol(), " ", "outside at {x},{y}");
            }
        }
    }
}

#[test]
fn chrome_rows_cover_borders_metrics_cores_and_the_trend_frame() {
    assert_eq!(MIN_PLOT_ROWS as usize + 2, HISTORY_HEIGHT);
    assert_eq!(chrome_rows(48, 12, false), 18);
    assert_eq!(chrome_rows(48, 4, false), 14);
    assert_eq!(chrome_rows(48, 4, true), 15);
    assert_eq!(chrome_rows(48, 0, false), 13);
    assert_eq!(chrome_rows(28, 12, false), 24);
    assert_eq!(chrome_rows(48, usize::MAX, false), u16::MAX);
}

#[test]
fn both_panels_show_the_disk_usage_row() {
    let stats = SystemStats {
        disk_used: (12.3 * 1_073_741_824.) as u64,
        disk_total: 50 * 1_073_741_824,
        ..fixture()
    };
    let mut view = RemoteView::new("debian-test".into(), true);
    view.apply(crate::remote::RemoteUpdate::Sample(Box::new(stats.clone())));
    let mut terminal = Terminal::new(TestBackend::new(48, 20)).unwrap();
    terminal
        .draw(|frame| draw_remote(frame, frame.area(), &view, MAX_PLOT_ROWS))
        .unwrap();
    let remote = text_of(terminal.backend().buffer());
    for value in ["硬盘", "12.3/50.0 GiB", "24.6%"] {
        assert!(remote.contains(value), "missing {value}: {remote}");
    }
    let local = text_of(&render(&stats, 48, 20));
    for value in ["硬盘", "12.3/50.0 GiB", "24.6%"] {
        assert!(local.contains(value), "local missing {value}: {local}");
    }
}

#[test]
fn failed_disk_refresh_renders_unavailable_while_other_metrics_stay_live() {
    let mut remote = RemoteView::new("remote-fixture".into(), true);
    remote.apply(crate::remote::RemoteUpdate::Sample(Box::new(fixture())));
    assert_eq!(remote.stats.disk_total, 0);
    let mut terminal = Terminal::new(TestBackend::new(48, 20)).unwrap();
    terminal
        .draw(|frame| draw_remote(frame, frame.area(), &remote, MAX_PLOT_ROWS))
        .unwrap();
    let text = text_of(terminal.backend().buffer());
    let disk_row = text.lines().find(|line| line.contains("硬盘")).unwrap();
    assert!(disk_row.contains("不可用"), "{text}");
    assert!(!disk_row.contains("GiB"), "{text}");
    assert!(text.contains("6.7/19.5 GiB"), "{text}");
}

#[test]
fn the_first_remote_snapshot_shows_metrics_while_cpu_warms_up() {
    let mut stats = fixture();
    stats.cpu = None;
    stats.cores.clear();
    stats.cpu_history.clear();
    stats.disk_used = 12 * 1_073_741_824;
    stats.disk_total = 50 * 1_073_741_824;
    let mut remote = RemoteView::new("debian-test".into(), true);
    remote.apply(crate::remote::RemoteUpdate::Sample(Box::new(stats)));
    let mut terminal = Terminal::new(TestBackend::new(48, 20)).unwrap();
    terminal
        .draw(|frame| draw_remote(frame, frame.area(), &remote, MAX_PLOT_ROWS))
        .unwrap();
    let text = text_of(terminal.backend().buffer());
    for value in ["CPU", "采样中", "6.7/19.5 GiB", "12.0/50.0 GiB", "LOAD"] {
        assert!(text.contains(value), "missing {value}: {text}");
    }
    assert!(!text.contains("正在建立 SSH"), "{text}");
}

#[test]
fn a_nine_row_remote_panel_keeps_the_failure_reason_beside_stale_metrics() {
    let mut remote = RemoteView::new("debian-test".into(), true);
    remote.apply(crate::remote::RemoteUpdate::Sample(Box::new(fixture())));
    remote.apply(crate::remote::RemoteUpdate::Status(RemoteStatus::Failed(
        "SSH: Permission denied".into(),
    )));
    let mut terminal = Terminal::new(TestBackend::new(48, 9)).unwrap();
    terminal
        .draw(|frame| draw_remote(frame, frame.area(), &remote, MAX_PLOT_ROWS))
        .unwrap();
    let text = text_of(terminal.backend().buffer());
    for value in [
        "连接失败",
        "Permission denied",
        "CPU",
        "3.4%",
        "MEM",
        "6.7/19.5 GiB",
    ] {
        assert!(text.contains(value), "missing {value}: {text}");
    }
}

#[test]
fn history_scale_is_fixed_at_one_hundred_percent() {
    for peak in [0., 3.4, 5., 42., 100.] {
        let stats = SystemStats {
            cpu_history: std::iter::repeat_n(peak, 20).collect(),
            ..fixture()
        };
        assert!(
            text_of(&render(&stats, 48, 20)).contains("0–100%"),
            "peak {peak}"
        );
    }
    let half = SystemStats {
        cpu_history: std::iter::repeat_n(50., 44).collect(),
        ..fixture()
    };
    let buffer = render(&half, 48, 21);
    assert_eq!(buffer[(45, 16)].symbol(), " ");
    assert_eq!(buffer[(45, 17)].symbol(), "▄");
    assert_eq!(buffer[(45, 18)].symbol(), "█");
    let full = SystemStats {
        cpu_history: std::iter::repeat_n(100., 44).collect(),
        ..fixture()
    };
    let buffer = render(&full, 48, 21);
    for y in 16..19 {
        assert_eq!(buffer[(45, y)].symbol(), "█");
    }
}

#[test]
fn cpu_section_dividers_are_solid_and_uniform_to_the_suffix() {
    for width in [16, 24, 44, 80] {
        for (title, suffix) in [("CPU 核心", "逐核占用"), ("CPU 趋势", "峰值 9.0%")] {
            let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
            terminal
                .draw(|frame| section(frame, frame.area(), title, suffix))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let dividers: Vec<_> = (0..width)
                .filter(|x| buffer[(*x, 0)].symbol() == "─")
                .collect();
            assert!(!dividers.is_empty());
            for (index, x) in dividers.iter().enumerate() {
                assert_eq!(*x, dividers[0] + index as u16);
                let cell = &buffer[(*x, 0)];
                assert_eq!(cell.fg, CYAN);
                assert_eq!(cell.modifier, Modifier::empty());
            }
        }
    }
}

#[test]
fn fractional_cpu_samples_have_distinct_heights() {
    let stats = SystemStats {
        cpu_history: [4.2, 12.5, 20.8].into(),
        ..fixture()
    };
    let buffer = render(&stats, 48, 21);
    assert!(text_of(&buffer).contains("峰值 20.8%"));
    assert!(text_of(&buffer).contains("0–100%"));
    for (x, symbol) in [(43, "▁"), (44, "▃"), (45, "▅")] {
        assert_eq!(buffer[(x, 16)].symbol(), " ");
        assert_eq!(buffer[(x, 17)].symbol(), "─");
        assert_eq!(buffer[(x, 18)].symbol(), symbol);
    }
}

#[test]
fn history_uses_all_eight_subcell_levels() {
    let stats = SystemStats {
        cpu_history: (0..=8).map(|n| f64::from(n) * 6.25).collect(),
        ..fixture()
    };
    let mut terminal = Terminal::new(TestBackend::new(24, 4)).unwrap();
    terminal
        .draw(|frame| history(frame, frame.area(), &stats))
        .unwrap();
    let buffer = terminal.backend().buffer();
    for (index, symbol) in [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(buffer[(15 + index as u16, 2)].symbol(), symbol);
        assert_eq!(buffer[(15 + index as u16, 1)].symbol(), "─");
    }
}

#[test]
fn invalid_history_samples_are_gaps_not_shifted_timestamps() {
    let stats = SystemStats {
        cpu_history: [0., f64::NAN, f64::INFINITY, -1., 1000., 100.].into(),
        ..fixture()
    };
    let buffer = render(&stats, 48, 21);
    assert!(text_of(&buffer).contains("峰值 100.0%"));
    assert!(text_of(&buffer).contains("最近 6 次采样"));
    for y in 16..19 {
        for x in 40..44 {
            assert_eq!(
                buffer[(x, y)].symbol(),
                if y == 17 { "─" } else { " " },
                "{x},{y}"
            );
        }
        for x in 44..46 {
            assert_eq!(buffer[(x, y)].symbol(), "█");
        }
    }
    let missing = SystemStats {
        cpu_history: [f64::NAN, f64::INFINITY, -1.].into(),
        ..fixture()
    };
    let text = text_of(&render(&missing, 48, 20));
    assert!(text.contains("峰值 —"));
    assert!(text.contains("采样中"));
}

#[test]
fn zero_history_is_empty_and_a_short_spike_is_not_averaged_away() {
    let stats = SystemStats {
        cpu_history: [0., 9., 0.].into(),
        ..fixture()
    };
    let buffer = render(&stats, 48, 21);
    assert!(text_of(&buffer).contains("峰值 9.0%"));
    assert!(text_of(&buffer).contains("0–100%"));
    assert_eq!(buffer[(44, 18)].symbol(), "▂");
    for y in 16..19 {
        let empty = if y == 17 { "─" } else { " " };
        assert_eq!(buffer[(43, y)].symbol(), empty);
        assert_eq!(buffer[(45, y)].symbol(), empty);
    }
    let stats = SystemStats {
        cpu_history: std::iter::repeat_n(0., 44).collect(),
        ..fixture()
    };
    let buffer = render(&stats, 48, 21);
    for x in 2..46 {
        assert_eq!(buffer[(x, 16)].symbol(), " ");
        assert_eq!(buffer[(x, 17)].symbol(), "─");
        assert_eq!(buffer[(x, 18)].symbol(), " ");
    }
}

pub(super) fn print_previews() {
    for (width, height) in [(48, 20), (32, 16), (24, 12)] {
        println!(
            "SYSTEM RATATUI BUFFER {width}x{height}\n{}\nEND SYSTEM BUFFER",
            text_of(&render(&fixture(), width, height))
        );
    }
    let stats = SystemStats {
        cpu_history: [
            3.1, 3.4, 3.7, 4.2, 3.8, 3.3, 2.9, 3.2, 4.1, 5.3, 6.2, 9.0, 6.8, 4.7, 3.6, 3.2,
        ]
        .into(),
        ..fixture()
    };
    println!(
        "SYSTEM LOW-CPU RATATUI BUFFER 48x20\n{}\nEND SYSTEM BUFFER",
        text_of(&render(&stats, 48, 20))
    );
}
