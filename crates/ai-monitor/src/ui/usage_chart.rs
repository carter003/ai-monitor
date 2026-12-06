//! Real half-hour token usage on a fixed 00–24 axis. The reader owns the
//! timestamped buckets; this module only selects today's display coordinates.

use super::{CYAN, MUTED, TRACK, compact, truncate};
use crate::model::UsageStats;
use chrono::{Local, TimeZone};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

const DAY_END: usize = 24;
const FIXED_TIME_SPAN: usize = 48;
const Y_LABEL_WIDTH: usize = 2;
/// Two compact Y-label columns plus 49 coordinates from 00 through 24.
/// The Y-axis shares the 00 coordinate; endpoint labels need no extra column.
pub(super) const MIN_FIXED_INNER_WIDTH: u16 = (Y_LABEL_WIDTH + FIXED_TIME_SPAN + 1) as u16;

/// Draw today's real half-hour buckets on a fixed day axis, with evenly
/// spaced main ticks and one thin stem per bucket. Future slots stay empty.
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
    let slots: Vec<_> = usage
        .half_hourly_24h
        .iter()
        .take(FIXED_TIME_SPAN)
        .copied()
        .collect();
    if slots.is_empty() {
        return vec![Line::styled(truncate(" 暂无半小时用量", width), muted)];
    }

    // Use actual dates, not the last clock label: DST can repeat or skip
    // labels, so counting backward from an hour would select the wrong day.
    let Some(current_date) = Local
        .timestamp_millis_opt(slots.last().unwrap().start_ms)
        .single()
        .map(|time| time.date_naive())
    else {
        return vec![Line::styled(truncate(" 半小时用量时间无效", width), muted)];
    };
    let mut today = [0u64; FIXED_TIME_SPAN];
    let mut seen = [false; FIXED_TIME_SPAN];
    let mut repeated_clock = false;
    for slot in &slots {
        let date = Local
            .timestamp_millis_opt(slot.start_ms)
            .single()
            .map(|time| time.date_naive());
        if date != Some(current_date) || slot.hour >= 24 || !matches!(slot.minute, 0 | 30) {
            continue;
        }
        let index = usize::from(slot.hour) * 2 + usize::from(slot.minute / 30);
        // A repeated DST clock coordinate cannot become an hour-long total.
        // Retain the real half-hour peak and explicitly disclose the merge.
        repeated_clock |= seen[index];
        today[index] = today[index].max(slot.tokens);
        seen[index] = true;
    }
    let peak = today.iter().copied().max().unwrap_or(0);

    // Header + axis + labels; the rest are plot rows.
    let plot_rows = height.saturating_sub(3).min(64);
    let scale = Scale::new(peak);
    let y_labels = scale.labels(plot_rows);
    // Keep the Y labels at two columns. On tiny panes, their first column
    // becomes the left half of 00's label instead of an extra plot margin.
    let label_w = if width > Y_LABEL_WIDTH + DAY_END {
        Y_LABEL_WIDTH
    } else {
        0
    };
    let label_space = label_w.max(1).min(width.saturating_sub(1));
    let plot = Plot::new(width - label_space);
    let left = (width - label_space - plot.cols) / 2;

    let mut grid = vec![vec![' '; plot.cols]; plot_rows];
    for (row, cells) in grid.iter_mut().enumerate() {
        if y_labels[row].is_some() {
            cells.fill('┄');
        }
    }
    for (index, slots) in today.chunks(plot.half_hours_per_slot).enumerate() {
        // Compact plots preserve the highest real half-hour value in each
        // group, never a sum that would masquerade as a half-hour peak.
        let tokens = slots.iter().copied().max().unwrap_or(0);
        if tokens == 0 || plot_rows == 0 {
            continue;
        }
        // Floor to whole rows on the same scale as the ticks. The upper
        // bound is strictly above the peak, so two or more plot rows always
        // leave at least one complete row above the tallest stem.
        let stem_height =
            ((tokens as u128 * plot_rows as u128 / scale.upper) as usize).clamp(1, plot_rows);
        let x = plot.x(index * plot.half_hours_per_slot);
        for cells in grid.iter_mut().skip(plot_rows - stem_height) {
            cells[x] = '│';
        }
    }

    let mode = if plot.span < FIXED_TIME_SPAN {
        " 紧凑"
    } else {
        ""
    };
    let period = match plot.half_hours_per_slot {
        1 => String::new(),
        count if count % 2 == 0 => format!("{}h组", count / 2),
        count => format!("{}.5h组", count / 2),
    };
    let repeated = if repeated_clock {
        " 重复时刻取峰值"
    } else {
        ""
    };
    let header = format!(
        "{}{repeated}{mode} {period}峰值 {}",
        scale.multiplier_label(),
        compact(peak)
    );

    let mut rows = Vec::with_capacity(height.min(67));
    let header_left = if plot.span == FIXED_TIME_SPAN {
        left
    } else {
        0
    };
    rows.push(Line::styled(
        format!(
            "{}{}",
            " ".repeat(header_left),
            truncate(&header, width - header_left)
        ),
        muted,
    ));
    for (row, cells) in grid.into_iter().enumerate() {
        let label = if label_w > 0 {
            y_labels[row].as_deref().unwrap_or("")
        } else {
            ""
        };
        let mut spans = vec![
            Span::raw(" ".repeat(left)),
            Span::styled(format!("{label:>label_space$}"), muted),
        ];
        spans.extend(cells.into_iter().enumerate().map(|(column, mut glyph)| {
            let is_data = glyph == '│';
            // Midnight uses the Y-axis column. Its data is cyan; an empty
            // midnight leaves the ordinary gray axis and reference ticks.
            if column == 0 && label_w > 0 && !is_data {
                glyph = if y_labels[row].is_some() {
                    '┤'
                } else {
                    '│'
                };
            }
            let color = if is_data { CYAN } else { TRACK };
            Span::styled(glyph.to_string(), Style::default().fg(color))
        }));
        rows.push(Line::from(spans));
    }
    if rows.len() < height {
        let mut axis = vec!['─'; plot.cols];
        for &hour in plot.ticks() {
            axis[plot.x(hour * 2)] = '┬';
        }
        if label_w > 0 {
            axis[0] = '└';
        }
        let label = if label_w > 0 { "0" } else { "" };
        rows.push(Line::from(vec![
            Span::raw(" ".repeat(left)),
            Span::styled(format!("{label:>label_space$}"), muted),
            Span::styled(axis.into_iter().collect::<String>(), track),
        ]));
    }
    if rows.len() < height {
        let mut labels = vec![' '; left + label_space + plot.cols];
        for &hour in plot.ticks() {
            let label = format!("{hour:02}");
            let Some(start) = (left + label_space + plot.x(hour * 2)).checked_sub(1) else {
                continue;
            };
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

/// Fixed 48-column day: two columns per hour, one per real half-hour bucket.
/// Compact panes use evenly grouped half-hours, never rounded gaps.
struct Plot {
    cols: usize,
    half_hours_per_slot: usize,
    span: usize,
}

impl Plot {
    fn new(available: usize) -> Self {
        let span = [48, 24, 16, 12, 8, 4, 2, 1, 0]
            .into_iter()
            .find(|&span| span < available)
            .unwrap_or(0);
        let slots = span.clamp(1, FIXED_TIME_SPAN);
        Self {
            cols: span + 1,
            half_hours_per_slot: FIXED_TIME_SPAN / slots,
            span,
        }
    }

    fn x(&self, half_hour: usize) -> usize {
        half_hour * self.span / FIXED_TIME_SPAN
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
/// upper bound valid even when a half-hour bucket contains u64::MAX tokens.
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

    fn multiplier(&self) -> u128 {
        let mut unit = 1;
        while self.upper.div_ceil(unit) > 99 {
            unit *= 10;
        }
        unit
    }

    fn multiplier_label(&self) -> String {
        let unit = self.multiplier();
        let (divisor, suffix) = [
            (1_000_000_000_000_000_000, "E"),
            (1_000_000_000_000_000, "P"),
            (1_000_000_000_000, "T"),
            (1_000_000_000, "B"),
            (1_000_000, "M"),
            (1_000, "K"),
            (1, ""),
        ]
        .into_iter()
        .find(|&(divisor, _)| divisor <= unit)
        .unwrap();
        format!("X{}{suffix}", unit / divisor)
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
                labels[row] = Some((value / self.multiplier()).to_string());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HalfHourUsage;
    use chrono::Timelike;

    fn sample() -> UsageStats {
        at_half_hour(23, 30, |hour, minute| {
            if hour == 12 && minute == 30 {
                113_800_000
            } else {
                1_000_000
            }
        })
    }

    fn text(rows: &[Line<'_>]) -> String {
        rows.iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn at_half_hour(hour: u32, minute: u32, tokens: impl Fn(u8, u8) -> u64) -> UsageStats {
        let latest = Local
            .with_ymd_and_hms(2026, 12, 6, hour, minute, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        UsageStats {
            half_hourly_24h: (0..48)
                .map(|index| {
                    let start_ms = latest - (47 - index) * 1_800_000;
                    let local = Local.timestamp_millis_opt(start_ms).single().unwrap();
                    let hour = local.hour() as u8;
                    let minute = local.minute() as u8;
                    HalfHourUsage {
                        start_ms,
                        hour,
                        minute,
                        tokens: tokens(hour, minute),
                    }
                })
                .collect(),
            ..UsageStats::default()
        }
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

    fn axis_ticks(row: &Line<'_>) -> Vec<usize> {
        row.to_string()
            .chars()
            .enumerate()
            .filter_map(|(x, ch)| matches!(ch, '└' | '┬').then_some(x))
            .collect()
    }

    #[test]
    fn fixed_axis_places_48_real_half_hour_stems_on_a_48_column_span() {
        assert_eq!(MIN_FIXED_INNER_WIDTH, 51);
        for width in MIN_FIXED_INNER_WIDTH..=160 {
            let rows = lines(&at_half_hour(23, 30, |_, _| 120_000_000), width, 8);
            let rendered = text(&rows);
            let ticks = axis_ticks(&rows[6]);
            let labels = label_positions(&rows[7]);
            assert_eq!(ticks.len(), 5, "{width}: {rendered}");
            assert_eq!(labels.len(), 5, "{width}: {rendered}");
            assert_eq!(
                ticks[4] - ticks[0],
                48,
                "fixed day span: {width}: {rendered}"
            );
            assert!(
                ticks.windows(2).all(|pair| pair[1] - pair[0] == 12),
                "{width}: {rendered}"
            );
            assert!(
                labels.windows(2).all(|pair| pair[1] - pair[0] == 12),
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
            assert_eq!(
                data.len(),
                48,
                "one real stem per half-hour: {width}: {rendered}"
            );
            assert_eq!(
                data[0], ticks[0],
                "midnight shares the Y-axis: {width}: {rendered}"
            );
            assert!(
                data.windows(2).all(|pair| pair[1] - pair[0] == 1),
                "{width}: {rendered}"
            );
            assert_eq!(
                *data.last().unwrap(),
                ticks[4] - 1,
                "23:30 before the 24 boundary: {width}: {rendered}"
            );
            assert!(
                stems(&rows[1]).is_empty(),
                "clear top row: {width}: {rendered}"
            );
            assert!(!rendered.contains("紧凑"), "{width}: {rendered}");
            assert!(
                !rendered.chars().any(|ch| ('▀'..='▟').contains(&ch)),
                "no block bars: {width}: {rendered}"
            );
            assert!(
                rows.iter().all(|row| row.width() <= width as usize),
                "{width}: {rendered}"
            );
        }
    }

    #[test]
    fn minimal_fixed_width_reuses_the_origin_and_keeps_both_endpoint_labels() {
        let rows = lines(&sample(), MIN_FIXED_INNER_WIDTH, 11);
        let ticks = axis_ticks(&rows[rows.len() - 2]);
        assert_eq!(ticks, vec![2, 14, 26, 38, 50]);
        let labels = rows.last().unwrap().to_string();
        assert_eq!(
            label_positions(rows.last().unwrap()),
            vec![1, 13, 25, 37, 49]
        );
        assert!(labels.ends_with("24"), "{labels}");
        assert!(rows[1].to_string().starts_with("15┤"), "{}", text(&rows));
    }

    #[test]
    fn compact_fallback_keeps_integer_time_slots_and_uniform_main_labels() {
        for width in 14..MIN_FIXED_INNER_WIDTH {
            let rows = lines(&at_half_hour(23, 30, |_, _| 10_000_000), width, 8);
            let rendered = text(&rows);
            assert!(rows[0].to_string().contains("紧凑"), "{width}: {rendered}");
            let ticks = axis_ticks(&rows[6]);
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
            let data = stems(&rows[5]);
            assert!(
                data.windows(2).all(|pair| pair[1] - pair[0] == 1),
                "{width}: {rendered}"
            );
            let expected = if width >= 26 {
                24
            } else if width >= 18 {
                16
            } else {
                12
            };
            assert_eq!(data.len(), expected, "{width}: {rendered}");
        }
    }

    #[test]
    fn real_half_hour_values_are_neither_split_nor_combined() {
        let usage = at_half_hour(23, 30, |hour, minute| match (hour, minute) {
            (0, 0) => 80,
            (0, 30) => 20,
            (1, 0) => 10,
            _ => 0,
        });
        let rows = lines(&usage, 51, 13);
        let rendered = text(&rows);
        let origin = axis_ticks(&rows[11])[0];
        let heights: Vec<_> = (0..4)
            .map(|slot| {
                rows[1..11]
                    .iter()
                    .filter(|row| stems(row).contains(&(origin + slot)))
                    .count()
            })
            .collect();
        assert_eq!(heights, vec![8, 2, 1, 0], "{rendered}");
        assert!(rows[0].to_string().contains("峰值 80"), "{rendered}");
    }

    #[test]
    fn dates_and_current_half_hour_boundaries_leave_yesterday_and_future_slots_empty() {
        for (hour, minute) in [(0, 0), (0, 30), (15, 0), (15, 30), (23, 30)] {
            let current = hour * 2 + minute / 30;
            let usage = at_half_hour(hour, minute, |h, m| {
                let slot = u32::from(h) * 2 + u32::from(m / 30);
                if slot > current {
                    999_000_000
                } else if matches!(slot, 4 | 29) {
                    0
                } else {
                    10_000_000
                }
            });
            let rows = lines(&usage, 51, 8);
            let rendered = text(&rows);
            let ticks = axis_ticks(&rows[6]);
            let data = stems(&rows[5]);
            for slot in 0..48 {
                let should_show = slot <= current as usize && !matches!(slot, 4 | 29);
                assert_eq!(
                    data.contains(&(ticks[0] + slot)),
                    should_show,
                    "{hour}:{minute:02}, slot {slot}: {rendered}"
                );
            }
            assert!(
                rows[0].to_string().contains("峰值 10.0M"),
                "yesterday must not affect today's peak: {rendered}"
            );
            assert!(
                !data.contains(&ticks[4]),
                "no data at the 24 boundary: {rendered}"
            );
        }
    }

    #[test]
    fn repeated_clock_coordinates_keep_real_half_hour_peaks_and_disclose_the_merge() {
        // Separate real instants with repeated display labels model the
        // reader's fall-back contract; no process-global timezone changes.
        let start = Local
            .with_ymd_and_hms(2026, 12, 6, 1, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        let usage = UsageStats {
            half_hourly_24h: vec![
                HalfHourUsage {
                    start_ms: start,
                    hour: 1,
                    minute: 0,
                    tokens: 10_000_000,
                },
                HalfHourUsage {
                    start_ms: start + 1_800_000,
                    hour: 1,
                    minute: 30,
                    tokens: 7_000_000,
                },
                HalfHourUsage {
                    start_ms: start + 3_600_000,
                    hour: 1,
                    minute: 0,
                    tokens: 20_000_000,
                },
                HalfHourUsage {
                    start_ms: start + 5_400_000,
                    hour: 1,
                    minute: 30,
                    tokens: 4_000_000,
                },
            ],
            ..UsageStats::default()
        };
        let rows = lines(&usage, 51, 15);
        let rendered = text(&rows);
        assert!(rows[0].to_string().contains("重复时刻取峰值"), "{rendered}");
        assert!(rows[0].to_string().contains("峰值 20.0M"), "{rendered}");
        assert_eq!(stems(&rows[12]), vec![4, 5], "{rendered}");
        let heights: Vec<_> = [4, 5]
            .into_iter()
            .map(|x| {
                rows[1..13]
                    .iter()
                    .filter(|row| stems(row).contains(&x))
                    .count()
            })
            .collect();
        assert_eq!(
            heights,
            vec![8, 2],
            "max, not repeated-clock sum: {rendered}"
        );
    }

    #[test]
    fn small_nonzero_usage_stays_visible_as_thin_stems() {
        let rows = lines(
            &at_half_hour(23, 30, |h, m| match (h, m) {
                (0, 0) => 80,
                (0, 30) => 5,
                (1, 0) => 1,
                _ => 0,
            }),
            51,
            5,
        );
        let rendered = text(&rows);
        assert!(stems(&rows[1]).is_empty(), "{rendered}");
        assert_eq!(stems(&rows[2]).len(), 3, "{rendered}");
        assert!(rows[0].to_string().contains("X10 峰值 80"), "{rendered}");
        assert!(rows[1].to_string().starts_with("10┤"), "{rendered}");
    }

    #[test]
    fn narrow_plots_label_grouped_half_hour_peaks_without_summing_usage() {
        for (width, period) in [(27, "1h"), (25, "1.5h")] {
            let rows = lines(
                &at_half_hour(23, 30, |h, m| {
                    if h == 0 && matches!(m, 0 | 30) {
                        10_000_000
                    } else {
                        0
                    }
                }),
                width,
                8,
            );
            let rendered = text(&rows);
            assert!(
                rendered.contains(&format!("{period}组峰值 10.0M")),
                "{rendered}"
            );
            assert!(!rendered.contains("20.0M"), "{rendered}");
            assert_eq!(stems(&rows[5]).len(), 1, "{rendered}");
        }
    }

    #[test]
    fn compact_y_numbers_share_one_multiplier_and_preserve_the_exact_peak_readout() {
        let rows = lines(&sample(), 51, 11);
        let rendered = text(&rows);
        assert!(
            rows[0].to_string().contains("X10M 峰值 113.8M"),
            "{rendered}"
        );
        let labels: Vec<_> = rows[1..rows.len() - 2]
            .iter()
            .map(|row| row.to_string().chars().take(2).collect::<String>())
            .filter(|label| !label.trim().is_empty())
            .collect();
        assert_eq!(labels, vec!["15", "10", " 5"], "{rendered}");
        assert!(stems(&rows[1]).is_empty(), "{rendered}");
        assert!(
            rows[rows.len() - 2].to_string().starts_with(" 0└"),
            "{rendered}"
        );
        let rows = lines(&at_half_hour(23, 30, |_, _| 150_000_000), 51, 11);
        let labels: Vec<_> = rows[1..rows.len() - 2]
            .iter()
            .map(|row| row.to_string().chars().take(2).collect::<String>())
            .filter(|label| !label.trim().is_empty())
            .collect();
        assert_eq!(labels, vec!["20", "15", "10", " 5"], "{}", text(&rows));
    }

    #[test]
    fn every_plot_with_two_rows_has_headroom_even_at_tiny_and_maximum_values() {
        for peak in [1, 80, 113_800_000, 150_000_000, u64::MAX] {
            for height in 5..=20 {
                let rows = lines(&at_half_hour(23, 30, |_, _| peak), 51, height);
                let rendered = text(&rows);
                assert!(
                    stems(&rows[1]).is_empty(),
                    "{peak}, height {height}: {rendered}"
                );
                assert_eq!(
                    stems(&rows[rows.len() - 3]).len(),
                    48,
                    "{peak}, height {height}: {rendered}"
                );
                assert!(rows.iter().all(|row| row.width() <= 51), "{rendered}");
                for label in Scale::new(peak).labels(height - 3).iter().flatten() {
                    assert!(
                        label.len() <= 2 && label.chars().all(|ch| ch.is_ascii_digit()),
                        "{peak}: {label}"
                    );
                }
            }
        }
    }

    #[test]
    fn short_plots_do_not_overlap_tick_labels_or_replace_the_zero_origin() {
        for height in 4..=6 {
            let rows = lines(&sample(), 51, height);
            let rendered = text(&rows);
            for row in &rows[1..rows.len() - 2] {
                assert!(row.to_string().matches('┤').count() <= 1, "{rendered}");
            }
            assert!(
                rows[rows.len() - 2].to_string().starts_with(" 0└"),
                "{rendered}"
            );
        }
    }

    #[test]
    fn idle_missing_and_failed_data_stay_readable() {
        let mut usage = at_half_hour(23, 30, |_, _| 0);
        let rows = lines(&usage, 51, 8);
        let flat = text(&rows);
        assert!(rows[0].to_string().contains("X10M 峰值 0"), "{flat}");
        assert!(rows[1].to_string().starts_with("20┤"), "{flat}");
        assert!(rows.iter().all(|row| stems(row).is_empty()), "{flat}");
        for label in ["00", "06", "12", "18", "24"] {
            assert!(flat.contains(label), "{flat}");
        }
        usage.half_hourly_24h.clear();
        assert_eq!(text(&lines(&usage, 42, 5)), " 暂无半小时用量");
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
