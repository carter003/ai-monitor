//! Hourly token usage on a fixed 00–24 axis. Closed hours come from the
//! hourly rollup, the in-progress hour from raw events; no accounting happens here.

use super::{CYAN, MUTED, TRACK, compact, truncate};
use crate::model::UsageStats;
use ratatui::{
    style::Style,
    text::{Line, Span},
};

const DAY_END: usize = 24;
const BAR_PARTS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Draw today's hours on a fixed day axis, with evenly spaced main ticks and
/// eighth-cell bar heights. The latest hour never stretches to the right edge.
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

    let cols = width;
    // Header + axis + labels; the rest are plot rows.
    let plot_rows = height.saturating_sub(3).min(64);
    let gutter = y_gutter(peak, cols);
    let plot = Plot::new(cols - gutter);
    let label_w = gutter.saturating_sub(1);
    let left = (cols - gutter - plot.cols) / 2;

    let mut grid = vec![vec![' '; plot.cols]; plot_rows];
    if peak > 0 {
        for (row, cells) in grid.iter_mut().enumerate() {
            if y_label_on_row(row, plot_rows, peak).is_some() {
                cells.fill('┄');
            }
        }
        for (index, hours) in today.chunks(plot.hours_per_bar).enumerate() {
            // Narrow plots preserve the highest hourly value in each time
            // slot, never a sum that would masquerade as an hourly peak.
            let tokens = hours.iter().copied().max().unwrap_or(0);
            if tokens == 0 || plot_rows == 0 {
                continue;
            }
            let units = ((tokens as u128 * (plot_rows * 8) as u128 / peak as u128) as usize)
                .clamp(1, plot_rows * 8);
            let x = plot.x(index * plot.hours_per_bar);
            let bar_width = plot.stride.saturating_sub(1).max(1);
            for (row, cells) in grid.iter_mut().enumerate() {
                let parts = units.saturating_sub((plot_rows - row - 1) * 8).min(8);
                if parts > 0 {
                    for cell in cells.iter_mut().skip(x).take(bar_width) {
                        *cell = BAR_PARTS[parts];
                    }
                }
            }
        }
    }

    let header = if plot.hours_per_bar == 1 {
        format!(" 峰值 {}", compact(peak))
    } else {
        format!(" {}h峰值 {}", plot.hours_per_bar, compact(peak))
    };
    let mut rows = Vec::with_capacity(height.min(67));
    rows.push(Line::styled(truncate(&header, width), muted));
    for (row, cells) in grid.into_iter().enumerate() {
        let (label, glyph) = match y_label_on_row(row, plot_rows, peak) {
            Some(label) => (label, '┤'),
            None => (String::new(), '│'),
        };
        let mut spans = vec![Span::raw(" ".repeat(left))];
        spans.extend(y_spans(&label, label_w, glyph));
        spans.extend(cells.into_iter().map(|glyph| {
            let color = if BAR_PARTS[1..].contains(&glyph) {
                CYAN
            } else {
                TRACK
            };
            Span::styled(glyph.to_string(), Style::default().fg(color))
        }));
        rows.push(Line::from(spans));
    }
    if rows.len() < height {
        let mut axis = vec!['─'; plot.cols];
        for &hour in plot.ticks() {
            axis[plot.x(hour)] = '┬';
        }
        let mut spans = vec![Span::raw(" ".repeat(left))];
        spans.extend(y_spans("0", label_w, '└'));
        spans.push(Span::styled(axis.into_iter().collect::<String>(), track));
        rows.push(Line::from(spans));
    }
    if rows.len() < height {
        let mut labels = vec![' '; left + gutter + plot.cols];
        for &hour in plot.ticks() {
            let label = format!("{hour:02}");
            let start = left + gutter + plot.x(hour).saturating_sub(1);
            if start + label.len() <= labels.len() {
                for (offset, ch) in label.chars().enumerate() {
                    labels[start + offset] = ch;
                }
            }
        }
        rows.push(Line::styled(labels.into_iter().collect::<String>(), muted));
    }
    rows.truncate(height);
    rows
}

/// Quantize the axis to four equal quarters, then map every hour onto that
/// same scale. At most three spare columns sit outside the graph. The extra
/// two columns give *both* endpoint labels the same alignment.
struct Plot {
    cols: usize,
    stride: usize,
    hours_per_bar: usize,
    span: usize,
}

