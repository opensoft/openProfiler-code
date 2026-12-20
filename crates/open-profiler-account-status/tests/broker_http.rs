include!("support/status.rs");
use opensoft_open_profiler_vault::{self as vault, Binding, Error, Publisher, VersionedVault};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

const CANARY: &str = "synthetic-004-never-return";
#[derive(Clone, Default)]
struct Fixture {
    opens: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
    writes: Arc<AtomicUsize>,
    hold: Arc<std::sync::atomic::AtomicBool>,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}
impl VersionedVault for Fixture {
    async fn read(&self, _: &Binding) -> Result<vault::GatewaySecret, Error> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        if self.hold.swap(false, Ordering::SeqCst) {
            self.entered.notify_one();
            self.release.notified().await;
        }
        vault::GatewaySecret::new(CANARY.into(), None)
    }
}
impl Publisher for Fixture {
    type Prepared = ();
    async fn prepare(&self, _: &Binding, _: &Binding) -> Result<(), Error> {
        Ok(())
    }
    async fn put(&self, _: &Binding, _: (), _: Uuid) -> Result<String, Error> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        Ok("b".repeat(32))
    }
    async fn discover(&self, _: &Binding, _: Uuid) -> Result<String, Error> {
        Err(Error::Unavailable)
    }
}
impl vault::http::Gateway for Fixture {
    async fn execute(&self, _: &Binding, _: &vault::Admission, key: &str) -> Result<(), Error> {
        assert!(key == CANARY);
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
#[ignore = "requires a disposable database"]
async fn hosted_grants_and_real_status_gate() {
    let engine = Engine::parse(&std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap()).unwrap();
    let db = std::env::var("OPENPROFILER_TEST_DB_URL").unwrap();
    let company = Uuid::new_v4().to_string();
    let (store, auth, tokens, server) = status_fixture(engine, &db, &company, true).await;
    let fixture = Fixture::default();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("broker.json");
    let config = json!({"company":company,"binding":"service","aliases":["alias"],"account":{"provider":"claude","account_ref":"A"},
 "audience":"hosted","operations":["turn"],"mode":"gateway_api_key","vault":"example-vault","tenant":Uuid::new_v4(),"client":Uuid::new_v4(),
 "gateway_url":"https://example.invalid/execute","expires_at":model::now()+600,"target":{"secret_name":"approved","version":"a".repeat(32)},
 "sources":{"reviewed":{"secret_name":"source","version":"c".repeat(32)}},
 "grants":[{"actor":principal("desktop2"),"permissions":["view"]},{"actor":principal("hermes"),"permissions":["use"]},
 {"actor":principal("publisher"),"permissions":["publish"]},{"actor":principal("maintainer"),"permissions":["maintain"]}]});
    tokio::fs::write(&file, serde_json::to_vec(&config).unwrap())
        .await
        .unwrap();
    let app = http::router(store.clone(), auth.clone()).merge(
        http::broker::configured(
            store.clone(),
            auth.clone(),
            file.clone(),
            fixture.clone(),
            fixture.clone(),
        )
        .await
        .unwrap(),
    );
    let status = |actor| tokens.create(actor, "openprofiler", model::now() + 300);
    let broker = |actor| tokens.create(actor, "hosted", model::now() + 300);
    let base = format!("/v1/companies/{company}/bindings");
    let action = |name: &str| format!("{base}/service/{name}");
    let call = || json!({"operation_id":Uuid::new_v4(),"operation_kind":"turn","expected_account":{"provider":"claude","account_ref":"A"}});
    let request = || json!({"operation_id":Uuid::new_v4()});
    let project = format!("/v1/control/companies/{company}/binding-projection");
    let write = format!("/v1/companies/{company}/accounts/claude/A/status");
    let patch = |state, revision| json!({"desired_status":state,"expected_revision":revision,"request_id":Uuid::new_v4()});
    assert_eq!(
        send(
            &app,
            "PUT",
            &project,
            &status("publisher"),
            projection(1, true)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let use_path = action("use");
    let user = broker("hermes");
    assert_eq!(
        send(&app, "POST", &use_path, &status("hermes"), call())
            .await
            .0,
        401
    );
    assert_eq!(send(&app, "POST", &use_path, &user, call()).await.0, 403);
    assert_eq!(
        send(
            &app,
            "PUT",
            &write,
            &status("operator"),
            patch("active", Value::Null)
        )
        .await
        .0,
        200
    );
    for actor in ["operator", "desktop2", "publisher", "maintainer"] {
        assert_eq!(
            send(&app, "POST", &use_path, &broker(actor), call())
                .await
                .0,
            403
        );
    }
    assert_eq!(
        send(
            &app,
            "POST",
            &action("view"),
            &broker("desktop2"),
            request()
        )
        .await
        .0,
        200
    );
    let mut bad = call();
    bad["secret"] = json!(CANARY);
    let (code, rejected) = send(&app, "POST", &use_path, &user, bad).await;
    assert_eq!(code, 400);
    assert!(!rejected.to_string().contains(CANARY));
    assert_eq!(fixture.opens.load(Ordering::SeqCst), 0);
    let once = call();
    let (code, body) = send(&app, "POST", &use_path, &user, once.clone()).await;
    assert_eq!(code, 200);
    assert_eq!(body["outcome"], "executed");
    assert_eq!(body.as_object().unwrap().len(), 2);
    assert_eq!(
        send(&app, "POST", &format!("{base}/alias/use"), &user, once)
            .await
            .0,
        409
    );
    // Pause after the vault read starts. The in-flight request must never reach the gateway.
    fixture.hold.store(true, Ordering::SeqCst);
    let pause = async {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            fixture.entered.notified(),
        )
        .await
        .unwrap();
        let reply = send(
            &app,
            "PUT",
            &write,
            &status("operator"),
            patch("paused", json!("1")),
        )
        .await;
        fixture.release.notify_one();
        assert_eq!(reply.0, 200);
    };
    let (blocked, _) = tokio::join!(send(&app, "POST", &use_path, &user, call()), pause);
    assert_eq!(blocked.0, 403);
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    assert_eq!(send(&app, "POST", &use_path, &user, call()).await.0, 403);
    assert_eq!(
        send(
            &app,
            "PUT",
            &write,
            &status("operator"),
            patch("active", json!("2"))
        )
        .await
        .0,
        200
    );
    assert_eq!(send(&app, "POST", &use_path, &user, call()).await.0, 200);
    assert_eq!(
        send(
            &app,
            "PUT",
            &project,
            &status("publisher"),
            projection(2, false)
        )
        .await
        .0,
        204
    );
    assert_eq!(send(&app, "POST", &use_path, &user, call()).await.0, 403);
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.opens.load(Ordering::SeqCst), 3);
    let publication =
        json!({"operation_id":Uuid::new_v4(),"source_ref":"reviewed","expected_generation":0});
    assert_eq!(
        send(&app, "POST", &action("publish"), &user, publication.clone())
            .await
            .0,
        403
    );
    for _ in 0..2 {
        assert_eq!(
            send(
                &app,
                "POST",
                &action("publish"),
                &broker("publisher"),
                publication.clone()
            )
            .await
            .0,
            200
        );
    }
    assert_eq!(fixture.writes.load(Ordering::SeqCst), 1);
    let recovery = json!({"operation_id":publication["operation_id"]});
    assert_eq!(
        send(
            &app,
            "POST",
            &action("reconcile"),
            &broker("publisher"),
            recovery.clone()
        )
        .await
        .0,
        403
    );
    assert_eq!(
        send(
            &app,
            "POST",
            &action("reconcile"),
            &broker("maintainer"),
            recovery
        )
        .await
        .0,
        200
    );
    assert_eq!(
        send(&app, "POST", &action("audit"), &user, request())
            .await
            .0,
        403
    );
    let (code, events) = send(
        &app,
        "POST",
        &action("audit"),
        &broker("maintainer"),
        request(),
    )
    .await;
    assert_eq!(code, 200);
    let entries = events["events"].as_array().unwrap();
    for disposition in [
        "allowed",
        "denied",
        "reauthenticate",
        "invalid_request",
        "conflict",
    ] {
        assert!(entries.iter().any(|row| row["disposition"] == disposition))
    }
    for private in [CANARY, "hermes", "maintainer", "example-vault", "desktop2"] {
        assert!(!events.to_string().contains(private))
    }
    tokio::fs::write(&file, b"{}").await.unwrap();
    assert_eq!(
        send(
            &app,
            "POST",
            &action("view"),
            &broker("desktop2"),
            request()
        )
        .await
        .0,
        503
    );
    server.abort();
}
