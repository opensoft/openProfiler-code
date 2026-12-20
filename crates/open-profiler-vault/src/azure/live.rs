//! Manual workload-only exercise. This is *not* provider or release evidence.
//! No Azure CLI fallback, consumer role, provider login, or real secret names.
use super::{publication::identity, AzureVault};
use crate::{
    Account, Binding, Error, Journal, Principal, PublishRequest, Publisher, VersionedVault,
};
use serde_json::json;
use sqlx::AnyPool;
use std::env;
use uuid::Uuid;
use zeroize::Zeroizing;

fn setting(k: &str) -> Result<String, Error> {
    env::var(k).map_err(|_| Error::Invalid)
}
async fn connect() -> Result<AnyPool, Error> {
    let text = Zeroizing::new(
        tokio::fs::read_to_string(setting("OPENPROFILER_TEST_DB_FILE")?)
            .await
            .map_err(|_| Error::Invalid)?,
    );
    let url = reqwest::Url::parse(text.trim()).map_err(|_| Error::Invalid)?;
    if url.host_str() != Some("127.0.0.1") || url.query().is_some() || url.path() != "/profile" {
        return Err(Error::Invalid);
    }
    let pool = AnyPool::connect(text.trim()).await?;
    let version: String = sqlx::query_scalar("SELECT VERSION()")
        .fetch_one(&pool)
        .await?;
    let engine = if version.starts_with("PostgreSQL") {
        "postgres"
    } else if version.contains("MariaDB") {
        "mariadb"
    } else if version.starts_with("8.") {
        "mysql"
    } else {
        return Err(Error::Invalid);
    };
    if engine != setting("OPENPROFILER_TEST_DB_ENGINE")? {
        return Err(Error::Invalid);
    }
    Ok(pool)
}

// Lose one acknowledgement only after the production adapter accepted the response.
struct Interrupted(AzureVault);
impl Publisher for Interrupted {
    type Prepared = <AzureVault as Publisher>::Prepared;
    async fn prepare(&self, b: &Binding, source: &Binding) -> Result<Self::Prepared, Error> {
        self.0.prepare(b, source).await
    }
    async fn put(
        &self,
        target: &Binding,
        prepared: Self::Prepared,
        fence: Uuid,
    ) -> Result<String, Error> {
        self.0.put(target, prepared, fence).await?;
        Err(Error::Unavailable)
    }
    async fn discover(&self, b: &Binding, fence: Uuid) -> Result<String, Error> {
        self.0.discover(b, fence).await
    }
}
#[tokio::test]
#[ignore = "only within an authorized, disposable openProfiler QA workload"]
async fn workload_version_roundtrip() -> Result<(), Error> {
    let name = setting("OPENPROFILER_TEST_AZURE_VAULT")?;
    if !name.starts_with("op040qa-") || setting("OPENPROFILER_ISOLATED_QA")? != "synthetic-only" {
        return Err(Error::Invalid);
    }
    sqlx::any::install_default_drivers();
    let db = connect().await?;
    let journal = Journal::migrate(db.clone()).await?;
    let client = Uuid::parse_str(&setting("AZURE_CLIENT_ID")?).map_err(|_| Error::Invalid)?;
    let tenant = Uuid::parse_str(&setting("AZURE_TENANT_ID")?).map_err(|_| Error::Invalid)?;
    let company = "qa-fixture";
    let adapter = AzureVault::workload(company, &name, &name, tenant, client)?;
    let id = Uuid::new_v4().simple().to_string();
    let bind = |suffix: &str| {
        Binding::gateway(
            company,
            &id,
            Account {
                provider: "synthetic".into(),
                account_ref: "test".into(),
            },
            &name,
            &format!("case-{id}-{suffix}"),
            &"0".repeat(32),
        )
    };
    let mut source = bind("input")?;
    let target = bind("output")?;
    let dummy = Zeroizing::new(Uuid::new_v4().to_string());
    let base = format!("https://{}/secrets/{}", adapter.host, source.secret_name);
    let bytes=serde_json::to_vec(&json!({"value":dummy.as_str(),"tags":{"op-binding":identity(&source)},"attributes":{"enabled":true}})).map_err(|_|Error::Invalid)?;
    let result = adapter
        .body(
            adapter
                .client
                .put(&base)
                .query(&[("api-version", "2025-07-01")])
                .header("content-type", "application/json")
                .header(
                    reqwest::header::AUTHORIZATION,
                    adapter.authorization().await?,
                )
                .body(bytes),
        )
        .await?;
    let saved: super::Secret<'_> = serde_json::from_slice(&result).map_err(|_| Error::Invalid)?;
    let returned = super::normalized(saved.id)?;
    let version = returned
        .as_str()
        .strip_prefix(&format!("{base}/"))
        .ok_or(Error::Identity)?;
    source = Binding::gateway(
        company,
        &id,
        source.account.clone(),
        &name,
        &source.secret_name,
        version,
    )?;
    let mut other = source.clone();
    other.company = "unapproved".into();
    assert!(matches!(adapter.read(&other).await, Err(Error::Denied)));
    journal.provision(&target).await?;
    let request = PublishRequest {
        operation_id: Uuid::new_v4(),
        source_ref: "approved".into(),
        expected_generation: 0,
    };
    let issuer = Principal {
        subject: "fixture".into(),
        audience: "qa".into(),
        issuer: "https://fixture.invalid".into(),
        client_id: "fixture".into(),
    };
    let loss = Interrupted(adapter);
    assert!(matches!(
        journal
            .publish(&loss, &issuer, &target, &source, &request)
            .await,
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        journal.current(&target).await,
        Err(Error::Conflict)
    ));
    db.close().await;
    let reopened = Journal::migrate(connect().await?).await?;
    let committed = reopened
        .reconcile(&loss, &target, request.operation_id)
        .await?;
    let (pinned, n) = reopened.current(&target).await?;
    assert!(n == 1 && pinned.version() == committed.version);
    let read = loss.0.read(&pinned).await?;
    assert!(read.value.as_str() == dummy.as_str());
    assert!(
        reopened
            .publish(&loss, &issuer, &target, &source, &request)
            .await?
            == committed
    );
    Ok(())
}