impl Plot {
    fn new(available: usize) -> Self {
        let available_span = available.saturating_sub(2);
        let span = if available_span >= 4 {
            available_span / 4 * 4
        } else {
            available_span
        };
        let bars = [24, 12, 8, 4, 2, 1]
            .into_iter()
            .find(|&bars| bars <= span)
            .unwrap_or(1);
        Self {
            cols: (span + 2).min(available),
            stride: (span / bars).max(1),
            hours_per_bar: DAY_END / bars,
            span,
        }
    }

    fn x(&self, hour: usize) -> usize {
        // Round to the nearest terminal cell; the main ticks are exact.
        (1 + (hour * self.span + DAY_END / 2) / DAY_END).min(self.cols.saturating_sub(1))
    }

    fn ticks(&self) -> &'static [usize] {
        if self.span >= 12 {
            &[0, 6, 12, 18, 24]
        } else if self.span >= 6 {
            &[0, 12, 24]
        } else if self.span >= 3 {
            &[0, 24]
        } else {
            &[0]
        }
    }
}

/// Keep all 24 hourly slots before spending columns on the Y-axis.
fn y_gutter(peak: u64, width: usize) -> usize {
    let gutter = compact(peak).len().max(1) + 1;
    if width >= gutter + DAY_END + 2 {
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
    let mid_row = plot_rows / 2;
    (row == mid_row && mid_row > 0).then(|| compact(half))
}

fn y_spans(label: &str, label_w: usize, glyph: char) -> Vec<Span<'static>> {
    if label_w == 0 {
        Vec::new()
    } else {
        vec![
            Span::styled(format!("{label:>label_w$}"), Style::default().fg(MUTED)),
            Span::styled(glyph.to_string(), Style::default().fg(TRACK)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HourUsage;

    fn sample() -> UsageStats {
        at_hour(23, |hour| if hour == 12 { 120_000_000 } else { 1_000_000 })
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

    fn positions(row: &Line<'_>, glyph: char) -> Vec<usize> {
        row.to_string()
            .chars()
            .enumerate()
            .filter_map(|(x, ch)| (ch == glyph).then_some(x))
            .collect()
    }

    fn label_positions(row: &Line<'_>) -> Vec<usize> {
        let label = row.to_string();
        ["00", "06", "12", "18", "24"]
            .into_iter()
            .filter_map(|needle| label.find(needle))
            .collect()
    }

    #[test]
    fn axis_labels_have_uniform_spacing_and_bars_cover_the_day_at_every_normal_width() {
        for width in 33..=160 {
            let rows = lines(&at_hour(23, |_| 120_000_000), width, 8);
            assert_eq!(rows.len(), 8);
            let rendered = text(&rows);
            let ticks = positions(&rows[6], '┬');
            let labels = label_positions(&rows[7]);
            assert_eq!(ticks.len(), 5, "{width}: {rendered}");
            assert_eq!(labels.len(), 5, "{width}: {rendered}");
            assert!(
                ticks
                    .windows(2)
                    .all(|pair| pair[1] - pair[0] == ticks[1] - ticks[0]),
                "{width}: {rendered}"
            );
            assert!(
                labels
                    .windows(2)
                    .all(|pair| pair[1] - pair[0] == labels[1] - labels[0]),
                "{width}: {rendered}"
            );
            assert!(
                ticks
                    .iter()
                    .zip(&labels)
                    .all(|(&tick, &label)| tick == label + 1),
                "{width}: {rendered}"
            );
            let bars = positions(&rows[1], '█');
            // If each hour has room for a gap, all 24 bars remain separate.
            // Discrete terminal cells may differ by one column between hours.
            let runs: Vec<usize> = bars
                .iter()
                .copied()
                .filter(|x| !bars.contains(&x.saturating_sub(1)))
                .collect();
            assert!(bars.len() >= 24, "all hours visible: {width}: {rendered}");
            assert_eq!(bars[0], ticks[0], "midnight placement: {width}: {rendered}");
            assert!(
                bars.last().unwrap() < ticks.last().unwrap(),
                "no hour 24 bar: {width}: {rendered}"
            );
            if ticks[4] - ticks[0] >= 48 {
                assert_eq!(runs.len(), 24, "{width}: {rendered}");
                let gaps: Vec<_> = runs.windows(2).map(|pair| pair[1] - pair[0]).collect();
                assert!(
                    gaps.iter().max().unwrap() - gaps.iter().min().unwrap() <= 1,
                    "{width}: {rendered}"
                );
            }
        }
    }

    #[test]
    fn the_x_axis_spans_the_day_and_does_not_draw_yesterdays_or_empty_hours() {
        let rows = lines(
            &at_hour(15, |hour| match hour {
                2 | 14 => 0,
                _ => 10_000_000,
            }),
            58,
            8,
        );
        let rendered = text(&rows);
        let ticks = positions(&rows[6], '┬');
        let start = ticks[0];
        let hour_width = (ticks[4] - start) / 24;
        assert_eq!(hour_width, 2, "{rendered}");
        let bars = positions(&rows[1], '█');
        for hour in 0..24 {
            let should_show = hour <= 15 && hour != 2 && hour != 14;
            assert_eq!(
                bars.contains(&(start + hour * hour_width)),
                should_show,
                "hour {hour}: {rendered}"
            );
        }
        assert!(!bars.contains(&ticks[4]), "no hour 24 bar: {rendered}");
    }

    #[test]
    fn eighth_cell_heights_keep_small_nonzero_usage_visible() {
        let rows = lines(
            &at_hour(23, |hour| match hour {
                0 => 80,
                1 => 5,
                2 => 1,
                _ => 0,
            }),
            58,
            5,
        );
        let rendered = text(&rows);
        assert!(
            rendered.contains('█') && rendered.contains('▁'),
            "{rendered}"
        );
        assert!(rows.iter().all(|row| row.width() <= 58), "{rendered}");
    }

    #[test]
    fn narrow_plots_label_grouped_hourly_peaks_without_summing_usage() {
        let rows = lines(
            &at_hour(23, |hour| if hour < 2 { 10_000_000 } else { 0 }),
            25,
            8,
        );
        let rendered = text(&rows);
        assert!(rendered.contains("2h峰值 10.0M"), "{rendered}");
        assert!(!rendered.contains("20.0M"), "{rendered}");
        assert_eq!(positions(&rows[1], '█').len(), 1, "{rendered}");
        let labels = label_positions(rows.last().unwrap());
        assert_eq!(labels.len(), 5, "{rendered}");
        assert!(
            labels
                .windows(2)
                .all(|pair| pair[1] - pair[0] == labels[1] - labels[0]),
            "{rendered}"
        );
    }

    #[test]
    fn y_axis_labels_peak_midpoint_and_origin() {
        let rows = lines(&sample(), 48, 8);
        let rendered = text(&rows);
        assert!(rendered.contains("峰值 120.0M"), "{rendered}");
        assert!(rows[1].to_string().contains("120.0M┤"), "{rendered}");
        assert!(rendered.contains("60.0M┤"), "{rendered}");
        let axis = rows[rows.len() - 2].to_string();
        assert!(axis.trim_start().starts_with("0└"), "{axis}");
        assert!(
            rows[1..rows.len() - 2]
                .iter()
                .all(|row| row.to_string().contains('┤') || row.to_string().contains('│')),
            "{rendered}"
        );
    }

    #[test]
    fn idle_missing_and_failed_data_stay_readable() {
        let mut usage = at_hour(23, |_| 0);
        let flat = text(&lines(&usage, 42, 5));
        assert!(flat.contains("峰值 0"), "{flat}");
        assert!(!flat.contains('┤'), "{flat}");
        assert!(
            !flat.chars().any(|ch| BAR_PARTS[1..].contains(&ch)),
            "{flat}"
        );
        for label in ["00", "06", "12", "18", "24"] {
            assert!(flat.contains(label), "{flat}");
        }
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
        for width in 1..=160u16 {
            for height in 1..=16 {
                let rows = lines(&usage, width, height);
                assert!(rows.len() <= height, "{width}x{height}");
                for row in rows {
                    assert!(row.width() <= width as usize, "{width}x{height}: {row}");
                }
            }
        }
    }
}
