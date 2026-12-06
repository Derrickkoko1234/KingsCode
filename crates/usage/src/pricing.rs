//! Model prices: parses LiteLLM's `model_prices_and_context_window.json` into per-token rates
//! (with fast tiers and long-context tiers) and prices usage records against them.

use std::collections::{BTreeMap, HashMap};

use kingscode_protocol::{UsageCategoryCost, UsageCostSource, UsagePriceOverride};
use serde_json::{Map, Value};

use crate::records::{Speed, UsageRecord, UsageRollup, prompt_tokens};

/// USD per token for each token category.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TokenRates {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_creation: f64,
    cache_creation_1h: f64,
}

impl TokenRates {
    fn scaled(self, multiple: f64) -> Self {
        Self {
            input: self.input * multiple,
            output: self.output * multiple,
            cache_read: self.cache_read * multiple,
            cache_creation: self.cache_creation * multiple,
            cache_creation_1h: self.cache_creation_1h * multiple,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpeedRates {
    standard: TokenRates,
    fast: Option<TokenRates>,
    ultrafast: Option<TokenRates>,
}

/// Rates for one model; tiers apply when a call's prompt exceeds their threshold.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ModelRate {
    base: SpeedRates,
    /// Highest threshold first.
    context_tiers: Vec<(u64, SpeedRates)>,
}

pub(crate) type RateTable = HashMap<String, ModelRate>;

fn finite(entry: &Map<String, Value>, key: &str) -> Option<f64> {
    entry
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

/// Reads `input_cost_per_token{suffix}` and friends. Missing cache prices scale the standard
/// rates' cache ratios, or fall back to the input price.
fn read_token_rates(
    entry: &Map<String, Value>,
    suffix: &str,
    standard: Option<&TokenRates>,
    output_fallback: Option<f64>,
) -> Option<TokenRates> {
    let Some(input) = finite(entry, &format!("input_cost_per_token{suffix}")) else {
        return None;
    };
    let output = match (
        finite(entry, &format!("output_cost_per_token{suffix}")),
        output_fallback,
    ) {
        (Some(output), _) | (None, Some(output)) => output,
        (None, None) => return None,
    };
    let cache_rate = |name: &str, pick: fn(&TokenRates) -> f64, fallback: f64| -> f64 {
        if let Some(value) = finite(entry, &format!("{name}{suffix}")) {
            return value;
        }
        match standard {
            Some(standard) if standard.input > 0.0 => pick(standard) / standard.input * input,
            _ => fallback,
        }
    };
    let cache_creation = cache_rate(
        "cache_creation_input_token_cost",
        |rates| rates.cache_creation,
        input,
    );
    Some(TokenRates {
        input,
        output,
        cache_read: cache_rate(
            "cache_read_input_token_cost",
            |rates| rates.cache_read,
            input,
        ),
        cache_creation,
        cache_creation_1h: cache_rate(
            "cache_creation_input_token_cost_above_1hr",
            |rates| rates.cache_creation_1h,
            cache_creation,
        ),
    })
}

/// `provider_specific_entry.fast` is a price multiple for the fast tier.
fn fast_multiplier(entry: &Map<String, Value>) -> Option<f64> {
    entry
        .get("provider_specific_entry")
        .and_then(Value::as_object)
        .and_then(|specific| finite(specific, "fast"))
        .filter(|multiple| *multiple > 0.0)
}

fn read_speed_rates(entry: &Map<String, Value>, standard: TokenRates, suffix: &str) -> SpeedRates {
    let fast = match fast_multiplier(entry) {
        Some(multiple) => Some(standard.scaled(multiple)),
        None => read_token_rates(entry, &format!("{suffix}_priority"), Some(&standard), None),
    };
    SpeedRates {
        standard,
        fast,
        ultrafast: read_token_rates(entry, &format!("{suffix}_ultrafast"), Some(&standard), None),
    }
}

/// Thresholds from keys like `input_cost_per_token_above_200k_tokens`.
fn context_thresholds(entry: &Map<String, Value>) -> Vec<String> {
    let mut thresholds: Vec<String> = Vec::new();
    for key in entry.keys() {
        let Some(rest) = key.strip_prefix("input_cost_per_token_above_") else {
            continue;
        };
        let Some(digits_end) = rest.find("k_tokens") else {
            continue;
        };
        let (digits, tail) = rest.split_at(digits_end);
        let tail = tail.trim_start_matches("k_tokens");
        let is_known_tail = tail.is_empty() || tail == "_priority" || tail == "_ultrafast";
        if digits.is_empty()
            || digits.len() > 7
            || !digits.bytes().all(|byte| byte.is_ascii_digit())
            || !is_known_tail
        {
            continue;
        }
        if !thresholds.iter().any(|known| known == digits) {
            thresholds.push(digits.to_string());
        }
    }
    thresholds
}

fn read_context_tiers(entry: &Map<String, Value>, base: TokenRates) -> Vec<(u64, SpeedRates)> {
    let mut tiers: Vec<(u64, SpeedRates)> = Vec::new();
    for threshold in context_thresholds(entry) {
        let Ok(thousands) = threshold.parse::<u64>() else {
            continue;
        };
        let suffix = format!("_above_{threshold}k_tokens");
        let standard = match read_token_rates(entry, &suffix, Some(&base), Some(base.output)) {
            Some(rates) => rates,
            None => base,
        };
        tiers.push((thousands * 1000, read_speed_rates(entry, standard, &suffix)));
    }
    tiers.sort_by_key(|tier| std::cmp::Reverse(tier.0));
    tiers
}

const FIRST_PARTY_PROVIDERS: [&str; 7] = [
    "anthropic",
    "deepseek",
    "gemini",
    "meta",
    "mistral",
    "openai",
    "xai",
];

fn normalize_key(model: &str) -> String {
    model.trim().to_lowercase()
}

fn bare_model_name(key: &str) -> &str {
    match key.rsplit_once('/') {
        Some((_, bare)) => bare,
        None => key,
    }
}

/// Drops a variant suffix such as Claude Code's `[1m]`.
fn strip_variant_suffix(key: &str) -> &str {
    match key.split_once('[') {
        Some((model, _)) => model,
        None => key,
    }
}

/// Builds the rate table, dropping models without both input and output prices. Provider
/// prefixed names (`openai/gpt-5`) and Bedrock names (`anthropic.claude-…`) also get a bare
/// alias, preferring first-party providers and skipping aliases whose sources disagree.
pub(crate) fn parse_rate_table(document: &Value) -> RateTable {
    let mut table = RateTable::new();
    let Some(entries) = document.as_object() else {
        return table;
    };
    for (name, raw) in entries {
        let Some(entry) = raw.as_object() else {
            continue;
        };
        let Some(standard) = read_token_rates(entry, "", None, None) else {
            continue;
        };
        let key = normalize_key(name);
        if key.is_empty() {
            continue;
        }
        table.insert(
            key,
            ModelRate {
                base: read_speed_rates(entry, standard, ""),
                context_tiers: read_context_tiers(entry, standard),
            },
        );
    }

    // Sorted so the result does not depend on hash order when sources tie.
    let mut keys: Vec<&String> = table.keys().collect();
    keys.sort();
    let mut aliases: BTreeMap<String, (Option<ModelRate>, bool)> = BTreeMap::new();
    for key in keys {
        let Some(rate) = table.get(key) else {
            continue;
        };
        let slash = key.find('/');
        let alias = match (slash, key.strip_prefix("anthropic.")) {
            (None, Some(bedrock_base)) => bedrock_base,
            (None, None) => key.as_str(),
            (Some(_), _) => bare_model_name(key),
        };
        if alias.is_empty() || alias == key.as_str() || table.contains_key(alias) {
            continue;
        }
        let is_first_party = match slash.and_then(|index| key.get(..index)) {
            Some(provider) => FIRST_PARTY_PROVIDERS.contains(&provider),
            None => false,
        };
        match aliases.get_mut(alias) {
            None => {
                aliases.insert(alias.to_string(), (Some(rate.clone()), is_first_party));
            }
            Some(held) if is_first_party && !held.1 => *held = (Some(rate.clone()), true),
            Some(held) if held.1 == is_first_party => {
                if held.0.as_ref() != Some(rate) {
                    held.0 = None;
                }
            }
            Some(_) => {}
        }
    }
    for (alias, (rate, _)) in aliases {
        if let Some(rate) = rate {
            table.insert(alias, rate);
        }
    }
    table
}

/// Model names that cannot be priced: Claude Code's placeholder and its unversioned aliases.
const UNPRICEABLE_MODELS: [&str; 6] = [
    "<synthetic>",
    "synthetic",
    "opus",
    "sonnet",
    "haiku",
    "fable",
];

/// `None` for unpriceable names and models the table lacks. A `[1m]`-style suffix is ignored.
pub(crate) fn lookup_rate<'a>(table: &'a RateTable, model: &str) -> Option<&'a ModelRate> {
    let normalized = normalize_key(model);
    let key = strip_variant_suffix(&normalized);
    let bare = bare_model_name(key);
    if bare.is_empty() || UNPRICEABLE_MODELS.contains(&bare) {
        return None;
    }
    table.get(key)
}

/// A priceable model the table has no rate for; a newer table may list it.
pub(crate) fn is_unlisted_model(table: &RateTable, model: &str) -> bool {
    let normalized = normalize_key(model);
    let key = strip_variant_suffix(&normalized);
    let bare = bare_model_name(key);
    !bare.is_empty() && !UNPRICEABLE_MODELS.contains(&bare) && !table.contains_key(key)
}

/// User price overrides, keyed by trimmed model ID.
pub(crate) fn override_rates(
    overrides: &BTreeMap<String, UsagePriceOverride>,
) -> HashMap<String, ModelRate> {
    overrides
        .iter()
        .map(|(model, prices)| {
            let input = prices.input_cost_per_million_tokens / 1e6;
            let cache_creation = match prices.cache_write_cost_per_million_tokens {
                Some(price) => price / 1e6,
                None => input,
            };
            let rates = TokenRates {
                input,
                output: prices.output_cost_per_million_tokens / 1e6,
                cache_read: match prices.cache_read_cost_per_million_tokens {
                    Some(price) => price / 1e6,
                    None => input,
                },
                cache_creation,
                cache_creation_1h: cache_creation,
            };
            (
                model.trim().to_string(),
                ModelRate {
                    base: SpeedRates {
                        standard: rates,
                        fast: None,
                        ultrafast: None,
                    },
                    context_tiers: Vec::new(),
                },
            )
        })
        .collect()
}

/// The rates for this call's speed and prompt size; a missing fast rate falls back to standard.
fn rates_at_prompt(rate: &ModelRate, speed: Speed, prompt: u64) -> TokenRates {
    let tier = rate
        .context_tiers
        .iter()
        .find(|(threshold, _)| prompt > *threshold)
        .map(|(_, rates)| rates);
    let pick = |rates: &SpeedRates| match speed {
        Speed::Standard => Some(rates.standard),
        Speed::Fast => rates.fast,
        Speed::Ultrafast => rates.ultrafast,
    };
    if let Some(found) = tier.and_then(pick) {
        return found;
    }
    if let Some(found) = pick(&rate.base) {
        return found;
    }
    match tier {
        Some(tier) => tier.standard,
        None => rate.base.standard,
    }
}

fn cost_by_category_from(
    totals: &kingscode_protocol::UsageTokenTotals,
    cache_creation_1h_tokens: u64,
    rates: TokenRates,
) -> UsageCategoryCost {
    let one_hour = cache_creation_1h_tokens.min(totals.cache_creation_tokens);
    UsageCategoryCost {
        input: totals.uncached_input_tokens as f64 * rates.input,
        cache_read: totals.cached_input_tokens as f64 * rates.cache_read,
        cache_write: (totals.cache_creation_tokens - one_hour) as f64 * rates.cache_creation
            + one_hour as f64 * rates.cache_creation_1h,
        output: totals.output_tokens as f64 * rates.output,
    }
}

fn sum_categories(cost: &UsageCategoryCost) -> f64 {
    cost.input + cost.cache_read + cost.cache_write + cost.output
}

pub(crate) struct PricedRecord {
    pub(crate) cost_usd: f64,
    pub(crate) cost_source: UsageCostSource,
    pub(crate) category_cost_usd: Option<UsageCategoryCost>,
    pub(crate) speed_premium_usd: f64,
    pub(crate) cache_savings_usd: f64,
}

#[allow(clippy::too_many_arguments)]
fn price_components(
    table: &RateTable,
    overrides: &HashMap<String, ModelRate>,
    model: &str,
    totals: &kingscode_protocol::UsageTokenTotals,
    cache_creation_1h_tokens: u64,
    reported_cost_usd: Option<f64>,
    speed: Speed,
    prompt_for_tier: u64,
) -> PricedRecord {
    let override_rate = overrides.get(model.trim());
    let reported = match (override_rate, reported_cost_usd) {
        (None, Some(cost)) if cost.is_finite() => Some(cost),
        _ => None,
    };
    let unsplit = |cost_usd: f64, cost_source: UsageCostSource| PricedRecord {
        cost_usd,
        cost_source,
        category_cost_usd: None,
        speed_premium_usd: 0.0,
        cache_savings_usd: 0.0,
    };
    let rate = match override_rate {
        Some(rate) => Some(rate),
        None => lookup_rate(table, model),
    };
    let Some(rate) = rate else {
        return match reported {
            Some(cost) => unsplit(cost, UsageCostSource::ProviderReported),
            None => unsplit(0.0, UsageCostSource::Unpriced),
        };
    };
    let rates = rates_at_prompt(rate, speed, prompt_for_tier);
    let list_cost = cost_by_category_from(totals, cache_creation_1h_tokens, rates);
    let list_cost_usd = sum_categories(&list_cost);
    if let Some(cost) = reported
        && list_cost_usd <= 0.0
    {
        return unsplit(cost, UsageCostSource::ProviderReported);
    }
    let premium_usd = if speed == Speed::Standard {
        0.0
    } else {
        list_cost_usd
            - sum_categories(&cost_by_category_from(
                totals,
                cache_creation_1h_tokens,
                rates_at_prompt(rate, Speed::Standard, prompt_for_tier),
            ))
    };
    let scale = match reported {
        Some(cost) => cost / list_cost_usd,
        None => 1.0,
    };
    PricedRecord {
        cost_usd: match reported {
            Some(cost) => cost,
            None => list_cost_usd,
        },
        cost_source: match reported {
            Some(_) => UsageCostSource::ProviderReported,
            None => UsageCostSource::ModelPriced,
        },
        category_cost_usd: Some(UsageCategoryCost {
            input: list_cost.input * scale,
            cache_read: list_cost.cache_read * scale,
            cache_write: list_cost.cache_write * scale,
            output: list_cost.output * scale,
        }),
        speed_premium_usd: premium_usd * scale,
        cache_savings_usd: totals.cached_input_tokens as f64 * (rates.input - rates.cache_read),
    }
}

/// Prices one record. A cost the provider reported wins over list prices (but is split across
/// categories in list-price proportions), unless the user overrode that model's price.
/// Reasoning tokens are already in output tokens and are not charged twice.
pub(crate) fn price_record(
    table: &RateTable,
    overrides: &HashMap<String, ModelRate>,
    record: &UsageRecord,
) -> PricedRecord {
    price_components(
        table,
        overrides,
        &record.model,
        &record.totals,
        record.cache_creation_1h_tokens,
        record.reported_cost_usd,
        record.speed,
        prompt_tokens(&record.totals),
    )
}

/// Prices a compact pre-aggregated [`UsageRollup`] using its representative single-call prompt
/// size so long-context pricing tiers match per-record pricing.
pub(crate) fn price_rollup(
    table: &RateTable,
    overrides: &HashMap<String, ModelRate>,
    rollup: &UsageRollup,
) -> PricedRecord {
    price_components(
        table,
        overrides,
        &rollup.model,
        &rollup.totals,
        rollup.cache_creation_1h_tokens,
        rollup.reported_cost_usd,
        rollup.speed,
        rollup.representative_prompt_tokens,
    )
}

#[cfg(test)]
mod tests {
    use super::{lookup_rate, parse_rate_table, price_record};
    use crate::records::{Speed, UsageRecord};
    use kingscode_protocol::{UsageCostSource, UsageProviderKind, UsageTokenTotals};
    use serde_json::json;
    use std::collections::HashMap;

