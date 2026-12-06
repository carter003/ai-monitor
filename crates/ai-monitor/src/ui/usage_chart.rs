//! Rolling 24-hour token trend drawn as a stem chart: one vertical line per
//! hour, starting at 00. Closed hours come from the hourly rollup, the
//! in-progress hour from raw events; no accounting happens here.

use super::{CYAN, MUTED, TRACK, compact, truncate};
use crate::model::UsageStats;
use ratatui::{
    style::Style,
    text::{Line, Span},
};

/// Draw one vertical stem per hour, oldest hour 00 on the left. Every row
/// stays inside `width` columns.
pub(super) fn lines(usage: &UsageStats, width: u16, height: usize) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return vec![];
    }
    let width = width as usize;
    let muted = Style::default().fg(MUTED);
    if usage.error.is_some() {
        return vec![Line::styled(truncate(" 未连接 usage.db", width), muted)];
    }
    let mut hours: Vec<_> = usage.hourly_24h.iter().take(24).copied().collect();
    hours.sort_by_key(|hour| hour.hour);
    if hours.is_empty() {
        return vec![Line::styled(truncate(" 暂无逐小时用量", width), muted)];
    }

    let peak = hours.iter().map(|hour| hour.tokens).max().unwrap_or(0);
    let cols = width.min(96);
    // Header row + baseline row; the rest are plot rows.
    let plot_rows = height.saturating_sub(2).min(64);
    if plot_rows == 0 {
        return vec![Line::styled(
            truncate(&format!(" 峰值 {}", compact(peak)), width),
            muted,
        )];
    }

    let mut grid = vec![vec![' '; cols]; plot_rows];
    let x_of = |index: usize| -> usize {
        if hours.len() <= 1 {
            0
        } else {
            index * (cols - 1) / (hours.len() - 1)
        }
    };
    let height_of = |tokens: u64| -> usize {
        if peak == 0 {
            0
        } else {
            ((tokens as u128 * plot_rows as u128 / peak as u128) as usize).clamp(1, plot_rows)
        }
    };

    let stem = Style::default().fg(CYAN);
    for (index, hour) in hours.iter().enumerate() {
        let x = x_of(index);
        let bars = height_of(hour.tokens);
        for column in grid.iter_mut().skip(plot_rows - bars) {
            column[x] = '│';
        }
    }

    let mut rows = Vec::with_capacity(height.min(66));
    rows.push(Line::styled(
        truncate(&format!(" 峰值 {}", compact(peak)), width),
        muted,
    ));
    for row in grid {
        rows.push(Line::from(
            row.into_iter()
                .map(|ch| Span::styled(ch.to_string(), stem))
                .collect::<Vec<_>>(),
        ));
    }
    let mut baseline = vec!['─'; cols];
    for (hour, label) in [(0u8, "00"), (6, "06"), (12, "12"), (18, "18")] {
        if let Some(index) = hours.iter().position(|entry| entry.hour == hour) {
            let x = x_of(index);
            for (offset, ch) in label.chars().enumerate() {
                if x + offset < cols {
                    baseline[x + offset] = ch;
                }
            }
        }
    }
    rows.push(Line::styled(baseline.into_iter().collect::<String>(), Style::default().fg(TRACK)));
    rows.truncate(height);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HourUsage;

    fn sample() -> UsageStats {
        UsageStats {
            hourly_24h: (0..24)
                .map(|index| HourUsage {
                    hour: index as u8,
                    tokens: if index == 12 {
                        120_000_000
                    } else {
                        1_000_000 + u64::try_from(index).unwrap() * 1_000
                    },
                })
                .collect(),
            ..UsageStats::default()
        }
    }

    fn text(rows: &[Line<'_>]) -> String {
        rows.iter().map(Line::to_string).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn hourly_trend_fits_the_panel_and_starts_at_midnight() {
        let mut usage = sample();
        usage.hourly_24h.rotate_left(7); // arrival order should not move the axis
        let rows = lines(&usage, 42, 8);
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().all(|row| row.width() <= 42), "{rows:?}");
        let rendered = text(&rows);
        assert!(rendered.contains("峰值 120.0M"), "{rendered}");
        // Vertical stems, not braille dots.
        assert!(rendered.contains('│'), "{rendered}");
        assert!(!rendered.chars().any(|ch| ('⠀'..='⣿').contains(&ch)), "{rendered}");
        let axis = rows.last().unwrap().to_string();
        for tick in ["00", "06", "12", "18"] {
            assert!(axis.contains(tick), "missing {tick}: {axis}");
        }
        assert!(axis.find("00").unwrap() < axis.find("06").unwrap());
        assert!(axis.find("06").unwrap() < axis.find("12").unwrap());
        assert!(axis.find("12").unwrap() < axis.find("18").unwrap());
    }

    #[test]
    fn idle_and_failed_hours_stay_readable() {
        let mut usage = UsageStats {
            hourly_24h: (0..24)
                .map(|index| HourUsage {
                    hour: index as u8,
                    tokens: 0,
                })
                .collect(),
            ..UsageStats::default()
        };
        let flat = text(&lines(&usage, 42, 5));
        assert!(flat.contains("峰值 0"), "{flat}");
        assert!(flat.contains('─'), "{flat}");

        usage.hourly_24h.clear();
        assert_eq!(text(&lines(&usage, 42, 5)), " 暂无逐小时用量");
        usage.error = Some("usage.db 缺失".into());
        assert_eq!(text(&lines(&usage, 42, 5)), " 未连接 usage.db");
    }

    #[test]
    fn every_width_and_height_stays_inside_the_panel() {
        let usage = sample();
        assert!(lines(&usage, 0, 8).is_empty());
        assert!(lines(&usage, 42, 0).is_empty());
        for width in 1..=80u16 {
            for height in 1..=12 {
                for row in lines(&usage, width, height) {
                    assert!(row.width() <= width as usize, "{width}x{height}: {row}");
                }
            }
        }
    }
}
