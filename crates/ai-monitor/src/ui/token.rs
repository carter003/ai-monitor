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

/// Keep recent model rows first; empty-state notes only use spare rows.
pub(super) fn lines(usage: &UsageStats, width: u16, height: usize) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return vec![];
    }
    let width = width as usize;
    let summary = summary::lines(usage, width);
    let max24 = usage.models.len().min(5);
    let max30 = usage.month_models.len().min(10);
    let section_rows = |n: usize| if n == 0 { 0 } else { 3 + n };
    for n24 in (0..=max24).rev() {
        for n30 in (0..=max30).rev() {
            let needed = summary.len() + section_rows(n24) + section_rows(n30);
            if needed <= height {
                return build(usage, width, &summary, n24, n30, height - needed);
            }
        }
    }
    summary.into_iter().take(height).collect()
}

/// A populated section is one blank row, one heading and a table that carries
/// its own header row. Empty sections use only unreserved rows.
fn build(
    usage: &UsageStats,
    width: usize,
    summary: &[Line<'static>],
    n24: usize,
    n30: usize,
    mut spare_rows: usize,
) -> Vec<Line<'static>> {
    let mut reserve_empty_section = || {
        if spare_rows < 3 {
            return false;
        }
        spare_rows -= 3;
        true
    };
    let heading = |text: &str| {
        Line::styled(
            truncate(text, width),
            Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
        )
    };
    let note = |text: &str| Line::styled(truncate(text, width), Style::default().fg(MUTED));
    let mut result = summary.to_vec();
    if n24 > 0 || (usage.models.is_empty() && reserve_empty_section()) {
        result.push(Line::raw(""));
        let title = if n24 == 0 {
            " 模型用量 · 最近24小时".to_owned()
        } else {
            format!(" 模型用量 · 最近24小时 TOP {n24}")
        };
        result.push(heading(&title));
        if usage.models.is_empty() {
            result.push(note(" 暂无用量记录"));
        } else {
            result.extend(model_table(&usage.models, width, n24));
        }
    }
    if n30 > 0 || (usage.month_models.is_empty() && reserve_empty_section()) {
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
