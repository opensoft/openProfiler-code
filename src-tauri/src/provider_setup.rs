use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

// Both the displayed directory and native opener use this reviewed, compiled
// catalog. A webview caller supplies only an ID and action, never a URL.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    providers: Vec<Provider>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provider {
    id: String,
    name: String,
    models: String,
    actions: BTreeMap<String, String>,
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let catalog: Catalog =
            serde_json::from_str(include_str!("../../src/provider-catalog.json"))
                .expect("reviewed provider catalog must parse");
        let mut ids = BTreeSet::new();
        assert!(
            catalog.providers.iter().all(|entry| {
                ids.insert(&entry.id)
                    && !entry.name.is_empty()
                    && !entry.models.is_empty()
                    && !entry.actions.is_empty()
                    && entry.actions.values().all(|url| {
                        reqwest::Url::parse(url).is_ok_and(|parsed| {
                            parsed.scheme() == "https"
                                && parsed.username().is_empty()
                                && parsed.password().is_none()
                        })
                    })
            }),
            "reviewed provider catalog must contain unique HTTPS actions"
        );
        catalog
    })
}

fn destination(provider: &str, action: &str) -> Option<&'static str> {
    catalog()
        .providers
        .iter()
        .find(|entry| entry.id == provider)
        .and_then(|entry| entry.actions.get(action))
        .map(String::as_str)
        .filter(|url| reqwest::Url::parse(url).is_ok_and(|parsed| parsed.scheme() == "https"))
}

#[tauri::command]
pub(crate) fn open_provider_setup(provider: String, action: String) -> Result<(), String> {
    let url = destination(&provider, &action).ok_or("Unsupported provider setup link")?;
    open::that_detached(url).map_err(|_| "Could not open the system browser".to_string())
}

#[cfg(test)]
mod tests {
    use super::{catalog, destination};
    use std::collections::BTreeSet;

    #[test]
    fn catalog_has_unique_reviewed_https_actions() {
        let mut ids = BTreeSet::new();
        for provider in &catalog().providers {
            assert!(ids.insert(&provider.id), "duplicate provider ID");
            assert!(!provider.name.is_empty() && !provider.models.is_empty());
            assert!(!provider.actions.is_empty());
            for action in provider.actions.keys() {
                assert!(destination(&provider.id, action).is_some());
            }
        }
        assert!(catalog().providers.iter().any(|entry| entry.id == "zai"));
        assert!(destination("zai", "https://example.invalid").is_none());
        assert!(destination("unknown", "guide").is_none());
        assert!(destination("zai", "use").is_none());
    }
}
