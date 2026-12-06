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
fn summaries_are_peers_above_a_full_width_model_table() {
    let usage = usage();
    let rendered = lines(&usage, 120, 40);
    let text = text(&rendered);
    let summary = rendered[0].to_string();
    for label in ["当日", "本周", "本月", "累计12天", "平均"] {
        assert_eq!(summary.matches(label).count(), 1, "{summary}");
    }
    assert!(!text.contains("历史累计"), "{text}");
    assert!(text.contains("126.3B") && text.contains("$318.6"), "{text}");
    assert!(text.contains("模型用量 · 最近24小时"), "{text}");
    assert!(text.contains("本月模型 · Token TOP 1"), "{text}");
    // Both tables come from the same renderer, so they share one header.
    assert_eq!(text.matches("IN(缓存)").count(), 2, "{text}");
    assert_eq!(text.matches("THINK").count(), 2, "{text}");
    // Names are capped at 14 columns so every numeric column survives.
    assert!(text.contains("deepseek-v4-fl"), "{text}");
    assert!(!text.contains("deepseek/"), "{text}");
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
fn an_empty_month_uses_only_space_left_after_recent_models() {
    let mut usage = usage();
    usage.month_models.clear();
    let summary_height = summary::lines(&usage, 120).len();
    for available in 4..=7 {
        let height = summary_height + available;
        let rendered = lines(&usage, 120, height);
        let rendered_text = text(&rendered);
        assert!(rendered.len() <= height, "{rendered_text}");
        assert!(rendered_text.contains("deepseek-v4-fl"), "{rendered_text}");
        assert_eq!(
            rendered_text.contains("暂无本月用量记录"),
            available >= 7,
            "{available}: {rendered_text}"
        );
    }
}

#[test]
fn an_empty_recent_period_uses_only_space_left_after_monthly_models() {
    let mut usage = usage();
    usage.models.clear();
    let summary_height = summary::lines(&usage, 120).len();
    for available in 4..=7 {
        let height = summary_height + available;
        let rendered = lines(&usage, 120, height);
        let rendered_text = text(&rendered);
        assert!(rendered.len() <= height, "{rendered_text}");
        assert!(rendered_text.contains("gpt-6-astra"), "{rendered_text}");
        assert_eq!(
            rendered_text.contains("暂无用量记录"),
            available >= 7,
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
