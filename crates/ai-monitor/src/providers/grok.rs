//! xAI CLI billing payloads (`cli-chat-proxy.grok.com/v1/billing`), the endpoint
//! the official Grok CLI and omp read SuperGrok quota from. Two documents:
//! `?format=credits` carries the weekly period, the bare URL the monthly pool.
//!
//! A missing weekly counter is *inferred*, never an observed zero: a unified
//! billing account may still be enforced by its monthly pool, so an inferred
//! week is only reported when the account itself confirms there is no monthly
//! limit.
use super::parse::{decimals, safe_label, timestamp};
use crate::model::{Card, FetchError, Meter, window_label};
use serde_json::Value;

const TITLE: &str = "SuperGrok";
const MIN_PERIOD: i64 = 86400;
const MAX_PERIOD: i64 = 31 * 86400;

pub fn parse(weekly: &Value, monthly: Option<&Value>, now: i64) -> Result<Vec<Card>, FetchError> {
    let weekly_config = config(weekly);
    let unified = weekly_config
        .and_then(|config| config.get("isUnifiedBillingUser"))
        .and_then(Value::as_bool);
    let monthly_config = monthly.and_then(config);
    let month = monthly_config.and_then(monthly_quota);
    let week = weekly_config
        .and_then(|config| weekly_quota(config, now))
        .filter(|week| {
            !week.inferred
                || unified == Some(false)
                || monthly_config
                    .is_some_and(|config| amount(config.get("monthlyLimit")) == Some(0.0))
        });

    let mut meters = Vec::new();
    if let Some(week) = &week {
        meters.push(Meter::from_used(
            window_label(week.end - week.start),
            week.used,
            Some(week.end),
            week.decimals,
        )?);
        let products = weekly_config
            .and_then(|config| config.get("productUsage"))
            .and_then(Value::as_array);
        for entry in products.into_iter().flatten() {
            let Some(product) = entry
                .get("product")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|product| !product.is_empty())
            else {
                continue;
            };
            let raw = entry.get("usagePercent");
            // An absent per-product counter is what the CLI reports for an
            // untouched product; an out-of-range one is not a counter at all.
            let used = if raw.is_none_or(Value::is_null) {
                Some(0.0)
            } else {
                percent(raw)
            };
            let Some(used) = used else { continue };
            meters.push(Meter::from_used(
                product_label(product),
                used,
                Some(week.end),
                raw.map(decimals).unwrap_or(0),
            )?);
        }
    }
    // On-demand spend rides on whichever document the reported pool came from.
    let on_demand = if week.is_some() {
        weekly_config
    } else {
        monthly_config
    };
    if let Some(meter) = on_demand_meter(on_demand)? {
        meters.push(meter);
    }
    if let Some((used, limit, start, end)) = month {
        meters.push(Meter::from_used(
            window_label(end - start),
            (used / limit * 100.0).clamp(0.0, 100.0),
            Some(end),
            0,
        )?);
    }
    if meters.is_empty() {
        return Err(FetchError::new("Grok 未返回订阅额度"));
    }
    Ok(vec![Card {
        meters,
        ..Card::empty(TITLE)
    }])
}

/// Spend against a configured on-demand cap; without a cap there is no meter.
fn on_demand_meter(config: Option<&Value>) -> Result<Option<Meter>, FetchError> {
    let Some(config) = config else {
        return Ok(None);
    };
    let Some(cap) = amount(config.get("onDemandCap")).filter(|cap| *cap > 0.0) else {
        return Ok(None);
    };
    let Some(used) = amount(config.get("onDemandUsed")) else {
        return Ok(None);
    };
    Ok(Some(Meter::from_used(
        "按需",
        (used / cap * 100.0).clamp(0.0, 100.0),
        None,
        0,
    )?))
}

struct Week {
    start: i64,
    end: i64,
    used: f64,
    decimals: u8,
    /// `creditUsagePercent` was absent, so `used` is inferred from the period.
    inferred: bool,
}

fn weekly_quota(config: &Value, now: i64) -> Option<Week> {
    let period = config.get("currentPeriod")?;
    let kind = period.get("type").and_then(Value::as_str)?;
    if !kind.to_ascii_uppercase().contains("WEEK") {
        return None;
    }
    let start = timestamp(period.get("start")?)?;
    let end = timestamp(period.get("end")?)?;
    let duration = end.checked_sub(start)?;
    if !(MIN_PERIOD..=MAX_PERIOD).contains(&duration) {
        return None;
    }
    let raw = config.get("creditUsagePercent");
    let inferred = raw.is_none_or(Value::is_null);
    let used = if inferred {
        // Nothing measured yet: only a still-running period may read as unused.
        (start <= now && now < end).then_some(0.0)?
    } else {
        percent(raw)?
    };
    Some(Week {
        start,
        end,
        used,
        decimals: raw.map(decimals).unwrap_or(0),
        inferred,
    })
}

