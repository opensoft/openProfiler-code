use std::collections::{BTreeMap, BTreeSet};

use super::{Error, Profile};

// Same account key alphabet as the status service. A launch name additionally
// needs an alphanumeric first character and a portable filesystem spelling.
pub(crate) fn key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) fn component(value: &str) -> bool {
    if !key(value) || !value.as_bytes()[0].is_ascii_alphanumeric() || value.ends_with('.') {
        return false;
    }
    let upper = value
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !matches!(
            upper.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
}

fn valid(p: &Profile) -> bool {
    key(&p.profile_id)
        && matches!(p.provider.as_str(), "claude" | "codex")
        && key(&p.account_ref)
        && key(&p.binding_ref)
        && key(&p.expected_identity)
        && !p.display_name.trim().is_empty()
        && p.display_name.len() <= 128
        && !p.display_name.chars().any(char::is_control)
        && p.aliases.len() <= 32
        && p.destination.len() <= 240
        && p.destination.split('/').all(component)
}

pub(crate) fn validate(profiles: &[Profile]) -> Result<(), Error> {
    let mut names = BTreeSet::new();
    let mut destinations = BTreeSet::new();
    let mut accounts = BTreeMap::new();
    let mut bindings = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for p in profiles {
        if !valid(p) || !ids.insert(&p.profile_id) {
            return Err(Error::InvalidCatalog);
        }
        for name in std::iter::once(&p.name).chain(&p.aliases) {
            if !component(name) || !names.insert((&p.provider, name.to_ascii_lowercase())) {
                return Err(Error::InvalidCatalog);
            }
        }
        let dest = p.destination.to_ascii_lowercase();
        if !destinations.insert((&p.provider, dest)) {
            return Err(Error::InvalidCatalog);
        }
        // Aliases may point to one account, but the expected provider identity
        // cannot change and one credential binding cannot span two accounts.
        let account = (&p.provider, &p.account_ref);
        if accounts
            .insert(account, &p.expected_identity)
            .is_some_and(|previous| previous != &p.expected_identity)
            || bindings
                .insert(&p.binding_ref, account)
                .is_some_and(|previous| previous != account)
        {
            return Err(Error::InvalidCatalog);
        }
    }
    // A parent directory is itself a profile home, never another profile's container.
    for (provider, path) in &destinations {
        for (end, _) in path.match_indices('/') {
            if destinations.contains(&(provider, path[..end].to_owned())) {
                return Err(Error::InvalidCatalog);
            }
        }
    }
    Ok(())
}
