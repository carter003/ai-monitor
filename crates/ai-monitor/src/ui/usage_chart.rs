//! Rolling 24-hour token trend drawn as a stem chart: one vertical line per
//! hour, starting at 00. Closed hours come from the hourly rollup, the
//! in-progress hour from raw events; no accounting happens here.

use super::{CYAN, MUTED, TRACK, compact, truncate};
use crate::model::UsageStats;
use ratatui::{
    style::Style,
    text::{Line, Span},
};

/// Right edge of the X-axis. Stems sit at hours 0..=23; 24 is midnight so the
/// scale stays 00–24 instead of stretching to the current hour.
const DAY_END: usize = 24;

/// Draw one vertical stem per hour of the current day, from 00 up to the
/// current hour. Hours with no usage draw no stem. Every row stays inside
/// `width` columns.
///
/// The X-axis is always 00–24, evenly spaced, with a Y-axis on the left for
/// the peak (and midpoint when there is room) against a 0 origin.
pub(super) fn lines(usage: &UsageStats, width: u16, height: usize) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return vec![];
    }
    let width = width as usize;
    let muted = Style::default().fg(MUTED);
    let track = Style::default().fg(TRACK);
    if usage.error.is_some() {
        return vec![Line::styled(truncate(" 未连接 usage.db", width), muted)];
    }
    let slots: Vec<_> = usage.hourly_24h.iter().take(24).copied().collect();
    if slots.is_empty() {
        return vec![Line::styled(truncate(" 暂无逐小时用量", width), muted)];
    }

    // The final slot is the in-progress hour. Only slots from today (00 up to
    // that hour) belong on a calendar-day axis; earlier slots are yesterday.
    let current = usize::from(slots.last().unwrap().hour).min(23);
    let start = slots.len().saturating_sub(current + 1);
    let mut today = [0u64; 24];
    for slot in &slots[start..] {
        let hour = usize::from(slot.hour);
        if hour < 24 {
            today[hour] = slot.tokens;
        }
    }
    let peak = today[..=current].iter().copied().max().unwrap_or(0);

    let cols = width.min(96);
    // Header + axis + labels; the rest are plot rows.
    let plot_rows = height.saturating_sub(3).min(64);
    let gutter = y_gutter(peak, cols);
    let label_w = gutter.saturating_sub(1);
    let plot_cols = cols - gutter;

    let mut grid = vec![vec![' '; plot_cols]; plot_rows];
    let stem = Style::default().fg(CYAN);
    if peak > 0 && plot_cols > 0 {
        for (hour, &tokens) in today.iter().enumerate().take(current + 1) {
            if tokens == 0 || plot_rows == 0 {
                continue;
            }
            let bars =
                ((tokens as u128 * plot_rows as u128 / peak as u128) as usize).clamp(1, plot_rows);
            let x = plot_x(hour, plot_cols);
            for column in grid.iter_mut().skip(plot_rows - bars) {
                column[x] = '│';
            }
        }
    }

    let mut axis = vec!['─'; plot_cols];
    if plot_cols > 0 {
        for hour in 0..=DAY_END {
            axis[plot_x(hour, plot_cols)] = '┬';
        }
    }

    let mut rows = Vec::with_capacity(height.min(67));
    rows.push(Line::styled(
        truncate(&format!(" 峰值 {}", compact(peak)), width),
        muted,
    ));
    for (row, plot) in grid.into_iter().enumerate() {
        let (label, glyph) = match y_label_on_row(row, plot_rows, peak) {
            Some(label) => (label, '┤'),
            None => (String::new(), '│'),
        };
        rows.push(mix(
            y_spans(&label, label_w, glyph, muted, track),
            plot.into_iter().collect(),
            stem,
        ));
    }
    if rows.len() < height {
        rows.push(mix(
            y_spans("0", label_w, '└', muted, track),
            axis.into_iter().collect(),
            track,
        ));
    }
    if rows.len() < height {
        let mut labels = vec![' '; gutter];
        labels.extend(x_labels(plot_cols));
        rows.push(Line::styled(labels.into_iter().collect::<String>(), muted));
    }
    rows.truncate(height);
    rows
}

fn plot_x(hour: usize, plot_cols: usize) -> usize {
    if plot_cols <= 1 {
        0
    } else {
        hour * (plot_cols - 1) / DAY_END
    }
}

