include!("support/status.rs");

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
    let (store, auth, tokens, jwks) = status_fixture(engine, &url, &company, false).await;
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
