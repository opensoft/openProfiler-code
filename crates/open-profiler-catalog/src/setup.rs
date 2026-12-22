//! The desktop and status service accept the same closed set of setup claims.
//! Submission alone provides no evidence of identity or entitlement.
pub fn valid_claim(
    provider: &str,
    mode: &str,
    environment: &str,
    intended_use: &str,
    identity: &str,
) -> bool {
    if environment != "qa"
        || identity.len() > 256
        || !identity.bytes().all(|b| b.is_ascii_graphic())
    {
        return false;
    }
    match (provider, mode, intended_use) {
        (
            "zai" | "openai" | "anthropic" | "google" | "xai" | "deepseek" | "mistral" | "qwen"
            | "kimi" | "cohere",
            "standard_api",
            "omniroute_qa",
        )
        | ("codex" | "claude", "subscription", "desktop") => valid_login(identity),
        _ => false,
    }
}

fn valid_login(identity: &str) -> bool {
    let Some((login, domain)) = identity.split_once('@') else {
        return false;
    };
    !login.is_empty()
        && login.len() <= 64
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        && domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// An inert proposal. Only the publisher can assign users. Workloads use 009.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RegistrationRequest {
    pub label: String,
    pub users: Vec<UserAssignment>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UserAssignment {
    pub target: String,
    pub use_account: bool,
}

impl RegistrationRequest {
    pub fn valid(&self) -> bool {
        let mut seen = std::collections::BTreeSet::new();
        (1..=48).contains(&self.label.len())
            && self.label.as_bytes()[0].is_ascii_alphanumeric()
            && self
                .label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && self.users.len() <= 32
            && self.users.iter().all(|u| {
                u.target.len() == 64
                    && u.target.bytes().all(|b| b.is_ascii_hexdigit())
                    && seen.insert(&u.target)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_modes_and_assignments_are_closed() {
        let catalog: serde_json::Value =
            serde_json::from_str(include_str!("../../../src/provider-catalog.json")).unwrap();
        let email = "user@example.invalid";
        for item in catalog["providers"].as_array().unwrap() {
            let id = item["id"].as_str().unwrap();
            assert!(item["actions"]["console"]
                .as_str()
                .unwrap()
                .starts_with("https://"));
            assert!(valid_claim(id, "standard_api", "qa", "omniroute_qa", email));
            assert!(!valid_claim(id, "subscription", "qa", "desktop", email));
        }
        assert!(!valid_claim(
            "zai",
            "coding_plan",
            "qa",
            "omniroute_qa",
            email
        ));
        assert!(!valid_claim(
            "other",
            "standard_api",
            "qa",
            "omniroute_qa",
            email
        ));
        assert!(serde_json::from_str::<RegistrationRequest>(
            r#"{"label":"work","users":[],"api_key":"forbidden"}"#
        )
        .is_err());
        let user = UserAssignment {
            target: "a".repeat(64),
            use_account: false,
        };
        let mut request = RegistrationRequest {
            label: "team-001".into(),
            users: vec![user.clone()],
        };
        assert!(request.valid());
        request.users.push(user);
        assert!(!request.valid());
        request.users.clear();
        request.label = "../bad".into();
        assert!(!request.valid());
    }

    #[test]
    fn subscriptions_are_separate_from_api_connections() {
        let check = |mode, env, target, email| valid_claim("codex", mode, env, target, email);
        let login = "member+qa@example.invalid";
        assert!(check("subscription", "qa", "desktop", login));
        assert!(!check("standard_api", "qa", "desktop", login));
        assert!(!check("subscription", "prod", "desktop", login));
        assert!(!check("subscription", "qa", "omniroute_qa", login));
        for invalid in [
            "@example.invalid",
            "a@b@example.invalid",
            "a/b@example.invalid",
            "a@.",
            "a@b.com\n",
        ] {
            assert!(!check("subscription", "qa", "desktop", invalid));
        }
    }
}
