//! Azure public cloud, one company and one allowlisted vault per adapter.
//! The AKS workload identity is the service identity. No local credential fallback.
use crate::{binding::key, Binding, Error, GatewaySecret, VersionedVault};
use reqwest::{
    header::{HeaderValue, AUTHORIZATION},
    redirect, Client, RequestBuilder, StatusCode,
};
use serde::Deserialize;
use std::{
    env,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncReadExt;
use uuid::Uuid;
use zeroize::Zeroizing;

const LIMIT: usize = 64 * 1024;
const SCOPE: &str = "https://vault.azure.net/.default";

pub struct AzureVault {
    company: String,
    alias: String,
    host: String,
    tenant: Uuid,
    client_id: Uuid,
    projection: PathBuf,
    client: Client,
    #[cfg(test)]
    fixture: Option<contract::Fixture>,
}

#[derive(Deserialize)]
struct Token<'a> {
    access_token: &'a str,
    token_type: &'a str,
    expires_in: u64,
}
#[derive(Deserialize)]
struct Secret<'a> {
    id: &'a str,
    value: &'a str,
    attributes: Attributes,
}
#[derive(Deserialize)]
struct Attributes {
    enabled: bool,
    nbf: Option<u64>,
    exp: Option<u64>,
}

fn unavailable<T>(_: T) -> Error {
    Error::Unavailable
}

fn vault_host(name: &str) -> Result<String, Error> {
    let b = name.as_bytes();
    if !(3..=24).contains(&b.len())
        || !b[0].is_ascii_lowercase()
        || name.ends_with('-')
        || name.contains("--")
        || !b
            .iter()
            .all(|v| v.is_ascii_lowercase() || v.is_ascii_digit() || *v == b'-')
    {
        return Err(Error::Invalid);
    }
    Ok(format!("{name}.vault.azure.net"))
}

impl AzureVault {
    async fn body(&self, request: RequestBuilder) -> Result<Zeroizing<Vec<u8>>, Error> {
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            return fixture.respond(request.build().map_err(unavailable)?);
        }
        response_bytes(request).await
    }
    /// Read the service projection path from the workload identity webhook.
    /// Pin the expected tenant and client in trusted deployment configuration.
    pub fn workload(
        company: &str,
        alias: &str,
        vault_name: &str,
        tenant: Uuid,
        client_id: Uuid,
    ) -> Result<Self, Error> {
        let projection = env::var_os("AZURE_FEDERATED_TOKEN_FILE").ok_or(Error::Unavailable)?;
        Self::configured(
            company,
            alias,
            vault_name,
            tenant,
            client_id,
            projection.into(),
        )
    }

    fn configured(
        company: &str,
        alias: &str,
        vault_name: &str,
        tenant: Uuid,
        client_id: Uuid,
        projection: PathBuf,
    ) -> Result<Self, Error> {
        if !key(company)
            || !key(alias)
            || client_id.is_nil()
            || tenant.is_nil()
            || !projection.is_absolute()
        {
            return Err(Error::Invalid);
        }
        let host = vault_host(vault_name)?;
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(unavailable)?;
        Ok(Self {
            company: company.into(),
            alias: alias.into(),
            host,
            tenant,
            client_id,
            projection,
            client,
            #[cfg(test)]
            fixture: None,
        })
    }

    fn secret_id(&self, binding: &Binding) -> Result<String, Error> {
        if binding.company() != self.company || binding.vault_alias != self.alias {
            return Err(Error::Denied);
        }
        Ok(format!(
            "https://{}/secrets/{}/{}",
            self.host,
            binding.secret_name,
            binding.version()
        ))
    }

    // Re-open on every exchange to pick up Kubernetes projection rotation.
    async fn assertion(&self) -> Result<Zeroizing<String>, Error> {
        let file = tokio::fs::File::open(&self.projection)
            .await
            .map_err(unavailable)?;
        if !file.metadata().await.map_err(unavailable)?.is_file() {
            return Err(Error::Unavailable);
        }
        let mut s = Zeroizing::new(String::with_capacity(LIMIT + 1));
        file.take((LIMIT + 1) as u64)
            .read_to_string(&mut s)
            .await
            .map_err(unavailable)?;
        let jwt = s.trim();
        if s.len() > LIMIT
            || jwt.split('.').count() != 3
            || !jwt.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
        {
            return Err(Error::Unavailable);
        }
        Ok(s)
    }

    fn exchange(&self, assertion: &str) -> RequestBuilder {
        self.client
            .post(format!(
                "https://login.microsoftonline.com/{}/oauth2/v2.0/token",
                self.tenant
            ))
            .form(&[
                ("scope", SCOPE),
                ("grant_type", "client_credentials"),
                ("client_id", &self.client_id.to_string()),
                (
                    "client_assertion_type",
                    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                ),
                ("client_assertion", assertion),
            ])
    }
    fn header(&self, bytes: &[u8]) -> Result<HeaderValue, Error> {
        let t: Token<'_> = serde_json::from_slice(bytes).map_err(unavailable)?;
        if !t.token_type.eq_ignore_ascii_case("bearer")
            || t.expires_in == 0
            || t.access_token.is_empty()
            || !t.access_token.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Error::Unavailable);
        }
        let auth = Zeroizing::new(format!("Bearer {}", t.access_token));
        let mut header = HeaderValue::from_str(&auth).map_err(unavailable)?;
        header.set_sensitive(true);
        Ok(header)
    }
    async fn authorization(&self) -> Result<HeaderValue, Error> {
        let assertion = self.assertion().await?;
        self.header(&self.body(self.exchange(assertion.trim())).await?)
    }
    fn get(&self, id: &str, bytes: &[u8]) -> Result<RequestBuilder, Error> {
        let header = self.header(bytes)?;
        Ok(self
            .client
            .get(id)
            .query(&[("api-version", "2025-07-01")])
            .header(AUTHORIZATION, header))
    }
}