/// `(used, limit, start, end)`; a zero monthly limit is no pool at all.
fn monthly_quota(config: &Value) -> Option<(f64, f64, i64, i64)> {
    let start = timestamp(config.get("billingPeriodStart")?)?;
    let end = timestamp(config.get("billingPeriodEnd")?)?;
    if end <= start {
        return None;
    }
    let limit = amount(config.get("monthlyLimit"))?;
    let used = amount(config.get("used"))?;
    (limit > 0.0).then_some((used, limit, start, end))
}

fn config(value: &Value) -> Option<&Value> {
    value.get("config").filter(|config| config.is_object())
}

/// Money-like counters arrive wrapped as `{"val": n}`.
fn amount(value: Option<&Value>) -> Option<f64> {
    value?
        .get("val")?
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn percent(value: Option<&Value>) -> Option<f64> {
    value?
        .as_f64()
        .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
}

fn product_label(product: &str) -> String {
    match product {
        "GrokBuild" => "Build".into(),
        "Api" => "API".into(),
        other => safe_label(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const START: &str = "2029-12-12T00:00:00Z";
    const END: &str = "2029-12-19T00:00:00Z";

    fn weekly(used: Option<f64>, unified: bool) -> Value {
        let mut config = json!({
            "currentPeriod": {"type": "USAGE_PERIOD_TYPE_WEEKLY", "start": START, "end": END},
            "onDemandCap": {"val": 0},
            "onDemandUsed": {"val": 0},
            "isUnifiedBillingUser": unified,
        });
        if let Some(used) = used {
            config["creditUsagePercent"] = json!(used);
        }
        json!({ "config": config })
    }

    fn monthly(limit: f64, used: f64) -> Value {
        json!({"config": {
            "monthlyLimit": {"val": limit},
            "used": {"val": used},
            "billingPeriodStart": "2029-12-01T00:00:00Z",
            "billingPeriodEnd": "2030-01-01T00:00:00Z",
        }})
    }

    fn resets_at() -> Option<i64> {
        timestamp(&json!(END))
    }

    /// Fixtures are anchored to a fixed clock so period inference is stable.
    fn parse(weekly: &Value, monthly: Option<&Value>) -> Result<Vec<Card>, FetchError> {
        let now = timestamp(&json!("2029-12-15T00:00:00Z")).unwrap();
        super::parse(weekly, monthly, now)
    }

    #[test]
    fn weekly_credits_and_products_share_the_reported_period() {
        let mut response = weekly(Some(27.5), false);
        response["config"]["productUsage"] = json!([
            {"product": "GrokBuild", "usagePercent": 27.5},
            {"product": "Api", "usagePercent": 3.0},
            {"product": "Api", "usagePercent": 140.0},
            {"product": "  ", "usagePercent": 1.0},
            {"product": "Untouchable"},
        ]);
        let cards = parse(&response, None).unwrap();
        assert_eq!(cards[0].title, "SuperGrok");
        let meters = &cards[0].meters;
        assert_eq!(meters.len(), 4);
        assert_eq!(meters[0].label, "周");
        assert_eq!(meters[0].remaining, Some(72.5));
        assert_eq!(meters[0].decimals, 1);
        assert_eq!(meters[0].resets_at, resets_at());
        assert_eq!(meters[1].label, "Build");
        assert_eq!(meters[1].remaining, Some(72.5));
        assert_eq!(meters[2].label, "API");
        assert_eq!(meters[2].remaining, Some(97.0));
        assert_eq!(meters[2].resets_at, resets_at());
        // The CLI reports a product without a counter as untouched.
        assert_eq!(meters[3].label, "Untouchable");
        assert_eq!(meters[3].remaining, Some(100.0));
    }

    #[test]
    fn an_absent_weekly_counter_is_never_an_observed_zero() {
        // Unified billing with no monthly limit: nothing else can be enforced.
        let cards = parse(&weekly(None, true), Some(&monthly(0.0, 129.0))).unwrap();
        assert_eq!(cards[0].meters.len(), 1);
        assert_eq!(cards[0].meters[0].remaining, Some(100.0));
        assert_eq!(cards[0].meters[0].decimals, 0);

        // A monthly pool exists, so the unmeasured week must not be reported.
        let cards = parse(&weekly(None, true), Some(&monthly(100.0, 25.0))).unwrap();
        assert_eq!(cards[0].meters.len(), 1);
        assert_eq!(cards[0].meters[0].label, "31天");
        assert_eq!(cards[0].meters[0].remaining, Some(75.0));

        // The monthly document never arrived: the week stays unknown.
        assert!(parse(&weekly(None, true), None).is_err());
        // A measured week needs no such confirmation.
        assert!(parse(&weekly(Some(6.0), true), None).is_ok());
    }

    #[test]
    fn unknown_billing_mode_requires_confirmation_before_inferring_a_week() {
        for flag in [None, Some(json!(null)), Some(json!("false"))] {
            let mut response = weekly(None, false);
            let config = response["config"].as_object_mut().unwrap();
            config.remove("isUnifiedBillingUser");
            if let Some(value) = flag {
                config.insert("isUnifiedBillingUser".into(), value);
            }
            let cards = parse(&response, Some(&monthly(50.0, 50.0))).unwrap();
            assert_eq!(cards[0].meters.len(), 1);
            assert_eq!(cards[0].meters[0].remaining, Some(0.0));
            assert!(parse(&response, None).is_err());
            assert!(parse(&response, Some(&monthly(0.0, 0.0))).is_ok());
            response["config"]["creditUsagePercent"] = json!(25);
            assert_eq!(
                parse(&response, None).unwrap()[0].meters[0].remaining,
                Some(75.0)
            );
        }
    }

    #[test]
    fn unused_week_is_inferred_only_inside_the_period() {
        let response = weekly(None, false);
        let start = timestamp(&json!(START)).unwrap();
        let end = resets_at().unwrap();
        assert!(super::parse(&response, None, start - 1).is_err());
        assert!(super::parse(&response, None, start).is_ok());
        assert!(super::parse(&response, None, end - 1).is_ok());
        assert!(super::parse(&response, None, end).is_err());
    }

    #[test]
    fn a_measured_week_and_a_monthly_pool_are_reported_together() {
        let cards = parse(&weekly(Some(6.0), true), Some(&monthly(200.0, 50.0))).unwrap();
        let meters = &cards[0].meters;
        assert_eq!(meters.len(), 2);
        assert_eq!(meters[0].label, "周");
        assert_eq!(meters[0].remaining, Some(94.0));
        assert_eq!(meters[1].label, "31天");
        assert_eq!(meters[1].remaining, Some(75.0));
        assert_eq!(
            meters[1].resets_at,
            timestamp(&json!("2030-01-01T00:00:00Z"))
        );
    }

    #[test]
    fn on_demand_spend_needs_a_cap() {
        let cards = parse(&weekly(Some(6.0), false), None).unwrap();
        assert_eq!(cards[0].meters.len(), 1);
        let mut response = weekly(Some(6.0), false);
        response["config"]["onDemandCap"] = json!({"val": 20});
        response["config"]["onDemandUsed"] = json!({"val": 5});
        let cards = parse(&response, None).unwrap();
        assert_eq!(cards[0].meters.len(), 2);
        assert_eq!(cards[0].meters[1].label, "按需");
        assert_eq!(cards[0].meters[1].remaining, Some(75.0));
        assert_eq!(cards[0].meters[1].resets_at, None);
    }

    #[test]
    fn malformed_payloads_are_errors() {
        assert!(parse(&json!({}), None).is_err());
        assert!(parse(&json!({"config": {}}), None).is_err());
        assert!(parse(&json!({"config": null}), None).is_err());
        for used in [json!(140.0), json!(-1.0), json!("6")] {
            let mut response = weekly(Some(6.0), false);
            response["config"]["creditUsagePercent"] = used;
            assert!(parse(&response, None).is_err());
        }
        // An explicit null is the same absence, not a counter of zero.
        let mut absent = weekly(Some(6.0), false);
        absent["config"]["creditUsagePercent"] = json!(null);
        assert_eq!(
            parse(&absent, None).unwrap()[0].meters[0].remaining,
            Some(100.0)
        );
        let mut monthly_period = weekly(Some(6.0), false);
        monthly_period["config"]["currentPeriod"]["type"] = json!("USAGE_PERIOD_TYPE_MONTHLY");
        assert!(parse(&monthly_period, None).is_err());
        let mut inverted = weekly(Some(6.0), false);
        inverted["config"]["currentPeriod"]["end"] = json!(START);
        assert!(parse(&inverted, None).is_err());
        let mut too_long = weekly(Some(6.0), false);
        too_long["config"]["currentPeriod"]["end"] = json!("2030-03-01T00:00:00Z");
        assert!(parse(&too_long, None).is_err());
        // A monthly document without a usable pool is not an error by itself.
        assert!(parse(&weekly(Some(6.0), false), Some(&monthly(0.0, 0.0))).is_ok());
        assert!(parse(&weekly(Some(6.0), false), Some(&json!({}))).is_ok());
    }
}
