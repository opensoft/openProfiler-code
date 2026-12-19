//! Exercise the production Azure request builders and response parsers with
//! in-process HTTP responses. This module never exists in a service build.
use super::{publication::identity, AzureVault};
use crate::{Account, Binding, Error, Journal, Principal, PublishRequest, VersionedVault};
use reqwest::{header::AUTHORIZATION, Method, Request};
use serde_json::{json, Value};
use std::sync::Mutex;
use uuid::Uuid;
use zeroize::Zeroizing;

pub(super) struct Fixture {
    pub(super) binding: String,
    pub(super) saved: Mutex<Option<Value>>,
    pub(super) deny: std::sync::atomic::AtomicBool,
}
const HOST: &str = "fixture-qa.vault.azure.net";
const MARKER: &str = "synthetic-azure-contract-004";
impl Fixture {
    pub(super) fn respond(&self, req: Request) -> Result<Zeroizing<Vec<u8>>, Error> {
        let url = req.url();
        assert_eq!(url.scheme(), "https");
        let bytes = || req.body().and_then(|b| b.as_bytes()).unwrap();
        let reply = |v: Value| Ok(Zeroizing::new(serde_json::to_vec(&v).unwrap()));
        if url.host_str() == Some("login.microsoftonline.com") {
            assert_eq!(req.method(), Method::POST);
            assert!(url.path().ends_with("/oauth2/v2.0/token"));
            let form = std::str::from_utf8(bytes()).unwrap();
            assert!(form.contains("client_assertion=synthetic.projection.test"));
            return reply(
                json!({"access_token":"fixture","token_type":"Bearer","expires_in":3600}),
            );
        }
        assert_eq!(url.host_str(), Some(HOST));
        assert!(req.headers()[AUTHORIZATION].is_sensitive());
        assert!(url
            .query_pairs()
            .any(|(key, v)| key == "api-version" && v == "2025-07-01"));
        if self.deny.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Error::Denied);
        }
        let mut saved = self.saved.lock().unwrap();
        let dest = format!("https://{HOST}:443/secrets/destination");
        match (req.method(), url.path()) {
            (&Method::GET, "/secrets/source/11111111111111111111111111111111") => reply(
                json!({"value":MARKER,"id":format!("https://{HOST}{}",url.path()),"tags":{"op-binding":self.binding},"attributes":{"enabled":true}}),
            ),
            (&Method::PUT, "/secrets/destination") => {
                assert!(saved.is_none(), "duplicate PUT after uncertain commit");
                let mut secret: Value = serde_json::from_slice(bytes()).unwrap();
                assert!(secret["value"] == MARKER);
                assert_eq!(secret["tags"]["op-binding"], self.binding);
                secret["id"] = json!(format!("{dest}/{}", "2".repeat(32)));
                *saved = Some(secret);
                Err(Error::Unavailable)
            }
            (&Method::GET, "/secrets/destination/versions") => {
                let s = saved.as_ref().unwrap();
                if url.query_pairs().any(|(k, _)| k == "next") {
                    return reply(json!({"value":[{"id":s["id"],"tags":s["tags"]}]}));
                }
                reply(
                    json!({"value":[],"nextLink":format!("{dest}/versions?api-version=2025-07-01&next=2")}),
                )
            }
            (&Method::GET, "/secrets/destination/22222222222222222222222222222222") => {
                reply(saved.as_ref().unwrap().clone())
            }
            _ => panic!("unexpected Azure operation"),
        }
    }
}

#[tokio::test]
#[ignore = "requires a disposable database"]
async fn azure_protocol_and_restart_on_sql() {
    sqlx::any::install_default_drivers();
    let url = std::env::var("OPENPROFILER_TEST_DB_URL").unwrap();
    assert_eq!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1")
    );
    let db = sqlx::AnyPool::connect(&url).await.unwrap();
    let journal = Journal::migrate(db.clone()).await.unwrap();
    let company = Uuid::new_v4().to_string();
    let make = |name: &str, version: &str| {
        Binding::gateway(
            &company,
            "one",
            Account {
                provider: "demo".into(),
                account_ref: "one".into(),
            },
            "qa",
            name,
            version,
        )
        .unwrap()
    };
    let target = make("destination", &"0".repeat(32));
    let source = make("source", &"1".repeat(32));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic");
    tokio::fs::write(&path, "synthetic.projection.test")
        .await
        .unwrap();
    let mut vault = AzureVault::configured(
        &company,
        "qa",
        "fixture-qa",
        Uuid::new_v4(),
        Uuid::new_v4(),
        path,
    )
    .unwrap();
    vault.fixture = Some(Fixture {
        binding: identity(&target),
        saved: Mutex::new(None),
        deny: true.into(),
    });
    journal.provision(&target).await.unwrap();
    let actor = Principal {
        subject: "publisher".into(),
        client_id: "fixture".into(),
        issuer: "https://fixture.invalid".into(),
        audience: "vault".into(),
    };
    let request = PublishRequest {
        operation_id: Uuid::new_v4(),
        source_ref: "approved".into(),
        expected_generation: 0,
    };
    assert_eq!(
        journal
            .publish(&vault, &actor, &target, &source, &request)
            .await,
        Err(Error::Denied)
    );
    assert_eq!(journal.current(&target).await.unwrap().1, 0);
    vault
        .fixture
        .as_ref()
        .unwrap()
        .deny
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        journal
            .publish(&vault, &actor, &target, &source, &request)
            .await,
        Err(Error::Unavailable)
    );
    assert!(journal.current(&target).await.is_err());
    db.close().await;
    let fresh = Journal::migrate(sqlx::AnyPool::connect(&url).await.unwrap())
        .await
        .unwrap();
    let successor = fresh
        .reconcile(&vault, &target, request.operation_id)
        .await
        .unwrap();
    assert_eq!(successor.generation, 1);
    let (pinned, _) = fresh.current(&target).await.unwrap();
    let secret = vault.read(&pinned).await.unwrap();
    assert!(secret.value.as_str() == MARKER);
    assert_eq!(
        fresh
            .publish(&vault, &actor, &target, &source, &request)
            .await
            .unwrap(),
        successor
    );
    assert!(!serde_json::to_string(&successor).unwrap().contains(MARKER));
}
