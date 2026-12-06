use super::*;
use crate::model::{UsageStats, UsageTotal};
use ratatui::{Terminal, backend::TestBackend, widgets::Paragraph};

fn usage() -> UsageStats {
    UsageStats {
        day_total: UsageTotal {
            tokens: 1_000_000_000,
            cost: 146.3,
        },
        week_total: UsageTotal {
            tokens: 4_200_000_000,
            cost: 548.8,
        },
        month_total: UsageTotal {
            tokens: 4_200_000_000,
            cost: 548.8,
        },
        all_total: UsageTotal {
            tokens: 4_200_000_000,
            cost: 548.8,
        },
        running_days: 4,
        ..UsageStats::default()
    }
}

fn text(lines: &[Line<'_>]) -> String {
    lines
        .iter()
        .map(Line::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn positions(row: &str, needle: &str) -> Vec<usize> {
    row.match_indices(needle)
        .map(|(byte, _)| columns(&row[..byte]))
        .collect()
}

fn assert_vertical_labels(top: &str, bottom: &str) {
    for (first, second) in [("当", "日"), ("累", "计"), ("平", "均")] {
        assert_eq!(positions(top, first), positions(bottom, second));
        assert_eq!(top.matches(first).count(), 1, "{top}");
    }
    assert_eq!(
        positions(top, "本"),
        vec![positions(bottom, "周")[0], positions(bottom, "月")[0]]
    );
}

#[test]
fn a_wide_pane_puts_money_below_the_periods_in_the_same_columns() {
    let rows = lines(&usage(), 120);
    let rendered = text(&rows);
    assert_eq!(rows.len(), 2, "{rendered}");
    let periods = rows[0].to_string();
    let money = rows[1].to_string();
    assert_vertical_labels(&periods, &money);
    assert!(!periods.contains('╭'), "{periods}");
    assert_eq!(positions(&periods, "│"), positions(&money, "│"));
    assert_eq!(periods.matches('│').count(), 4, "{periods}");
    // Values share a right edge even when one row has more digits.
    assert_eq!(
        positions(&periods, "1.0B")[0] + columns("1.0B"),
        positions(&money, "$146.3")[0] + columns("$146.3")
    );
    assert_eq!(
        positions(&periods, "4.2B")[0] + columns("4.2B"),
        positions(&money, "$548.8")[0] + columns("$548.8")
    );
    assert_eq!(rows[0].width(), 120);
    assert_eq!(rows[1].width(), 120);
    assert!(money.trim_end().ends_with("$137"), "{money}");
    assert_eq!(money.matches("$548.8").count(), 3, "{money}");
    assert!(!rendered.contains("历史累计"), "{rendered}");
}

#[test]
fn wide_cells_center_compact_label_and_value_groups() {
    let expected = [
        ("当   1.0B", "日 $146.3"),
        ("本   4.2B", "周 $548.8"),
        ("本   4.2B", "月 $548.8"),
        ("累  4   4.2B", "计 天 $548.8"),
        ("平 1.1B", "均 $137"),
    ];
    for width in [80, 120, 240] {
        let rows = lines(&usage(), width);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.width() == width));
        let top = rows[0].to_string();
        let bottom = rows[1].to_string();
        let top_cells: Vec<_> = top.split(" │ ").collect();
        let bottom_cells: Vec<_> = bottom.split(" │ ").collect();
        assert_eq!(top_cells.len(), 5, "{top}");
        assert_eq!(bottom_cells.len(), 5, "{bottom}");
        for ((top, bottom), (expected_top, expected_bottom)) in
            top_cells.iter().zip(&bottom_cells).zip(expected)
        {
            // The visible group stays compact as the terminal gets wider.
            assert_eq!(top.trim(), expected_top, "width={width}");
            assert_eq!(bottom.trim(), expected_bottom, "width={width}");
            for cell in [top, bottom] {
                let left = columns(cell) - columns(cell.trim_start());
                let right = columns(cell) - columns(cell.trim_end());
                assert!(left.abs_diff(right) <= 1, "width={width}: {cell:?}");
            }
        }
    }
}

#[test]
fn the_screenshot_values_keep_two_rows_with_vertical_days() {
    let stats = UsageStats {
        day_total: UsageTotal {
            tokens: 744_300_000,
            cost: 192.4,
        },
        week_total: UsageTotal {
            tokens: 8_800_000_000,
            cost: 2399.0,
        },
        month_total: UsageTotal {
            tokens: 7_100_000_000,
            cost: 1940.0,
        },
        all_total: UsageTotal {
            tokens: 101_800_000_000,
            cost: 42815.0,
        },
        running_days: 87,
        ..UsageStats::default()
    };
    let rows = lines(&stats, 71);
    let rendered = text(&rows);
    assert_eq!(rows.len(), 2, "{rendered}");
    let periods = rows[0].to_string();
    let money = rows[1].to_string();
    assert_vertical_labels(&periods, &money);
    assert_eq!(positions(&periods, "87"), positions(&money, "天"));
    assert_eq!(positions(&periods, "│"), positions(&money, "│"));
    for token in ["744.3M", "8.8B", "7.1B", "101.8B", "1.2B"] {
        assert!(periods.contains(token), "missing {token}: {periods}");
    }
    for cost in ["$192.4", "$2399", "$1940", "$42815", "$492"] {
        assert!(money.contains(cost), "missing {cost}: {money}");
    }
    assert!(rows.iter().all(|row| row.width() == 71));
}

#[test]
fn money_survives_down_to_a_single_space_separator() {
    // Vertical labels keep all five periods in two rows from 50 columns.
    for width in 50..=88 {
        let rows = lines(&usage(), width);
        let rendered = text(&rows);
        assert_eq!(rows.len(), 2, "{width}: {rendered}");
        assert_eq!(rows[0].width(), width, "{width}: {rendered}");
        assert_eq!(rows[1].width(), width, "{width}: {rendered}");
        let money = rows[1].to_string();
        assert_eq!(money.matches('$').count(), 5, "{width}: {money}");
        assert!(money.contains("$146.3"), "{width}: {money}");
        assert_eq!(money.matches("$548.8").count(), 3, "{width}: {money}");
        assert!(money.contains("$137"), "{width}: {money}");
    }
    // Narrower panes wrap whole groups; every group still has both rows.
    for width in 20..50 {
        let rows = lines(&usage(), width);
        let rendered = text(&rows);
        assert_eq!(rows.len() % 2, 0, "{width}: {rendered}");
        assert!(
            rows.iter().all(|row| row.width() <= width),
            "{width}: {rendered}"
        );
        assert_eq!(rendered.matches('$').count(), 5, "{width}: {rendered}");
        assert_eq!(rendered.matches("$548.8").count(), 3, "{width}: {rendered}");
        assert!(rendered.contains("$137"), "{width}: {rendered}");
    }
    let rendered = text(&lines(&usage(), 120));
    assert!(rendered.contains("$146.3"), "{rendered}");
    assert_eq!(rendered.matches("$548.8").count(), 3, "{rendered}");
    assert!(rendered.contains("$137"), "{rendered}");
}

#[test]
fn average_is_derived_from_cumulative_total_and_running_days() {
    let rendered = text(&lines(&usage(), 120));
    // 4.2B / 4 = 1.05B -> existing compact formatter displays 1.1B.
    assert!(rendered.contains("1.1B"), "{rendered}");
    // $548.8 / 4 = $137.2; average cost is intentionally shown as an integer.
    assert!(rendered.contains("$137"), "{rendered}");
}

#[test]
fn zero_running_days_does_not_divide_by_zero() {
    let mut stats = usage();
    stats.running_days = 0;
    let rows = lines(&stats, 120);
    let rendered = text(&rows);
    assert_vertical_labels(&rows[0].to_string(), &rows[1].to_string());
    assert!(rows[0].to_string().contains("累  0"), "{rendered}");
    assert!(rows[1].to_string().contains("计 天"), "{rendered}");
    assert!(rendered.contains("$0"), "{rendered}");
}

#[test]
fn every_supported_width_stays_inside_the_terminal() {
    let mut stats = usage();
    for days in [0, 87, 100, 1000, u64::MAX] {
        stats.running_days = days;
        for width in 0..=240 {
            let rows = lines(&stats, width);
            assert!(
                rows.iter().all(|row| row.width() <= width),
                "width={width}, days={days}: {}",
                text(&rows)
            );
        }
    }
}

#[test]
fn very_narrow_cells_never_turn_truncated_amounts_into_smaller_numbers() {
    let rendered = text(&lines(&usage(), 7));
    assert!(rendered.contains('…'), "{rendered}");
    assert!(!rendered.contains("$146"), "{rendered}");
    assert!(!rendered.contains("$548"), "{rendered}");
}

#[test]
fn label_token_and_money_styles_remain_intact() {
    let width = 120u16;
    let rows = lines(&usage(), width as usize);
    let periods = rows[0].to_string();
    let money = rows[1].to_string();
    let mut terminal = Terminal::new(TestBackend::new(width, rows.len() as u16)).unwrap();
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new(rows.clone()), frame.area()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let label = &buffer[(positions(&periods, "当")[0] as u16, 0)];
    let token = &buffer[(positions(&periods, "1.0B")[0] as u16, 0)];
    let cost = &buffer[(positions(&money, "$146.3")[0] as u16, 1)];
    assert_eq!(label.fg, MUTED);
    assert_eq!(token.fg, INK);
    assert_eq!(cost.fg, CYAN);
    assert!(token.modifier.contains(Modifier::BOLD));
    assert!(cost.modifier.contains(Modifier::BOLD));
}