/// Label columns plus the spine. Zero when the panel cannot keep an 8-column
/// 00–24 plot beside the Y-axis.
fn y_gutter(peak: u64, width: usize) -> usize {
    let gutter = compact(peak).len().max(1) + 1;
    if width >= gutter + 8 {
        gutter
    } else {
        0
    }
}

fn y_label_on_row(row: usize, plot_rows: usize, peak: u64) -> Option<String> {
    if peak == 0 || plot_rows == 0 {
        return None;
    }
    if row == 0 {
        return Some(compact(peak));
    }
    if plot_rows < 3 {
        return None;
    }
    let half = peak / 2;
    if half == 0 || compact(half) == compact(peak) {
        return None;
    }
    let bars = ((half as u128 * plot_rows as u128 / peak as u128) as usize).clamp(1, plot_rows);
    let mid_row = plot_rows - bars;
    (row == mid_row && mid_row > 0).then(|| compact(half))
}

fn y_spans(
    label: &str,
    label_w: usize,
    glyph: char,
    muted: Style,
    track: Style,
) -> Vec<Span<'static>> {
    if label_w == 0 {
        Vec::new()
    } else {
        vec![
            Span::styled(format!("{label:>label_w$}"), muted),
            Span::styled(glyph.to_string(), track),
        ]
    }
}

