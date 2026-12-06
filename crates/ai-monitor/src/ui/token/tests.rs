use super::*;
use crate::model::{ModelUsage, UsageStats, UsageTotal};

fn usage() -> UsageStats {
    UsageStats {
        models: vec![ModelUsage {
            model: "deepseek/deepseek-v4-flash".into(),
            input_total: 9_600_000,
            cache_read: 8_400_000,
            output: 400_000,
            reasoning: 120_000,
            cost: Some(3.5),
        }],
        month_models: vec![ModelUsage {
            model: "openai/gpt-6-astra".into(),
            input_total: 2_000_000,
            cache_read: 1_000_000,
            output: 300_000,
            reasoning: 50_000,
            cost: Some(12.0),
        }],
        day_total: UsageTotal {
            tokens: 1_400_000,
            cost: 1.25,
        },
        week_total: UsageTotal {
            tokens: 4_200_000,
            cost: 6.8,
        },
        month_total: UsageTotal {
            tokens: 18_700_000_000,
            cost: 31.05,
        },
        all_total: UsageTotal {
            tokens: 126_300_000_000,
            cost: 318.62,
        },
        running_days: 12,
        ..UsageStats::default()
    }
}

fn text(lines: &[Line<'_>]) -> String {
    lines
        .iter()
        .map(Line::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn summaries_are_peers_above_two_full_width_model_tables() {
    let usage = usage();
    let rendered = lines(&usage, 120, 40);
    let text = text(&rendered);
    let summary = rendered[0].to_string();
    for label in ["当", "累 12", "平"] {
        assert_eq!(summary.matches(label).count(), 1, "{summary}");
    }
    assert_eq!(summary.matches('本').count(), 2, "{summary}");
    let money = rendered[1].to_string();
    for label in ["日", "周", "月", "计 天", "均"] {
        assert_eq!(money.matches(label).count(), 1, "{money}");
    }
    assert!(money.contains("$318.6"), "{money}");
    assert!(!money.contains("当日"), "{money}");
    assert!(!text.contains("历史累计"), "{text}");
    assert!(text.contains("126.3B") && text.contains("$318.6"), "{text}");
    assert!(text.contains("模型用量 · 最近24小时"), "{text}");
    assert!(text.contains("本月模型 · Token TOP 1"), "{text}");
    // Both tables carry the same header; the summary owns no table column.
    assert_eq!(text.matches("IN(缓存)").count(), 2, "{text}");
    assert_eq!(text.matches("THINK").count(), 2, "{text}");
    // Both tables cap their name at 14 columns.
    assert!(text.contains("deepseek-v4-fl"), "{text}");
    assert!(text.contains("gpt-6-astra"), "{text}");
    assert!(!text.contains("openai/"), "{text}");
    assert!(!text.contains("deepseek/"), "{text}");
}

/// The 24H table is capped at five rows, matching the monthly table's format.
#[test]
fn recent_table_keeps_only_the_top_five_models() {
    let mut usage = usage();
    usage.models = (0..9)
        .map(|index| ModelUsage {
            model: format!("provider/24h-model-{index}"),
            input_total: (9 - index) * 1_000_000,
            cache_read: 0,
            output: 0,
            reasoning: 0,
            cost: None,
        })
        .collect();
    let rendered = lines(&usage, 120, 60);
    let text = text(&rendered);
    for index in 0..5 {
        assert!(text.contains(&format!("24h-model-{index}")), "{text}");
    }
    for index in 5..9 {
        assert!(!text.contains(&format!("24h-model-{index}")), "{text}");
    }
    assert!(text.contains("模型用量 · 最近24小时 TOP 5"), "{text}");
}

#[test]
fn summaries_adapt_to_width_without_overflow() {
    let usage = usage();
    for width in 1..=220u16 {
        for height in [usize::MAX, 40, 12, 3, 1] {
            for row in lines(&usage, width, height) {
                assert!(row.width() <= width as usize, "{width}x{height}: {row}");
            }
        }
    }
}

#[test]
fn empty_sections_only_use_spare_rows_after_the_summary() {
    let mut empty = usage();
    empty.models.clear();
    empty.month_models.clear();
    let summary_height = summary::lines(&empty, 120).len();
    for available in 2..=9 {
        let height = summary_height + available;
        let rendered = lines(&empty, 120, height);
        let rendered_text = text(&rendered);
        assert!(rendered.len() <= height, "{available}: {rendered_text}");
        // Each empty section needs three spare rows; the 24H one comes first.
        assert_eq!(
            rendered_text.contains("暂无用量记录"),
            available >= 3,
            "{available}: {rendered_text}"
        );
        assert_eq!(
            rendered_text.contains("暂无本月用量记录"),
            available >= 6,
            "{available}: {rendered_text}"
        );
    }

    let sample = usage();
    let summary_height = summary::lines(&sample, 120).len();
    for available in 2..=9 {
        let height = summary_height + available;
        let rendered_text = text(&lines(&sample, 120, height));
        // The 24H table (one model) precedes the monthly one, so the latter
        // needs room for the summary, the 24H section and its own section.
        assert_eq!(
            rendered_text.contains("gpt-6-astra"),
            available >= 8,
            "{available}: {rendered_text}"
        );
    }
}

#[test]
fn model_table_keeps_total_and_cost_on_narrow_views() {
    let usage = usage();
    for width in 26..=40 {
        let rendered = text(&model_table(&usage.models, width, 6));
        assert!(rendered.contains("合计"), "{width}: {rendered}");
        assert!(rendered.contains("COST"), "{width}: {rendered}");
        assert!(rendered.contains("10.0M") && rendered.contains("$3.50"));
    }
}
