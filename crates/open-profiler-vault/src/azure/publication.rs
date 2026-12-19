//! One version-addressed source, one attempt. Recovery reads metadata and a pinned
//! version. Never repeat an uncertain PUT or follow an untrusted continuation URL.
use super::{read_secret, unavailable, AzureVault};
use crate::{journal::digest, Binding, Error, GatewaySecret, Publisher, VersionedVault};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Metadata {
    id: String,
    #[serde(default)]
    tags: Option<BTreeMap<String, String>>,
}
#[derive(Deserialize)]
struct Page {
    value: Vec<Metadata>,
    #[serde(rename = "nextLink")]
    next: Option<String>,
}
#[derive(Serialize)]
struct Set<'a> {
    value: &'a str,
    tags: BTreeMap<&'a str, String>,
    attributes: Attributes,
}
#[derive(Serialize)]
struct Attributes {
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    exp: Option<u64>,
}

pub(super) fn identity(b: &Binding) -> String {
    digest(&[
        b.company(),
        b.id(),
        &b.account.provider,
        &b.account.account_ref,
    ])
}
fn version(base: &str, entry: &Metadata, b: &Binding, fence: Uuid) -> Result<String, Error> {
    let tags = entry.tags.as_ref().ok_or(Error::Conflict)?;
    if tags.get("op-fence") != Some(&fence.to_string())
        || tags.get("op-binding") != Some(&identity(b))
    {
        return Err(Error::Conflict);
    }
    let id = super::normalized(&entry.id)?;
    let suffix = id
        .as_str()
        .strip_prefix(base)
        .and_then(|s| s.strip_prefix('/'))
        .ok_or(Error::Conflict)?;
    if suffix.len() != 32 || !suffix.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::Conflict);
    }
    Ok(suffix.to_ascii_lowercase())
}
pub(super) fn checked_secret(b: &Binding, id: &str, bytes: &[u8]) -> Result<GatewaySecret, Error> {
    let metadata: Metadata = serde_json::from_slice(bytes).map_err(unavailable)?;
    if metadata.tags.as_ref().and_then(|m| m.get("op-binding")) != Some(&identity(b)) {
        return Err(Error::Identity);
    }
    read_secret(id, bytes)
}
impl AzureVault {
    fn base(&self, target: &Binding) -> Result<String, Error> {
        let id = self.secret_id(target)?;
        Ok(id.rsplit_once('/').ok_or(Error::Invalid)?.0.to_owned())
    }
}
pub struct Prepared {
    secret: GatewaySecret,
    header: reqwest::header::HeaderValue,
    destination: String,
    binding: String,
}
impl Publisher for AzureVault {
    type Prepared = Prepared;
    async fn prepare(&self, target: &Binding, source: &Binding) -> Result<Prepared, Error> {
        let destination = self.base(target)?;
        if identity(target) != identity(source)
            || source.secret_name.eq_ignore_ascii_case(&target.secret_name)
        {
            return Err(Error::Identity);
        }
        let secret = self.read(source).await?;
        let header = self.authorization().await?;
        Ok(Prepared {
            secret,
            header,
            destination,
            binding: identity(target),
        })
    }
    async fn put(
        &self,
        target: &Binding,
        prepared: Prepared,
        fence: Uuid,
    ) -> Result<String, Error> {
        let base = self.base(target)?;
        let Prepared {
            secret,
            header,
            destination,
            binding,
        } = prepared;
        if base != destination || identity(target) != binding {
            return Err(Error::Identity);
        }
        secret.valid_now()?;
        let bytes = serde_json::to_vec(&Set {
            value: &secret.value,
            attributes: Attributes {
                enabled: true,
                exp: secret.expires,
            },
            tags: BTreeMap::from([
                ("op-fence", fence.to_string()),
                ("op-binding", identity(target)),
            ]),
        })
        .map_err(unavailable)?;
        let request = self
            .client
            .put(&base)
            .query(&[("api-version", "2025-07-01")])
            .header("content-type", "application/json")
            .header(reqwest::header::AUTHORIZATION, header)
            .body(bytes);
        let result = self.body(request).await?;
        let saved: Metadata = serde_json::from_slice(&result).map_err(unavailable)?;
        let v = version(&base, &saved, target, fence)?;
        let recorded = checked_secret(target, &saved.id, &result)?;
        if secret.value != recorded.value || secret.expires != recorded.expires {
            return Err(Error::Identity);
        }
        Ok(v)
    }
    async fn discover(&self, target: &Binding, fence: Uuid) -> Result<String, Error> {
        let base = self.base(target)?;
        let endpoint = format!("{base}/versions");
        let mut next = Some(format!("{endpoint}?api-version=2025-07-01&maxresults=25"));
        let header = self.authorization().await?;
        let mut found = None;
        for _ in 0..64 {
            let Some(url) = next.take() else { break };
            let url = super::normalized(&url)?;
            if !url.as_str().starts_with(&format!("{endpoint}?"))
                || !url
                    .query_pairs()
                    .any(|(k, v)| k == "api-version" && v == "2025-07-01")
            {
                return Err(Error::Unavailable);
            }
            let response: Zeroizing<_> = self
                .body(
                    self.client
                        .get(url)
                        .header(reqwest::header::AUTHORIZATION, header.clone()),
                )
                .await?;
            let page: Page = serde_json::from_slice(&response).map_err(unavailable)?;
            for item in page.value {
                if item.tags.as_ref().and_then(|t| t.get("op-fence")) == Some(&fence.to_string()) {
                    if found.is_some() {
                        return Err(Error::Conflict);
                    }
                    found = Some(version(&base, &item, target, fence)?)
                }
            }
            next = page.next;
        }
        if next.is_some() {
            return Err(Error::Unavailable);
        }
        let version = found.ok_or(Error::Conflict)?;
        let mut pinned = target.clone();
        pinned.version = version.clone();
        self.read(&pinned).await?;
        Ok(version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_only_exact_location_fence_account_and_immutable_version() {
        let b = Binding::gateway(
            "company",
            "alias",
            crate::Account {
                provider: "example".into(),
                account_ref: "A".into(),
            },
            "demo",
            "key",
            &"a".repeat(32),
        )
        .unwrap();
        let fence = Uuid::new_v4();
        let base = "https://demo.vault.azure.net/secrets/key";
        let mut e = Metadata {
            id: format!("{base}/{}", "1".repeat(32)),
            tags: Some(BTreeMap::from([
                ("op-binding".into(), identity(&b)),
                ("op-fence".into(), fence.to_string()),
            ])),
        };
        assert!(version(base, &e, &b, fence).is_ok());
        assert!(version("https://other.vault.azure.net/secrets/key", &e, &b, fence).is_err());
        assert!(version(base, &e, &b, Uuid::new_v4()).is_err());
        e.tags.as_mut().unwrap().remove("op-binding");
        assert!(version(base, &e, &b, fence).is_err());
    }
}
