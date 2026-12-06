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

#[test]
fn a_wide_pane_keeps_all_five_periods_and_their_money_on_one_line() {
    let rows = lines(&usage(), 120);
    let rendered = text(&rows);
    assert_eq!(rows.len(), 1, "{rendered}");
    assert!(!rendered.contains('╭'), "{rendered}");
    for label in ["当日", "本周", "本月", "累计4天", "平均"] {
        assert_eq!(rendered.matches(label).count(), 1, "{rendered}");
    }
    assert!(
        rendered.contains("$146") && rendered.contains("$548.8"),
        "{rendered}"
    );
    assert!(!rendered.contains("历史累计"), "{rendered}");
}

#[test]
fn a_pane_too_narrow_for_money_drops_only_the_money() {
    let rows = lines(&usage(), 80);
    let rendered = text(&rows);
    assert_eq!(rows.len(), 1, "{rendered}");
    assert!(!rendered.contains('$'), "{rendered}");
    for label in ["当日", "本周", "本月", "累计4天", "平均"] {
        assert_eq!(rendered.matches(label).count(), 1, "{rendered}");
    }
    assert!(
        rendered.contains("1.0B") && rendered.contains("4.2B"),
        "{rendered}"
    );
}

#[test]
fn money_survives_when_only_single_space_separators_fit() {
    for width in 85..=88 {
        let rows = lines(&usage(), width);
        let rendered = text(&rows);
        assert_eq!(rows.len(), 1, "{width}: {rendered}");
        assert_eq!(rows[0].width(), width, "{width}: {rendered}");
        assert_eq!(rendered.matches('$').count(), 5, "{width}: {rendered}");
        assert!(rendered.contains("$146.3"), "{width}: {rendered}");
        assert_eq!(rendered.matches("$548.8").count(), 3, "{width}: {rendered}");
        assert!(rendered.contains("$137"), "{width}: {rendered}");
    }
    let rendered = text(&lines(&usage(), 84));
    assert!(!rendered.contains('$'), "{rendered}");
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
    let rendered = text(&lines(&stats, 120));
    assert!(rendered.contains("累计0天"), "{rendered}");
    assert!(rendered.contains("平均"), "{rendered}");
    assert!(rendered.contains("$0"), "{rendered}");
}

#[test]
fn every_supported_width_stays_inside_the_terminal() {
    for width in 0..=240 {
        let rows = lines(&usage(), width);
        assert!(
            rows.iter().all(|row| row.width() <= width),
            "width={width}: {}",
            text(&rows)
        );
    }
}

#[test]
fn label_token_and_money_styles_remain_intact() {
    let width = 120u16;
    let rows = lines(&usage(), width as usize);
    let rendered = rows[0].to_string();
    let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new(rows.clone()), frame.area()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let label = &buffer[(0, 0)];
    let token = &buffer[(positions(&rendered, "1.0B")[0] as u16, 0)];
    let cost = &buffer[(positions(&rendered, "$146")[0] as u16, 0)];
    assert_eq!(label.fg, MUTED);
    assert_eq!(token.fg, INK);
    assert_eq!(cost.fg, CYAN);
    assert!(token.modifier.contains(Modifier::BOLD));
    assert!(cost.modifier.contains(Modifier::BOLD));
}