fn mix(left: Vec<Span<'static>>, right: String, right_style: Style) -> Line<'static> {
    let mut spans = left;
    if !right.is_empty() {
        spans.push(Span::styled(right, right_style));
    }
    Line::from(spans)
}

fn x_labels(plot_cols: usize) -> Vec<char> {
    let mut labels = vec![' '; plot_cols];
    if plot_cols == 0 {
        return labels;
    }
    // Endpoints first so 00 and 24 survive a narrow plot; then 12, 06, 18.
    let ticks = [(0, "00"), (24, "24"), (12, "12"), (6, "06"), (18, "18")];
    let mut placed: Vec<(usize, usize)> = Vec::new();
    for (hour, label) in ticks {
        let len = label.len();
        if len == 0 || len > plot_cols {
            continue;
        }
        let tick = plot_x(hour, plot_cols);
        let start = if hour == 0 {
            0
        } else if hour == 24 {
            plot_cols - len
        } else {
            tick.saturating_sub(len / 2).min(plot_cols - len)
        };
        let end = start + len;
        if placed
            .iter()
            .any(|&(left, right)| start < right + 1 && left < end + 1)
        {
            continue;
        }
        for (offset, ch) in label.chars().enumerate() {
            labels[start + offset] = ch;
        }
        placed.push((start, end));
    }
    labels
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
        rows.iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn at_hour(current: u8, tokens: impl Fn(u8) -> u64) -> UsageStats {
        UsageStats {
            hourly_24h: (0..24)
                .map(|index| {
                    let hour = ((index + u32::from(current) + 1) % 24) as u8;
                    HourUsage {
                        hour,
                        tokens: tokens(hour),
                    }
                })
                .collect(),
            ..UsageStats::default()
        }
    }

    #[test]
    fn hourly_trend_fits_the_panel_and_starts_at_midnight() {
        let rows = lines(&sample(), 48, 8);
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().all(|row| row.width() <= 48), "{rows:?}");
        let rendered = text(&rows);
        assert!(rendered.contains("峰值 120.0M"), "{rendered}");
        assert!(rendered.contains('│'), "{rendered}");
        assert!(
            !rendered.chars().any(|ch| ('⠀'..='⣿').contains(&ch)),
            "{rendered}"
        );
        let axis = rows[rows.len() - 2].to_string();
        let labels = rows.last().unwrap().to_string();
        assert!(axis.contains('┬'), "missing ticks: {axis}");
        assert!(axis.contains('─'), "missing axis: {axis}");
        assert!(
            !labels.contains('─'),
            "labels mixed into the axis: {labels}"
        );
        for tick in ["00", "06", "12", "18", "24"] {
            assert!(labels.contains(tick), "missing {tick}: {labels}");
        }
        assert!(labels.find("00").unwrap() < labels.find("06").unwrap());
        assert!(labels.find("06").unwrap() < labels.find("12").unwrap());
        assert!(labels.find("12").unwrap() < labels.find("18").unwrap());
        assert!(labels.find("18").unwrap() < labels.find("24").unwrap());
    }

    #[test]
    fn the_x_axis_spans_a_fixed_twenty_four_hour_day() {
        // Current hour 18 must not stretch to the right edge; 24 stays there.
        let usage = at_hour(18, |_| 10_000_000);
        let cols = 48usize;
        let peak = 10_000_000;
        let gutter = y_gutter(peak, cols);
        let plot_cols = cols - gutter;
        let rows = lines(&usage, cols as u16, 8);
        let axis = rows[rows.len() - 2].to_string();
        let plot_axis: String = axis.chars().skip(gutter).collect();
        assert_eq!(plot_x(0, plot_cols), 0);
        assert_eq!(plot_x(DAY_END, plot_cols), plot_cols - 1);
        assert!(
            plot_x(18, plot_cols) < plot_x(DAY_END, plot_cols),
            "hour 18 should not sit on the right edge: {axis}"
        );
        let gaps: Vec<usize> = (0..DAY_END)
            .map(|hour| plot_x(hour + 1, plot_cols) - plot_x(hour, plot_cols))
            .collect();
        let min_gap = *gaps.iter().min().unwrap();
        let max_gap = *gaps.iter().max().unwrap();
        assert!(
            max_gap - min_gap <= 1,
            "uneven gaps {min_gap}..{max_gap}: {axis}"
        );
        for hour in 0..=DAY_END {
            let x = plot_x(hour, plot_cols);
            assert_eq!(
                plot_axis.chars().nth(x),
                Some('┬'),
                "missing tick at hour {hour}: {plot_axis}"
            );
        }
        let labels = rows.last().unwrap().to_string();
        for tick in ["00", "06", "12", "18", "24"] {
            assert!(labels.contains(tick), "missing {tick}: {labels}");
        }
        assert!(labels.find("18").unwrap() < labels.find("24").unwrap());
    }

    #[test]
    fn no_stems_after_the_current_hour_or_for_zero_tokens() {
        // Slots are ordered oldest-first; the last slot is the current hour.
        // End at 15:00 so hours 16..23 are tomorrow on this axis and must not
        // draw stems. Hours 2 and 14 have zero tokens and must not either.
        let usage = at_hour(15, |hour| match hour {
            2 | 14 => 0,
            12 => 200_000_000,
            _ => 10_000_000,
        });
        let cols = 48usize;
        let gutter = y_gutter(200_000_000, cols);
        let plot_cols = cols - gutter;
        let rows = lines(&usage, cols as u16, 6);
        assert_eq!(rows.len(), 6);
        for row in &rows[1..rows.len() - 2] {
            let line = row.to_string();
            for hour in [2, 14, 16, 20, 23] {
                assert_eq!(
                    line.chars().nth(gutter + plot_x(hour, plot_cols)),
                    Some(' '),
                    "unexpected stem at hour {hour}: {line}"
                );
            }
        }
        assert!(
            rows[1..rows.len() - 2]
                .iter()
                .any(|row| row.to_string().contains('│'))
        );
        let axis = rows[rows.len() - 2].to_string();
        let plot_axis: String = axis.chars().skip(gutter).collect();
        let ticks = (0..=DAY_END)
            .map(|hour| plot_x(hour, plot_cols))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            plot_axis.chars().filter(|ch| *ch == '┬').count(),
            ticks.len(),
            "{plot_axis}"
        );
    }

    #[test]
    fn y_axis_labels_peak_and_origin() {
        let rows = lines(&sample(), 48, 8);
        let rendered = text(&rows);
        assert!(
            rows.iter().any(|row| row.to_string().starts_with("120.0M")),
            "missing peak on Y-axis: {rendered}"
        );
        assert!(
            rows.iter().any(|row| {
                let line = row.to_string();
                line.contains("60.0M") && line.contains('┤')
            }),
            "missing midpoint on Y-axis: {rendered}"
        );
        let axis = rows[rows.len() - 2].to_string();
        assert!(axis.contains('└'), "missing origin: {axis}");
        assert!(axis.trim_start().starts_with('0'), "missing 0: {axis}");
        assert!(
            rows[1..rows.len() - 2]
                .iter()
                .all(|row| row.to_string().contains('┤') || row.to_string().contains('│')),
            "Y-axis spine broken: {rendered}"
        );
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
        assert!(!flat.contains('┤'), "{flat}");
        assert!(flat.contains('─'), "{flat}");
        assert!(flat.contains('┬'), "{flat}");
        assert!(flat.contains("00"), "{flat}");
        assert!(flat.contains("24"), "{flat}");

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
