use super::{TokenRates, UsageCostResult};
use std::collections::HashMap;
use std::sync::LazyLock;
use time::{Date, OffsetDateTime, macros::datetime};

mod catalog;

// Each boundary is midnight Pacific, during standard time on all three dates.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::tui) enum PricingPeriod {
    #[default]
    Verified,
    SolPromotionEnded,
    SpecializedPromotionUnconfirmed,
    UltrafastList,
}

impl PricingPeriod {
    pub(in crate::tui) fn at(now: OffsetDateTime) -> Self {
        if now >= datetime!(2027-03-01 00:00 -08:00) {
            Self::UltrafastList
        } else if now >= datetime!(2027-01-01 00:00 -08:00) {
            Self::SpecializedPromotionUnconfirmed
        } else if now >= datetime!(2026-12-01 00:00 -08:00) {
            Self::SolPromotionEnded
        } else {
            Self::Verified
        }
    }

    pub(in crate::tui) fn current() -> Self {
        Self::at(OffsetDateTime::now_utc())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServiceTier {
    Standard,
    Fast,
    Flex,
    Batch,
    Ultrafast,
    Scale,
}

impl ServiceTier {
    fn observed(value: Option<&str>, result: &mut UsageCostResult) -> Self {
        let value = value.unwrap_or_default().trim();
        match value.to_ascii_lowercase().replace('_', "-").as_str() {
            "standard" | "default" | "codex-default" => Self::Standard,
            "priority" | "fast" => Self::Fast,
            "flex" => Self::Flex,
            "batch" => Self::Batch,
            "ultrafast" => Self::Ultrafast,
            "scale" => Self::Scale,
            "" | "auto" => {
                result.add_incomplete_reason("service_tier_unresolved");
                Self::Standard
            }
            _ => {
                result.add_incomplete_reason(format!("unrecognized_service_tier:{value}"));
                Self::Standard
            }
        }
    }
}

#[derive(Clone, Copy)]
enum ContextRates {
    Flat(TokenRates),
    ShortOnly(TokenRates),
    Split(TokenRates, TokenRates),
}

impl ContextRates {
    fn select(self, request_input: Option<u64>) -> Option<TokenRates> {
        let long = request_input.is_some_and(|tokens| tokens > 272_000);
        match self {
            Self::Flat(rates) => Some(rates),
            Self::ShortOnly(rates) => (!long).then_some(rates),
            Self::Split(short, extended) => Some(if long { extended } else { short }),
        }
    }
}

enum Promotion {
    None,
    LastVerifiedUntil(PricingPeriod),
    IntroductoryUltrafast,
}

struct Model {
    ids: &'static [&'static str],
    tiers: &'static [(ServiceTier, ContextRates)],
    promotion: Promotion,
}

const fn model(
    ids: &'static [&'static str],
    tiers: &'static [(ServiceTier, ContextRates)],
) -> Model {
    Model {
        ids,
        tiers,
        promotion: Promotion::None,
    }
}

impl Model {
    const fn promotion(mut self, promotion: Promotion) -> Self {
        self.promotion = promotion;
        self
    }
}

static BY_ID: LazyLock<HashMap<&str, &Model>> = LazyLock::new(|| {
    catalog::MODELS
        .iter()
        .flat_map(|model| model.ids.iter().map(move |&id| (id, model)))
        .collect()
});

fn dated_family(id: &str) -> Option<&str> {
    let (family, suffix) = id.split_at_checked(id.len().checked_sub(11)?)?;
    let date = suffix.strip_prefix('-')?;
    Date::parse(
        date,
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .ok()?;
    Some(family)
}

pub(super) fn rates_for_request(
    model_id: &str,
    service_tier: Option<&str>,
    request_input: Option<u64>,
    period: PricingPeriod,
    result: &mut UsageCostResult,
) -> Option<TokenRates> {
    let id = model_id
        .trim()
        .rsplit('/')
        .next()?
        .to_ascii_lowercase()
        .replace('_', "-");
    // Current deployments use ft:base:org:..., older deployments used base:ft-org-....
    let fine_tuned_id = if let Some(deployment) = id.strip_prefix("ft:") {
        Some(format!("ft:{}", deployment.split(':').next()?))
    } else {
        id.split_once(":ft-").map(|(base, _)| format!("ft:{base}"))
    };
    let id = fine_tuned_id.as_deref().unwrap_or(&id);
    let model = if let Some(model) = BY_ID.get(id) {
        model
    } else {
        let family = dated_family(id)?;
        if dated_family(family).is_some() || id.starts_with("ft:") {
            return None;
        }
        let model = BY_ID.get(family)?;
        result.add_incomplete_reason("undocumented_snapshot_family_rate");
        model
    };
    let tier = ServiceTier::observed(service_tier, result);
    let rates = model
        .tiers
        .iter()
        .find(|(mode, _)| *mode == tier)
        .and_then(|(_, rates)| rates.select(request_input));
    let Some(rates) = rates else {
        result.add_incomplete_reason("model_tier_or_context_unpriced");
        return None;
    };
    match model.promotion {
        Promotion::LastVerifiedUntil(end) if period >= end => {
            result.add_incomplete_reason("promotion_rate_unconfirmed");
        }
        Promotion::IntroductoryUltrafast
            if tier == ServiceTier::Ultrafast && period < PricingPeriod::UltrafastList =>
        {
            // The introductory rate is 3x Standard. The published list rate is 6x.
            return Some(rates.scaled(0.5));
        }
        _ => {}
    }
    Some(rates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_catalog_id_is_unique_and_has_one_standard_rate() {
        let mut ids = HashSet::new();
        for model in catalog::MODELS {
            for &id in model.ids {
                assert!(ids.insert(id), "duplicate model or alias {id}");
            }
            assert!(
                model
                    .tiers
                    .iter()
                    .any(|(tier, _)| *tier == ServiceTier::Standard)
            );
            for (i, (tier, _)) in model.tiers.iter().enumerate() {
                assert!(
                    !model.tiers[..i].iter().any(|(other, _)| other == tier),
                    "duplicate tier for {}",
                    model.ids[0]
                );
            }
        }
    }
}