// Azure may include the default TLS port in secret IDs and continuation URLs.
// Preserve an exact match for the origin, secret path, and version.
fn normalized(id: &str) -> Result<reqwest::Url, Error> {
    let url = reqwest::Url::parse(id).map_err(unavailable)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || id.contains('\\')
        || id.contains("/../")
        || id.contains("/./")
    {
        return Err(Error::Denied);
    }
    Ok(url)
}

fn read_secret(id: &str, bytes: &[u8]) -> Result<GatewaySecret, Error> {
    let bundle: Secret<'_> = serde_json::from_slice(bytes).map_err(unavailable)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(unavailable)?
        .as_secs();
    if normalized(bundle.id)? != normalized(id)?
        || !bundle.attributes.enabled
        || bundle.attributes.nbf.is_some_and(|start| start > now)
    {
        return Err(Error::Denied);
    }
    GatewaySecret::new(bundle.value.to_owned(), bundle.attributes.exp)
}

async fn response_bytes(request: RequestBuilder) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut response = request.send().await.map_err(unavailable)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
            return Err(Error::Denied)
        }
        _ => return Err(Error::Unavailable),
    }
    let mut result = Zeroizing::new(Vec::with_capacity(LIMIT));
    while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
        if chunk.len() > LIMIT - result.len() {
            return Err(Error::Unavailable);
        }
        result.extend_from_slice(&chunk);
    }
    Ok(result)
}

