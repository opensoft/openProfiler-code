//! Optional company telemetry. This closed schema never accepts provider payloads.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub used_percent: f64,
    pub resets_at: Option<i64>,
    pub resets_remaining: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub observed_at: i64,
    pub plan: Option<String>,
    pub seat_assigned: Option<bool>,
    pub seat_type: Option<String>,
    pub five_hour: Option<Window>,
    pub weekly: Option<Window>,
    pub has_credits: Option<bool>,
    pub unlimited_credits: Option<bool>,
    pub credits: Option<String>,
    pub api_tokens: Option<u64>,
}

impl Usage {
    pub fn valid(&self, now: i64) -> bool {
        let tier = |value: &str| {
            matches!(
                value,
                "free"
                    | "go"
                    | "plus"
                    | "pro"
                    | "team"
                    | "business"
                    | "enterprise"
                    | "self_serve_business_prolite"
                    | "max"
                    | "standard"
                    | "premium"
                    | "edu"
                    | "prolite"
                    | "promax"
                    | "self_serve_business_usage_based"
                    | "enterprise_cbp_usage_based"
                    | "enterprise_cbp_automation"
            )
        };
        self.observed_at > 0
            && self.observed_at <= now.saturating_add(60)
            && self.plan.as_deref().is_none_or(tier)
            && self
                .seat_type
                .as_deref()
                .is_none_or(|kind| self.seat_assigned == Some(true) && tier(kind))
            && [&self.five_hour, &self.weekly]
                .into_iter()
                .flatten()
                .all(|window| {
                    (0.0..=100.0).contains(&window.used_percent)
                        && window
                            .resets_at
                            .is_none_or(|t| t > 0 && t <= 253_402_300_799)
                })
            && self.credits.as_deref().is_none_or(|amount| {
                let (whole, fraction) = amount.split_once('.').unwrap_or((amount, "0"));
                !whole.is_empty()
                    && whole.len() <= 16
                    && !fraction.is_empty()
                    && fraction.len() <= 8
                    && whole
                        .bytes()
                        .chain(fraction.bytes())
                        .all(|b| b.is_ascii_digit())
            })
            && self.api_tokens.is_none_or(|n| n <= 9_007_199_254_740_991)
    }
}

/// Discard malformed optional data without making the status controls unusable.
pub fn decode<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Usage>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    Ok(serde_json::from_value::<Usage>(value)
        .ok()
        .filter(|usage| usage.valid(now)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn allow_only_typed_nonsecret_observations() {
        for field in [
            json!({"plan":"unknown issuer"}),
            json!({"api_tokens":-1}),
            json!({"five_hour":{"used_percent":101}}),
            json!({"seat_type":"premium"}),
            json!({"credits":"1."}),
            json!({"credits":"123.4.0"}),
            json!({"authorization":"no"}),
        ] {
            let mut value = field;
            value["observed_at"] = json!(1);
            assert!(decode(value).unwrap().is_none());
        }
        let value = json!({"observed_at":1,"plan":"business","seat_assigned":true,"seat_type":"standard","weekly":{"used_percent":0.25},"credits":"0.00","api_tokens":0});
        assert!(decode(value).unwrap().is_some());
    }
}
