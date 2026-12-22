include!("support/status.rs");

// Both cases initialize the same disposable schema. Only one fixture should
// run DDL at a time, even when the test harness runs them in parallel.
async fn access_fixture(
    engine: Engine,
    url: &str,
    company: &str,
) -> (Store, Auth, Tokens, tokio::task::JoinHandle<()>) {
    static SETUP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = SETUP.lock().await;
    status_fixture(engine, url, company, false).await
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL, MariaDB or MySQL database"]
async fn workload_access_lifecycle() {
    let url = std::env::var("OPENPROFILER_TEST_DB_URL").unwrap();
    let engine = Engine::parse(&std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap()).unwrap();
    let company = format!("access-{}", Uuid::new_v4());
    let base = format!("/v1/companies/{company}");
    let path = format!("{base}/access");
    let publish = format!("/v1/control/companies/{company}/binding-projection");
    let account = format!("{base}/accounts/claude/A");
    let (store, auth, tokens, jwks) = access_fixture(engine, &url, &company).await;
    let app = http::router(store, auth.clone());
    let other = http::router(Store::connect(engine, &url, true).await.unwrap(), auth);
    let token = |who| tokens.create(who, "openprofiler", model::now() + 300);
    let operator = token("operator");
    let factory2 = token("factory2");
    let desktop2 = token("desktop2");
    let mixed = token("mixed");
    let worker = token("factory1");
    let issuer = token("publisher");
    let mut initial = projection(1, true);
    for g in initial["grants"].as_array_mut().unwrap() {
        if g["principal"]["subject"] == "factory1" {
            g["use_account"] = json!(false)
        }
    }
    assert_eq!(
        send(&app, "PUT", &publish, &issuer, initial.clone())
            .await
            .0,
        204
    );
    let index = |actor| send(&app, "GET", &path, actor, Value::Null);
    let (code, matrix) = index(&operator).await;
    assert_eq!(code, 200);
    assert_eq!(matrix["managed"].as_array().unwrap().len(), 2);
    let own = index(&worker).await.1;
    assert_eq!(own["columns"].as_array().unwrap().len(), 1);
    assert_eq!(own["cells"][0]["level"], "read");
    assert!(own["managed"].as_array().unwrap().is_empty());
    let id = Uuid::new_v4();
    let request = json!({"operation_id":id,"account":{"provider":"claude","account_ref":"A"},"target":own["actor"],"revision":own["revision"],"change":{"kind":"request","purpose":"turn","level":"use","hours":2}});
    let change = |actor, body| send(&app, "POST", &path, actor, body);
    assert_eq!(change(&factory2, request.clone()).await.0, 403);
    assert_eq!(change(&desktop2, request.clone()).await.0, 403);
    assert_eq!(change(&worker, request.clone()).await.0, 200);
    assert_eq!(change(&worker, request.clone()).await.0, 200);
    let mut decision = request.clone();
    decision["operation_id"] = json!(Uuid::new_v4());
    decision["change"] = json!({"kind":"review","request_id":id,"approve":true});
    assert_eq!(change(&operator, decision.clone()).await.0, 409);
    decision["revision"] = index(&operator).await.1["revision"].clone();
    assert_eq!(change(&worker, decision.clone()).await.0, 403);
    assert_eq!(change(&mixed, decision.clone()).await.0, 403);
    let admission = format!("{account}/admissions");
    let write = format!("{account}/status");
    let turn = || {
        send(
            &other,
            "POST",
            &admission,
            &worker,
            json!({"operation_id":Uuid::new_v4(),"operation_kind":"turn"}),
        )
    };
    assert_eq!(turn().await.0, 403);
    let mut rejection = decision.clone();
    rejection["operation_id"] = json!(Uuid::new_v4());
    rejection["change"]["approve"] = json!(false);
    let result = change(&operator, decision.clone()).await;
    assert_eq!(result.0, 200, "{:?}", result.1);
    assert_eq!(change(&operator, rejection).await.0, 409);
    assert_eq!(turn().await.1["decision"], "unknown");
    let status = |value: &str, revision: Value| {
        send(
            &app,
            "PUT",
            &write,
            &operator,
            json!({"request_id":Uuid::new_v4(),"desired_status":value,"expected_revision":revision}),
        )
    };
    assert_eq!(status("active", Value::Null).await.0, 200);
    assert_eq!(turn().await.1["decision"], "allow");
    assert_eq!(status("paused", json!("1")).await.0, 200);
    assert_eq!(turn().await.1["decision"], "paused");
    let mut withdraw = decision.clone();
    withdraw["operation_id"] = json!(Uuid::new_v4());
    withdraw["revision"] = result.1["revision"].clone();
    withdraw["change"] = json!({"kind":"revoke"});
    assert_eq!(change(&operator, withdraw.clone()).await.0, 200);
    assert_eq!(change(&operator, decision).await.0, 200);
    assert_eq!(status("active", json!("2")).await.0, 200);
    assert_eq!(turn().await.0, 404);
    assert_eq!(
        send(&other, "GET", &account, &worker, Value::Null).await.0,
        404
    );
    initial["generation"] = json!(2);
    assert_eq!(
        send(&app, "PUT", &publish, &issuer, initial.clone())
            .await
            .0,
        204
    );
    assert_eq!(turn().await.0, 404);
    let mut sponsored = request;
    sponsored["operation_id"] = json!(Uuid::new_v4());
    sponsored["revision"] = index(&operator).await.1["revision"].clone();
    sponsored["change"]["level"] = json!("read");
    let reviewed = change(&operator, sponsored.clone()).await;
    assert_eq!(reviewed.0, 200);
    let mut deny = withdraw;
    deny["revision"] = reviewed.1["revision"].clone();
    deny["operation_id"] = json!(Uuid::new_v4());
    deny["change"] =
        json!({"kind":"review","request_id":sponsored["operation_id"],"approve":false});
    assert_eq!(change(&operator, deny.clone()).await.0, 403);
    assert_eq!(change(&mixed, deny).await.0, 200);
    assert_eq!(turn().await.0, 404);
    assert_eq!(
        index(&operator).await.1["history"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert!(index(&desktop2).await.1["history"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        send(
            &app,
            "GET",
            "/v1/companies/different/access",
            &operator,
            Value::Null
        )
        .await
        .0,
        403
    );
    jwks.abort();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL, MariaDB or MySQL database"]
async fn ending_an_exception_restores_only_the_effective_baseline() {
    let url = std::env::var("OPENPROFILER_TEST_DB_URL").unwrap();
    let engine = Engine::parse(&std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap()).unwrap();
    let company = format!("access-{}", Uuid::new_v4());
    let path = format!("/v1/companies/{company}/access");
    let publish = format!("/v1/control/companies/{company}/binding-projection");
    let account = format!("/v1/companies/{company}/accounts/claude/A");
    let (store, auth, tokens, jwks) = access_fixture(engine, &url, &company).await;
    let app = http::router(store, auth.clone());
    let other = http::router(Store::connect(engine, &url, true).await.unwrap(), auth);
    let token = |who| tokens.create(who, "openprofiler", model::now() + 300);
    let manager = token("operator");
    let outsider = token("desktop2");
    let other_worker = token("factory2");
    let second_reviewer = token("mixed");
    let worker = token("factory1");
    let publisher = token("publisher");
    let mut scope = projection(1, true);
    for g in scope["grants"].as_array_mut().unwrap() {
        if g["principal"]["subject"] == "factory1" {
            g["use_account"] = json!(false);
        }
    }
    let renew = |data| send(&app, "PUT", &publish, &publisher, data);
    assert_eq!(renew(scope.clone()).await.0, 204);
    let status = format!("{account}/status");
    let activate =
        json!({"request_id":Uuid::new_v4(),"desired_status":"active","expected_revision":null});
    assert_eq!(send(&app, "PUT", &status, &manager, activate).await.0, 200);
    let admission = format!("{account}/admissions");
    let admit = || {
        send(
            &other,
            "POST",
            &admission,
            &worker,
            json!({"operation_kind":"turn","operation_id":Uuid::new_v4()}),
        )
    };
    let read = || send(&other, "GET", &account, &worker, Value::Null);
    let matrix = || send(&app, "GET", &path, &worker, Value::Null);
    let apply = |who, body| send(&app, "POST", &path, who, body);
    let worker_id = matrix().await.1["actor"].clone();
    let action = |view: &Value, change: Value| {
        json!({
            "operation_id":Uuid::new_v4(), "revision":view["revision"], "target":worker_id,
            "account":{"provider":"claude","account_ref":"A"}, "change":change
        })
    };
    let end = |view: &Value| action(view, json!({"kind":"end_temporary"}));
    let baseline = matrix().await.1;
    assert_eq!(apply(&manager, end(&baseline)).await.0, 409);
    assert_eq!(admit().await.0, 403);

    // The first grant upgrades a read binding. The second overrides a full withdrawal.
    let mut replay = None;
    for withdrawn in [false, true] {
        let request = action(
            &matrix().await.1,
            json!({"kind":"request","level":"use","hours":1,"purpose":"validation"}),
        );
        let (code, pending) = apply(&worker, request.clone()).await;
        assert_eq!(code, 200);
        assert_eq!(apply(&manager, end(&pending)).await.0, 409);
        let review = action(
            &pending,
            json!({"kind":"review","approve":true,"request_id":request["operation_id"]}),
        );
        let (code, approved) = apply(&manager, review).await;
        assert_eq!(code, 200);
        assert_eq!(admit().await.1["decision"], "allow");
        let cell = matrix().await.1["cells"][0].clone();
        assert_eq!(cell["level"], "use");
        assert_eq!(
            cell["temporary"],
            if withdrawn {
                json!({"restores":null})
            } else {
                json!({"restores":"read"})
            }
        );
        assert_eq!(apply(&worker, end(&approved)).await.0, 403);
        assert_eq!(apply(&outsider, end(&approved)).await.0, 403);
        assert_eq!(apply(&manager, end(&pending)).await.0, 409);
        if let Some(previous) = replay.take() {
            assert_eq!(apply(&manager, previous).await.0, 200);
            assert_eq!(admit().await.1["decision"], "allow");
        }
        let operation = end(&approved);
        let (code, ended) = apply(&manager, operation.clone()).await;
        assert_eq!(code, 200);
        assert_ne!(ended["revision"], approved["revision"]);
        assert_eq!(apply(&manager, operation.clone()).await.0, 200);
        assert_eq!(apply(&manager, end(&ended)).await.0, 409);
        let mut conflict = operation.clone();
        conflict["change"] = json!({"kind":"revoke"});
        assert_eq!(apply(&manager, conflict).await.0, 409);
        replay = Some(operation);
        let legacy = matrix().await.1;
        assert!(legacy["history"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["action"]["change"]["kind"] != "end_temporary"));
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&path)
                    .header("Authorization", format!("Bearer {manager}"))
                    .header("OpenProfiler-Access-History", "2")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let audit: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 256 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            audit["history"][0]["action"]["change"]["kind"],
            "end_temporary"
        );
        assert_eq!(audit["history"][0]["actor"], approved["actor"]);
        assert_eq!(audit["history"][0]["action"]["target"], worker_id);
        scope["generation"] = json!(if withdrawn { 3 } else { 2 });
        assert_eq!(renew(scope.clone()).await.0, 204);
        let current = matrix().await.1;
        let restored = &current["cells"][0];
        assert!(restored.get("temporary").is_none());
        assert!(restored["until"].is_null());
        if withdrawn {
            assert!(restored["level"].is_null());
            assert_eq!(read().await.0, 404);
            assert_eq!(admit().await.0, 404);
        } else {
            assert_eq!(restored["level"], "read");
            assert_eq!(read().await.1["status"], "active");
            assert_eq!(admit().await.0, 403);
            let revoke = action(&current, json!({"kind":"revoke"}));
            assert_eq!(apply(&manager, revoke).await.0, 200);
            assert_eq!(read().await.0, 404);
            assert_eq!(admit().await.0, 404);
        }
    }

    // A sponsored read exception has no assignment to restore on A.
    // The separate account "a" must keep its original use permission.
    let other_view = || send(&other, "GET", &path, &other_worker, Value::Null);
    let before = other_view().await.1;
    let sponsored = |view: &Value, change: Value| {
        let mut body = action(view, change);
        body["target"] = before["actor"].clone();
        body
    };
    let req = sponsored(
        &before,
        json!({"kind":"request","level":"read","purpose":"planning","hours":1}),
    );
    let (code, pending) = apply(&manager, req.clone()).await;
    assert_eq!(code, 200);
    let decision = sponsored(
        &pending,
        json!({"kind":"review","request_id":req["operation_id"],"approve":true}),
    );
    let (code, approved) = apply(&second_reviewer, decision).await;
    assert_eq!(code, 200);
    let read_other = || send(&other, "GET", &account, &other_worker, Value::Null);
    assert_eq!(read_other().await.0, 200);
    let stop = sponsored(&approved, json!({"kind":"end_temporary"}));
    assert_eq!(apply(&manager, stop).await.0, 200);
    assert_eq!(read_other().await.0, 404);
    assert_eq!(other_view().await.1["cells"], before["cells"]);
    jwks.abort();
}