impl VersionedVault for AzureVault {
    async fn read(&self, binding: &Binding) -> Result<GatewaySecret, Error> {
        let id = self.secret_id(binding)?;
        let request = {
            let assertion = self.assertion().await?;
            let token = self.body(self.exchange(assertion.trim())).await?;
            self.get(&id, &token)?
        };
        publication::checked_secret(binding, &id, &self.body(request).await?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Account;
    use serde_json::json;
    fn vault() -> AzureVault {
        AzureVault::configured(
            "red",
            "store",
            "approved-demo",
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            std::env::temp_dir().join("unused-projection"),
        )
        .unwrap()
    }
    fn binding(company: &str, alias: &str) -> Binding {
        Binding::gateway(
            company,
            "build",
            Account {
                provider: "example".into(),
                account_ref: "one".into(),
            },
            alias,
            "api-key",
            "0123456789abcdef0123456789abcdef",
        )
        .unwrap()
    }

    #[test]
    fn workload_exchange_and_versioned_read_are_pinned() {
        let v = vault();
        let req = v.exchange("synthetic.assertion.data").build().unwrap();
        assert_eq!(req.url().as_str(),"https://login.microsoftonline.com/00000000-0000-0000-0000-000000000001/oauth2/v2.0/token");
        assert_eq!(req.method(), reqwest::Method::POST);
        let body = std::str::from_utf8(req.body().unwrap().as_bytes().unwrap()).unwrap();
        assert!(
            body.contains("scope=https%3A%2F%2Fvault.azure.net%2F.default")
                && body.contains("client_assertion=synthetic.assertion.data")
        );
        let id = v.secret_id(&binding("red", "store")).unwrap();
        let auth = br#"{"access_token":"synthetic","token_type":"Bearer","expires_in":3600}"#;
        let read = v.get(&id, auth).unwrap().build().unwrap();
        assert_eq!(read.method(), reqwest::Method::GET);
        assert!(read.headers()[AUTHORIZATION].is_sensitive());
        assert_eq!(read.url().as_str(),"https://approved-demo.vault.azure.net/secrets/api-key/0123456789abcdef0123456789abcdef?api-version=2025-07-01");
        assert!(v
            .get(
                &id,
                br#"{"access_token":"secret","token_type":"bad","expires_in":1}"#
            )
            .is_err());
    }
    #[test]
    fn normalize_only_default_https_port() {
        let base = "https://approved-demo.vault.azure.net/secrets/key/1";
        assert_eq!(
            normalized(base).unwrap(),
            normalized("https://approved-demo.vault.azure.net:443/secrets/key/1").unwrap()
        );
        for url in [
            "http://demo.invalid/",
            "https://demo.invalid:444/",
            "https://user@demo.invalid/",
            "https://demo.invalid/#fragment",
        ] {
            assert!(normalized(url).is_err())
        }
    }
    #[test]
    fn reject_unapproved_hosts_companies_and_aliases() {
        for name in [
            "",
            "https://other.invalid",
            "aaa.evil",
            "a--b",
            "aaa-",
            "a/b",
            "x@other",
            "a:443",
        ] {
            assert!(vault_host(name).is_err());
        }
        let v = vault();
        assert_eq!(v.secret_id(&binding("blue", "store")), Err(Error::Denied));
        assert_eq!(v.secret_id(&binding("red", "other")), Err(Error::Denied));
    }
    #[test]
    fn reject_different_versions_disabled_early_expired_or_invalid_values() {
        let v = vault();
        let id = v.secret_id(&binding("red", "store")).unwrap();
        let good = json!({"id":id,"value":"synthetic","attributes":{"enabled":true}});
        let parse = |r: &serde_json::Value| read_secret(&id, &serde_json::to_vec(r).unwrap());
        assert!(parse(&good).is_ok());
        for (field, invalid) in [
            ("enabled", json!(false)),
            ("nbf", json!(u64::MAX)),
            ("exp", json!(1)),
        ] {
            let mut row = good.clone();
            row["attributes"][field] = invalid;
            assert!(parse(&row).is_err());
        }
        let mut other = good.clone();
        other["id"] = json!(format!("{id}0"));
        assert!(parse(&other).is_err());
        let mut malformed = good;
        malformed["value"] = json!("bad\nkey");
        assert!(parse(&malformed).is_err());
    }
}

#[cfg(test)]
mod contract;
mod publication;

#[cfg(test)]
mod live;
