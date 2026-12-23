use super::{RequestUsageRecord, TokenRates};

// Native MSP with providerId "meta". Never match OpenCode or local aliases.
pub(super) const BACKEND: &str = "muse/meta";

// https://dev.meta.ai/docs/pricing-rate-limits (standard, USD per million)
pub(super) fn rates(
    record: &RequestUsageRecord,
    input: Option<u64>,
    tier: Option<&str>,
) -> Option<TokenRates> {
    if record.provider.as_deref() != Some(BACKEND)
        || !matches!(tier, None | Some("standard"))
        || (record.input_tokens == 0 && record.output_tokens == 0)
        || record.cached_input_tokens > record.input_tokens
        || record.incomplete_reasons.iter().any(|s| {
            matches!(
                s.as_str(),
                "requested_model_assumed"
                    | "observed_model_missing"
                    | "input_tokens_missing"
                    | "output_tokens_missing"
                    | "cached_input_tokens_missing"
                    | "inconsistent_muse_counters"
            )
        })
    {
        return None;
    }
    let model = record.model_id.as_deref()?;
    Some(match model {
        "muse-wonder-1.0" => TokenRates::new(4., 0.20, 20.),
        "muse-spark-1.1" | "muse-spark-1.2" | "muse-spark-1.3" => TokenRates::new(1.25, 0.15, 4.25),
        "muse-ember-1.1" => TokenRates::new(0.07, 0.002, 0.35),
        "muse-ember-1.0" if input? > 200_000 => TokenRates::new(0.30, 0.012, 1.50),
        "muse-ember-1.0" => TokenRates::new(0.10, 0.004, 0.50),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{PricingPeriod, Provider, UsageCostResult, estimate_cost_result};
    use super::*;
    fn cost(r: &RequestUsageRecord) -> UsageCostResult {
        estimate_cost_result(
            r.usage(),
            std::slice::from_ref(r),
            Provider::Muse,
            Some("muse-wonder-1.0"),
            None,
            PricingPeriod::Verified,
        )
        .unwrap()
    }
    fn ember() -> RequestUsageRecord {
        RequestUsageRecord {
            provider: Some(BACKEND.into()),
            model_id: Some("muse-ember-1.0".into()),
            input_tokens: 200000,
            cached_input_tokens: 100000,
            output_tokens: 1000,
            ..Default::default()
        }
    }
    #[test]
    fn muse_empty_usage_preserves_reported_spend_without_inventing_a_price() {
        let mut r = RequestUsageRecord {
            provider: Some(BACKEND.into()),
            model_id: Some("muse-wonder-1.0".into()),
            reported_turn_usd: Some(0.into()),
            ..Default::default()
        };
        let empty = cost(&r);
        assert_eq!(empty.amount(), None);
        assert_eq!(empty.spend_amount(), Some(0.0));
        r.reported_turn_usd = None;
        r.reported_turn_usd_partial = Some(2.into());
        let partial = cost(&r);
        assert_eq!(partial.amount(), Some(2.0));
        assert!(partial.is_partial());
    }

    #[test]
    fn muse_ember_counts_cache_for_whole_request_tier() {
        let mut r = ember();
        assert!(!cost(&r).is_incomplete());
        assert!((cost(&r).amount().unwrap() - 0.0109).abs() < 1e-12);
        assert_eq!(cost(&r).spend_usd, None);
        r.input_tokens += 1;
        r.reported_turn_usd = Some(0.into());
        let c = cost(&r);
        assert_eq!(c.spend_usd, Some(0.));
        assert!((c.amount().unwrap() - 0.0327003).abs() < 1e-12);
        r.reported_turn_usd = Some(1.into());
        assert_eq!(cost(&r).amount(), Some(1.));
    }
    #[test]
    fn muse_requires_backend_model_and_ember_request_boundary() {
        let mut r = ember();
        r.incomplete_reasons
            .push("request_boundaries_unknown".into());
        assert_eq!(cost(&r).amount(), None);
        r.model_id = Some("muse-ember-1.1".into());
        assert!(cost(&r).amount().is_some());
        r.provider = Some("local".into());
        assert_eq!(cost(&r).amount(), None);
        r = ember();
        r.model_id = None;
        assert_eq!(cost(&r).amount(), None);
    }
}
