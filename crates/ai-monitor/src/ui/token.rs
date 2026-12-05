//! Local usage presentation only. SQL, pricing, cache accounting and provider
//! polling stay in their existing owners. All geometry is in terminal cells.

use super::{CYAN, GREEN, INK, MUTED, columns, compact, truncate};
use crate::model::{ModelUsage, UsageStats};
use ratatui::{
    style::{Modifier, Style},
    text::Line,
};

mod model_table;
use model_table::model_table;
mod summary;

#[cfg(test)]
mod tests;

/// The 24H table keeps its rows before the monthly one gives any up.
pub(super) fn lines(usage: &UsageStats, width: u16, height: usize) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return vec![];
    }
    let width = width as usize;
    let summary = summary::lines(usage, width);
    let max24 = usage.models.len().min(6);
    let max30 = usage.month_models.len().min(10);
    let section_rows = |n: usize, list_len: usize| -> usize {
        if list_len == 0 {
            2
        } else if n == 0 {
            0
        } else {
            2 + n
        }
    };
    let cost = |n24: usize, n30: usize| -> usize {
        let s24 = section_rows(n24, usage.models.len());
        let s30 = section_rows(n30, usage.month_models.len());
        summary.len() + s24 + s30 + usize::from(s24 > 0) + usize::from(s30 > 0)
    };
    for n24 in (0..=max24).rev() {
        for n30 in (0..=max30).rev() {
            if cost(n24, n30) <= height {
                return build(usage, width, &summary, n24, n30);
            }
        }
    }
    summary.into_iter().take(height).collect()
}

/// A section is one blank row, one heading and a table that carries its own
/// header row; a section without rows is not drawn at all.
fn build(
    usage: &UsageStats,
    width: usize,
    summary: &[Line<'static>],
    n24: usize,
    n30: usize,
) -> Vec<Line<'static>> {
    let heading = |text: &str| {
        Line::styled(
            truncate(text, width),
            Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
        )
    };
    let note = |text: &str| Line::styled(truncate(text, width), Style::default().fg(MUTED));
    let mut result = summary.to_vec();
    if n24 > 0 || usage.models.is_empty() {
        result.push(Line::raw(""));
        result.push(heading(" 模型用量 · 最近24小时"));
        if usage.models.is_empty() {
            result.push(note(" 暂无用量记录"));
        } else {
            result.extend(model_table(&usage.models, width, n24));
        }
    }
    if n30 > 0 || usage.month_models.is_empty() {
        result.push(Line::raw(""));
        let title = if n30 == 0 {
            " 本月模型 · Token".to_owned()
        } else {
            format!(" 本月模型 · Token TOP {n30}")
        };
        result.push(heading(&title));
        if usage.month_models.is_empty() {
            result.push(note(" 暂无本月用量记录"));
        } else {
            result.extend(model_table(&usage.month_models, width, n30));
        }
    }
    result
}

fn money(value: f64) -> String {
    if value >= 1_000. {
        format!("${value:.0}")
    } else if value >= 100. {
        format!("${value:.1}")
    } else {
        format!("${value:.2}")
    }
}
