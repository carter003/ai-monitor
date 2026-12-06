//! One-line period summary for local token usage. Narrow panes drop the money
//! column before they wrap, and a wrapped row never splits an item.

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

fn item_spans(item: &SummaryItem, with_cost: bool) -> Vec<Span<'static>> {
    let mut spans = vec![
        Span::styled(item.label.clone(), Style::default().fg(MUTED)),
        Span::raw(" "),
        Span::styled(
            item.tokens.clone(),
            Style::default().fg(INK).add_modifier(Modifier::BOLD),
        ),
    ];
    if with_cost {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            item.cost.clone(),
            Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
        ));
    }
    spans
}

fn item_width(item: &SummaryItem, with_cost: bool) -> usize {
    let base = columns(&item.label) + 1 + columns(&item.tokens);
    if with_cost {
        base + 1 + columns(&item.cost)
    } else {
        base
    }
}

/// One row of whole items, padded out to `width` by widening the separators.
/// Only a single item wider than the pane can arrive here; it is truncated
/// whole rather than split.
fn row(
    items: &[SummaryItem],
    with_cost: bool,
    separator: Separator,
    width: usize,
) -> Line<'static> {
    let gaps = items.len().saturating_sub(1);
    let used = items
        .iter()
        .map(|item| item_width(item, with_cost))
        .sum::<usize>()
        + columns(separator.text) * gaps;
    if used > width {
        let item = &items[0];
        let text = if with_cost {
            format!("{} {} {}", item.label, item.tokens, item.cost)
        } else {
            format!("{} {}", item.label, item.tokens)
        };
        return Line::from(Span::raw(truncate(&text, width)));
    }
    let free = width - used;
    let extra = free.checked_div(gaps).unwrap_or(0);
    let remainder = free.checked_rem(gaps).unwrap_or(0);
    let mut spans = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            let pad = extra + usize::from(index - 1 < remainder);
            spans.push(if separator.muted {
                let left = 1 + pad / 2;
                let right = 1 + pad - pad / 2;
                Span::styled(
                    format!("{}│{}", " ".repeat(left), " ".repeat(right)),
                    Style::default().fg(MUTED),
                )
            } else {
                Span::raw(" ".repeat(columns(separator.text) + pad))
            });
        }
        spans.extend(item_spans(item, with_cost));
    }
    if gaps == 0 && free > 0 {
        spans.push(Span::raw(" ".repeat(free)));
    }
    Line::from(spans)
}

pub(super) fn lines(usage: &UsageStats, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![];
    }
    let totals = items(usage);
    // First form that fits on one line wins: money before padding before wrap.
    for (with_cost, separator) in [
        (true, RULE),
        (true, WIDE),
        (true, NARROW),
        (false, WIDE),
        (false, NARROW),
    ] {
        let used = totals
            .iter()
            .map(|item| item_width(item, with_cost))
            .sum::<usize>()
            + columns(separator.text) * (totals.len() - 1);
        if used <= width {
            return vec![row(&totals, with_cost, separator, width)];
        }
    }
    // Greedy wrap of whole items, one space between them.
    let mut result = Vec::new();
    let mut current: Vec<SummaryItem> = Vec::new();
    let mut used = 0usize;
    for item in totals {
        let item_width = item_width(&item, false);
        if !current.is_empty() && used + 1 + item_width > width {
            result.push(row(&current, false, NARROW, width));
            current.clear();
            used = 0;
        }
        used += item_width + usize::from(!current.is_empty());
        current.push(item);
    }
    if !current.is_empty() {
        result.push(row(&current, false, NARROW, width));
    }
    result
}
