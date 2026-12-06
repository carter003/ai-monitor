//! Two-line period summary for local token usage: tokens above, money directly
//! below in the same columns. A pane that cannot fit all five periods wraps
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
    label: String,
    tokens: String,
    cost: String,
}

fn items(usage: &UsageStats) -> [SummaryItem; 5] {
    let days = usage.running_days;
    let average_tokens = usage.all_total.tokens.checked_div(days).unwrap_or(0);
    let average_cost = if days == 0 {
        0
    } else {
        (usage.all_total.cost / days as f64).round().max(0.0) as u64
    };

    [
        SummaryItem {
            label: "当日".into(),
            tokens: compact(usage.day_total.tokens),
            cost: money(usage.day_total.cost),
        },
        SummaryItem {
            label: "本周".into(),
            tokens: compact(usage.week_total.tokens),
            cost: money(usage.week_total.cost),
        },
        SummaryItem {
            label: "本月".into(),
            tokens: compact(usage.month_total.tokens),
            cost: money(usage.month_total.cost),
        },
        SummaryItem {
            label: format!("累计{days}天"),
            tokens: compact(usage.all_total.tokens),
            cost: money(usage.all_total.cost),
        },
        SummaryItem {
            label: "平均".into(),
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
    columns(&item.label) + 1 + columns(&item.tokens).max(columns(&item.cost))
}

fn metrics_row(
    items: &[SummaryItem],
    widths: &[usize],
    money_row: bool,
    separator: Separator,
    width: usize,
) -> Line<'static> {
    let mut spans = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let cell = widths[index];
        let raw_label = if money_row {
            " ".repeat(columns(&item.label))
        } else {
            item.label.clone()
        };
        let label = truncate(&raw_label, cell.saturating_sub(1));
        let raw_value = if money_row {
            item.cost.clone()
        } else {
            item.tokens.clone()
        };
        let value = truncate(&raw_value, cell.saturating_sub(columns(&label) + 1));
        let label_width = columns(&label);
        let value_width = columns(&value);
        let color = if money_row { CYAN } else { INK };
        spans.push(Span::styled(label, Style::default().fg(MUTED)));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            value,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
        let pad = cell.saturating_sub(label_width + 1 + value_width);
        if pad > 0 {
            spans.push(Span::raw(" ".repeat(pad)));
        }
        if index + 1 < items.len() {
            spans.push(if separator.muted {
                Span::styled(separator.text, Style::default().fg(MUTED))
            } else {
                Span::raw(separator.text)
            });
        }
    }
    let used: usize = widths.iter().sum::<usize>()
        + columns(separator.text) * items.len().saturating_sub(1);
    if let Some(rest) = width.checked_sub(used)
        && rest > 0
    {
        spans.push(Span::raw(" ".repeat(rest)));
    }
    Line::from(spans)
}

fn push_group(
    items: &[SummaryItem],
    widths: &[usize],
    width: usize,
    result: &mut Vec<Line<'static>>,
) {
    result.push(metrics_row(items, widths, false, NARROW, width));
    result.push(metrics_row(items, widths, true, NARROW, width));
}

pub(super) fn lines(usage: &UsageStats, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![];
    }
    let totals = items(usage);
    // Prefer one pair of rows for all five periods, widest separator first.
    for separator in [RULE, WIDE, NARROW] {
        let widths: Vec<usize> = totals.iter().map(cell_width).collect();
        let used = widths.iter().sum::<usize>()
            + columns(separator.text) * totals.len().saturating_sub(1);
        if used <= width {
            return vec![
                metrics_row(&totals, &widths, false, separator, width),
                metrics_row(&totals, &widths, true, separator, width),
            ];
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
            push_group(&group, &widths, width, &mut result);
            group.clear();
            widths.clear();
            used = 0;
        }
        used += cell + usize::from(!group.is_empty()) * sep_width;
        group.push(item);
        widths.push(cell);
    }
    if !group.is_empty() {
        push_group(&group, &widths, width, &mut result);
    }
    result
}
