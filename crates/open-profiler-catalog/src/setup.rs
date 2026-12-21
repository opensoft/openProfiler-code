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
        ("zai", "standard_api", "omniroute_qa") => identity.contains('@'),
        ("codex", "subscription", "desktop") => valid_login(identity),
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

#[cfg(test)]
mod tests {
    use super::*;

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