    fn record(model: &str, totals: UsageTokenTotals) -> UsageRecord {
        UsageRecord {
            provider: UsageProviderKind::Claude,
            timestamp_ms: 0,
            model: model.to_string(),
            session_id: String::new(),
            totals,
            cache_creation_1h_tokens: 0,
            reported_cost_usd: None,
            speed: Speed::Standard,
            dedupe_key: None,
        }
    }

    #[test]
    fn prices_categories_tiers_and_aliases() {
        let table = parse_rate_table(&json!({
            "claude-x": {
                "input_cost_per_token": 0.000003,
                "output_cost_per_token": 0.000015,
                "cache_read_input_token_cost": 0.0000003,
                "input_cost_per_token_above_200k_tokens": 0.000006,
                "output_cost_per_token_above_200k_tokens": 0.0000225
            },
            "openai/gpt-y": { "input_cost_per_token": 0.000001, "output_cost_per_token": 0.000002 },
            "no-output": { "input_cost_per_token": 0.000001 }
        }));
        assert!(lookup_rate(&table, "gpt-y").is_some());
        assert!(lookup_rate(&table, "no-output").is_none());
        assert!(lookup_rate(&table, "opus").is_none());

        let small = record(
            "claude-x[1m]",
            UsageTokenTotals {
                uncached_input_tokens: 1_000_000,
                cached_input_tokens: 1_000_000,
                output_tokens: 1_000_000,
                ..UsageTokenTotals::default()
            },
        );
        let priced = price_record(&table, &HashMap::new(), &small);
        assert_eq!(priced.cost_source, UsageCostSource::ModelPriced);
        // Prompt is 2M tokens, above the 200k tier: 6 + 0.6 + 22.5.
        assert!((priced.cost_usd - 29.1).abs() < 1e-6);
        assert!((priced.cache_savings_usd - 5.4).abs() < 1e-6);
    }

    #[test]
    fn reported_cost_wins_and_unknown_models_are_unpriced() {
        let table = parse_rate_table(&json!({}));
        let mut reported = record("mystery", UsageTokenTotals::default());
        reported.reported_cost_usd = Some(0.25);
        let priced = price_record(&table, &HashMap::new(), &reported);
        assert_eq!(priced.cost_source, UsageCostSource::ProviderReported);
        assert!((priced.cost_usd - 0.25).abs() < 1e-9);
        reported.reported_cost_usd = None;
        let priced = price_record(&table, &HashMap::new(), &reported);
        assert_eq!(priced.cost_source, UsageCostSource::Unpriced);
    }
}
