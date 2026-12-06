//! Two-line period summary: compact, centered groups of vertical labels beside
//! right-aligned token and money values. A pane that cannot fit all five periods wraps
//! whole groups (a token row and its money row); no line overflows.

use super::{CYAN, INK, MUTED, columns, compact, money, truncate};
use crate::model::UsageStats;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

#[cfg(test)]
mod tests;

#[derive(Clone)]
struct SummaryItem {
    labels: [String; 2],
    tokens: String,
    cost: String,
}

fn items(usage: &UsageStats) -> [SummaryItem; 5] {
    let days = usage.running_days;
    let day_width = days.to_string().len().max(columns("天"));
    let average_tokens = usage.all_total.tokens.checked_div(days).unwrap_or(0);
    let average_cost = if days == 0 {
        0
    } else {
        (usage.all_total.cost / days as f64).round().max(0.0) as u64
    };

    [
        SummaryItem {
            labels: ["当".into(), "日".into()],
            tokens: compact(usage.day_total.tokens),
            cost: money(usage.day_total.cost),
        },
        SummaryItem {
            labels: ["本".into(), "周".into()],
            tokens: compact(usage.week_total.tokens),
            cost: money(usage.week_total.cost),
        },
        SummaryItem {
            labels: ["本".into(), "月".into()],
            tokens: compact(usage.month_total.tokens),
            cost: money(usage.month_total.cost),
        },
        SummaryItem {
            labels: [
                format!("累 {days:>day_width$}"),
                format!("计 {}天", " ".repeat(day_width - columns("天"))),
            ],
            tokens: compact(usage.all_total.tokens),
            cost: money(usage.all_total.cost),
        },
        SummaryItem {
            labels: ["平".into(), "均".into()],
            tokens: compact(average_tokens),
            cost: format!("${average_cost}"),
        },
    ]
}

/// Between two items; `muted` renders the separator as a dimmed rule instead
/// of plain padding.
#[derive(Clone, Copy)]
struct Separator {
    text: &'static str,
    muted: bool,
}

const RULE: Separator = Separator {
    text: " │ ",
    muted: true,
};
const WIDE: Separator = Separator {
    text: "  ",
    muted: false,
};
const NARROW: Separator = Separator {
    text: " ",
    muted: false,
};

fn cell_width(item: &SummaryItem) -> usize {
    label_width(item) + 1 + columns(&item.tokens).max(columns(&item.cost))
}

fn label_width(item: &SummaryItem) -> usize {
    item.labels
        .iter()
        .map(|label| columns(label))
        .max()
        .unwrap_or(0)
}

fn metrics_row(
    items: &[SummaryItem],
    widths: &[usize],
    money_row: bool,
    separator: Separator,
) -> Line<'static> {
    let mut spans = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let cell = widths[index];
        // Keep the label next to a compact numeric column. Extra cell width
        // belongs outside the group, not between its label and values.
        let content = cell_width(item).min(cell);
        let padding = cell - content;
        let left_pad = padding / 2;
        spans.push(Span::raw(" ".repeat(left_pad)));
        if content == 1 {
            spans.push(Span::styled("…", Style::default().fg(MUTED)));
        } else {
            let label_cols = label_width(item).min(content.saturating_sub(2));
            let label = truncate(&item.labels[usize::from(money_row)], label_cols);
            let label_pad = label_cols - columns(&label);
            let value_cols = content.saturating_sub(label_cols + 1);
            let raw_value = if money_row { &item.cost } else { &item.tokens };
            // An incomplete number could be mistaken for a smaller amount.
            let value = if columns(raw_value) <= value_cols {
                raw_value.as_str()
            } else {
                "…"
            };
            let color = if money_row { CYAN } else { INK };
            spans.push(Span::styled(label, Style::default().fg(MUTED)));
            spans.push(Span::raw(
                " ".repeat(label_pad + 1 + value_cols - columns(value)),
            ));
            spans.push(Span::styled(
                value.to_owned(),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
        }
        spans.push(Span::raw(" ".repeat(padding - left_pad)));
        if index + 1 < items.len() {
            spans.push(if separator.muted {
                Span::styled(separator.text, Style::default().fg(MUTED))
            } else {
                Span::raw(separator.text)
            });
        }
    }
    Line::from(spans)
}

fn push_group(
    items: &[SummaryItem],
    widths: &[usize],
    width: usize,
    separator: Separator,
    result: &mut Vec<Line<'static>>,
) {
    let used =
        widths.iter().sum::<usize>() + columns(separator.text) * items.len().saturating_sub(1);
    let spare = width.saturating_sub(used);
    // Share spare columns among all periods instead of leaving a blank tail.
    // Both rows use the same cells, so separators and numeric right edges align.
    let widths: Vec<_> = widths
        .iter()
        .enumerate()
        .map(|(index, cell)| cell + spare / items.len() + usize::from(index < spare % items.len()))
        .collect();
    result.push(metrics_row(items, &widths, false, separator));
    result.push(metrics_row(items, &widths, true, separator));
}

pub(super) fn lines(usage: &UsageStats, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![];
    }
    let totals = items(usage);
    // Prefer one pair of rows for all five periods, widest separator first.
    for separator in [RULE, WIDE, NARROW] {
        let widths: Vec<usize> = totals.iter().map(cell_width).collect();
        let used =
            widths.iter().sum::<usize>() + columns(separator.text) * totals.len().saturating_sub(1);
        if used <= width {
            let mut result = Vec::with_capacity(2);
            push_group(&totals, &widths, width, separator, &mut result);
            return result;
        }
    }
    // Otherwise wrap whole groups, keeping token and money rows paired.
    let sep_width = columns(NARROW.text);
    let mut result = Vec::new();
    let mut group: Vec<SummaryItem> = Vec::new();
    let mut widths: Vec<usize> = Vec::new();
    let mut used = 0usize;
    for item in totals {
        let cell = cell_width(&item).min(width);
        if !group.is_empty() && used + sep_width + cell > width {
            push_group(&group, &widths, width, NARROW, &mut result);
            group.clear();
            widths.clear();
            used = 0;
        }
        used += cell + usize::from(!group.is_empty()) * sep_width;
        group.push(item);
        widths.push(cell);
    }
    if !group.is_empty() {
        push_group(&group, &widths, width, NARROW, &mut result);
    }
    result
}
