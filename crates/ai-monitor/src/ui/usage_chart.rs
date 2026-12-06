//! Hourly token usage on a fixed 00–24 axis. Closed hours come from the
//! hourly rollup, the in-progress hour from raw events; no accounting happens here.

use super::{CYAN, MUTED, TRACK, compact, truncate};
use crate::model::UsageStats;
use ratatui::{
    style::Style,
    text::{Line, Span},
};

const DAY_END: usize = 24;

/// Draw today's hours on a fixed day axis, with evenly spaced main ticks and
/// single-column stems. The latest hour never stretches to the right edge.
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
    let scale = Scale::new(peak);
    let y_labels = scale.labels(plot_rows);
    let gutter = y_gutter(&scale, cols);
    let plot = Plot::new(cols - gutter);
    let label_w = gutter.saturating_sub(1);
    let left = (cols - gutter - plot.cols) / 2;

    let mut grid = vec![vec![' '; plot.cols]; plot_rows];
    for (row, cells) in grid.iter_mut().enumerate() {
        if y_labels[row].is_some() {
            cells.fill('┄');
        }
    }
    for (index, hours) in today.chunks(plot.hours_per_slot).enumerate() {
        // Narrow plots preserve the highest hourly value in each time
        // slot, never a sum that would masquerade as an hourly peak.
        let tokens = hours.iter().copied().max().unwrap_or(0);
        if tokens == 0 || plot_rows == 0 {
            continue;
        }
        // Floor to whole rows on the same scale as the ticks. The upper
        // bound is strictly above the peak, so two or more plot rows always
        // leave at least one complete row above the tallest stem.
        let stem_height =
            ((tokens as u128 * plot_rows as u128 / scale.upper) as usize).clamp(1, plot_rows);
        let x = plot.x(index * plot.hours_per_slot);
        for cells in grid.iter_mut().skip(plot_rows - stem_height) {
            cells[x] = '│';
        }
    }

    let header = if plot.hours_per_slot == 1 {
        format!(" 峰值 {}", compact(peak))
    } else {
        format!(" {}h峰值 {}", plot.hours_per_slot, compact(peak))
    };
    let mut rows = Vec::with_capacity(height.min(67));
    rows.push(Line::styled(truncate(&header, width), muted));
    for (row, cells) in grid.into_iter().enumerate() {
        let (label, glyph) = match y_labels[row].as_deref() {
            Some(label) => (label, '┤'),
            None => ("", '│'),
        };
        let mut spans = vec![Span::raw(" ".repeat(left))];
        spans.extend(y_spans(label, label_w, glyph));
        spans.extend(cells.into_iter().map(|glyph| {
            let color = if glyph == '│' { CYAN } else { TRACK };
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
    hours_per_slot: usize,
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
        let slots = [24, 12, 8, 4, 2, 1]
            .into_iter()
            .find(|&slots| slots <= span)
            .unwrap_or(1);
        Self {
            cols: (span + 2).min(available),
            hours_per_slot: DAY_END / slots,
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

/// A little headroom and at most four round intervals. u128 keeps the
/// upper bound valid even when a single hour contains u64::MAX tokens.
struct Scale {
    upper: u128,
    step: u128,
}

impl Scale {
    fn new(peak: u64) -> Self {
        if peak == 0 {
            return Self {
                upper: 200_000_000,
                step: 50_000_000,
            };
        }
        let target = (u128::from(peak) * 115).div_ceil(100);
        let step = nice_step(target.div_ceil(4));
        Self {
            upper: target.div_ceil(step) * step,
            step,
        }
    }

    fn labels(&self, plot_rows: usize) -> Vec<Option<String>> {
        let mut labels = vec![None; plot_rows];
        // Highest first: on short plots, keep only one tick per row and
        // leave ticks that round down to zero to the baseline's 0 label.
        for index in (1..=self.upper / self.step).rev() {
            let value = index * self.step;
            let rows = (value * plot_rows as u128 / self.upper) as usize;
            let row = plot_rows - rows;
            if row < plot_rows && labels[row].is_none() {
                labels[row] = Some(axis_label(value));
            }
        }
        labels
    }
}

fn nice_step(minimum: u128) -> u128 {
    let mut magnitude = 1;
    loop {
        for factor in [1, 2, 5] {
            let step = magnitude * factor;
            if step >= minimum {
                return step;
            }
        }
        magnitude *= 10;
    }
}

/// Round tick values have at most one decimal in the selected unit. Unlike
/// the exact peak readout, whole ticks read 50M / 100M, without a trailing .0.
fn axis_label(value: u128) -> String {
    let (unit, suffix) = if value >= 1_000_000_000 {
        (1_000_000_000, "B")
    } else if value >= 1_000_000 {
        (1_000_000, "M")
    } else if value >= 1_000 {
        (1_000, "K")
    } else {
        return value.to_string();
    };
    let whole = value / unit;
    let fraction = value % unit * 10 / unit;
    if fraction == 0 {
        format!("{whole}{suffix}")
    } else {
        format!("{whole}.{fraction}{suffix}")
    }
}

/// Keep all 24 hourly slots before spending columns on the Y-axis.
fn y_gutter(scale: &Scale, width: usize) -> usize {
    let gutter = (1..=scale.upper / scale.step)
        .map(|index| axis_label(index * scale.step).len())
        .max()
        .unwrap_or(1)
        + 1;
    if width >= gutter + DAY_END + 2 {
        gutter
    } else {
        0
    }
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
        at_hour(23, |hour| if hour == 12 { 113_800_000 } else { 1_000_000 })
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

    // Match data styling as well as the glyph, excluding the gray Y-axis.
    fn stems(row: &Line<'_>) -> Vec<usize> {
        let mut x = 0;
        let mut positions = vec![];
        for span in &row.spans {
            if span.style.fg == Some(CYAN) && span.content == "│" {
                positions.push(x);
            }
            x += span.width();
        }
        positions
    }

    fn label_positions(row: &Line<'_>) -> Vec<usize> {
        let label = row.to_string();
        ["00", "06", "12", "18", "24"]
            .into_iter()
            .filter_map(|needle| label.find(needle))
            .collect()
    }

    #[test]
    fn axis_labels_have_uniform_spacing_and_stems_cover_the_day_at_every_normal_width() {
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
            let data = stems(&rows[5]);
            assert_eq!(data.len(), 24, "one column per hour: {width}: {rendered}");
            assert_eq!(data[0], ticks[0], "midnight placement: {width}: {rendered}");
            assert!(
                data.last().unwrap() < ticks.last().unwrap(),
                "no hour 24 stem: {width}: {rendered}"
            );
            let gaps: Vec<_> = data.windows(2).map(|pair| pair[1] - pair[0]).collect();
            assert!(
                gaps.iter().max().unwrap() - gaps.iter().min().unwrap() <= 1,
                "{width}: {rendered}"
            );
            assert!(
                stems(&rows[1]).is_empty(),
                "clear top row: {width}: {rendered}"
            );
            assert!(
                !rendered.chars().any(|ch| ('▀'..='▟').contains(&ch)),
                "no block bars: {width}: {rendered}"
            );
        }
    }

    #[test]
    fn the_x_axis_spans_the_day_and_does_not_draw_yesterdays_or_empty_hours() {
        let rows = lines(
            &at_hour(15, |hour| match hour {
                2 | 14 => 0,
                _ => 10_000_000,
            }),
            54,
            8,
        );
        let rendered = text(&rows);
        let ticks = positions(&rows[6], '┬');
        let start = ticks[0];
        let hour_width = (ticks[4] - start) / 24;
        assert_eq!(hour_width, 2, "{rendered}");
        let data = stems(&rows[5]);
        for hour in 0..24 {
            let should_show = hour <= 15 && hour != 2 && hour != 14;
            assert_eq!(
                data.contains(&(start + hour * hour_width)),
                should_show,
                "hour {hour}: {rendered}"
            );
        }
        assert!(!data.contains(&ticks[4]), "no hour 24 stem: {rendered}");
    }

    #[test]
    fn small_nonzero_usage_stays_visible_as_thin_stems() {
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
        assert!(stems(&rows[1]).is_empty(), "{rendered}");
        assert_eq!(stems(&rows[2]).len(), 3, "{rendered}");
        assert!(rendered.contains("峰值 80"), "{rendered}");
        assert!(rendered.contains("100┤"), "{rendered}");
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
        assert_eq!(stems(&rows[5]).len(), 1, "{rendered}");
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
    fn y_axis_uses_round_intervals_and_preserves_the_exact_peak_readout() {
        let rows = lines(&sample(), 48, 11);
        let rendered = text(&rows);
        assert!(rows[0].to_string().contains("峰值 113.8M"), "{rendered}");
        for label in ["150M┤", "100M┤", "50M┤"] {
            assert!(rendered.contains(label), "missing {label}: {rendered}");
        }
        assert!(
            !rendered.contains("56.9M") && !rendered.contains("113.8M┤"),
            "{rendered}"
        );
        assert!(stems(&rows[1]).is_empty(), "{rendered}");
        let axis = rows[rows.len() - 2].to_string();
        assert!(axis.trim_start().starts_with("0└"), "{axis}");
        let rounded_peak = text(&lines(&at_hour(23, |_| 150_000_000), 48, 11));
        for label in ["200M┤", "150M┤", "100M┤", "50M┤"] {
            assert!(
                rounded_peak.contains(label),
                "missing {label}: {rounded_peak}"
            );
        }
    }

    #[test]
    fn every_plot_with_two_rows_has_headroom_even_at_tiny_and_maximum_values() {
        for peak in [1, 80, 113_800_000, 150_000_000, u64::MAX] {
            for height in 5..=20 {
                let rows = lines(&at_hour(23, |_| peak), 80, height);
                let rendered = text(&rows);
                assert!(
                    stems(&rows[1]).is_empty(),
                    "{peak}, height {height}: {rendered}"
                );
                assert_eq!(
                    stems(&rows[rows.len() - 3]).len(),
                    24,
                    "{peak}, height {height}: {rendered}"
                );
                assert!(rows.iter().all(|row| row.width() <= 80), "{rendered}");
            }
        }
    }

    #[test]
    fn short_plots_do_not_overlap_tick_labels_or_replace_the_zero_origin() {
        for height in 4..=6 {
            let rows = lines(&sample(), 48, height);
            let rendered = text(&rows);
            for row in &rows[1..rows.len() - 2] {
                assert!(row.to_string().matches('┤').count() <= 1, "{rendered}");
            }
            assert!(
                rows[rows.len() - 2]
                    .to_string()
                    .trim_start()
                    .starts_with("0└"),
                "{rendered}"
            );
        }
    }

    #[test]
    fn idle_missing_and_failed_data_stay_readable() {
        let mut usage = at_hour(23, |_| 0);
        let rows = lines(&usage, 42, 8);
        let flat = text(&rows);
        assert!(flat.contains("峰值 0"), "{flat}");
        assert!(flat.contains("200M┤"), "{flat}");
        assert!(rows.iter().all(|row| stems(row).is_empty()), "{flat}");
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
