include!("support/status.rs");

// Exercise both providers against the same migrated fixture.
async fn verify_codex_enrollment(app: &Router, company: &str, tokens: &Tokens) {
    let token = |who| tokens.create(who, "openprofiler", model::now() + 300);
    let publish = format!("/v1/control/companies/{company}/binding-projection");
    let path = format!("/v1/companies/{company}/setup-requests");
    let list = format!("/v1/companies/{company}/accounts?provider=codex");
    let id = Uuid::new_v4();
    let requester = token("requester");
    let publisher = token("publisher");
    let mut scope = projection(1, true);
    let request = json!({
        "request_id":id, "provider":"codex", "account_mode":"subscription",
        "declared_identity":"member@example.invalid", "environment":"qa", "intended_use":"desktop"
    });
    for (key, value) in [
        ("intended_use", "omniroute_qa"),
        ("provider", "openai"),
        ("api_key", "forbidden"),
    ] {
        let mut invalid = request.clone();
        invalid[key] = json!(value);
        assert_eq!(
            send(app, "POST", &path, &requester, invalid).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let response = send(app, "POST", &path, &requester, request.clone()).await;
    assert_eq!(response.1["state"], "pending");
    assert_eq!(
        send(app, "POST", &path, &requester, request).await,
        response
    );
    let review = json!({
        "review_id":Uuid::new_v4(),"expected_revision":1,"decision":"approved",
        "identity_evidence_ref":"identity","ownership_evidence_ref":"owner","entitlement_evidence_ref":"plan"
    });
    let review_path = format!("{path}/{id}/review");
    assert_eq!(
        send(app, "PUT", &review_path, &requester, review.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(app, "PUT", &review_path, &token("reviewer"), review)
            .await
            .1["state"],
        "approved"
    );
    let key = json!({"provider":"codex","account_ref":"seat-a"});
    scope["accounts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"account":key,"display_name":"QA seat"}));
    scope["generation"] = json!(2);
    assert_eq!(
        send(app, "PUT", &publish, &requester, scope.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(app, "PUT", &publish, &publisher, scope.clone())
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(app, "GET", &list, &requester, Value::Null).await.1["accounts"],
        json!([])
    );
    scope["generation"] = json!(3);
    scope["grants"].as_array_mut().unwrap().push(json!({"account":key,"principal":principal("operator"),"manage":true,"use_account":false,"workload":null}));
    assert_eq!(
        send(app, "PUT", &publish, &publisher, scope).await.0,
        StatusCode::NO_CONTENT
    );
    let rows = send(app, "GET", &list, &token("operator"), Value::Null)
        .await
        .1;
    assert_eq!(rows["accounts"][0]["status"], "unknown");
    assert_eq!(rows["accounts"][0]["revision"], Value::Null);
}

#[tokio::test]
#[ignore = "requires the selected disposable PostgreSQL, MariaDB, or MySQL instance"]
async fn setup_is_inert_company_scoped_and_independently_reviewed() {
    let db_url = std::env::var("OPENPROFILER_TEST_DB_URL").unwrap();
    let engine = Engine::parse(&std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap()).unwrap();
    let company = format!("company-{}", Uuid::new_v4());
    let other = format!("company-{}", Uuid::new_v4());
    let (store, auth, tokens, server) = status_fixture(engine, &db_url, &company, false).await;
    let app = http::router(store.clone(), auth);
    let token = |who| tokens.create(who, "openprofiler", model::now() + 300);
    let publish = format!("/v1/control/companies/{company}/binding-projection");
    assert_eq!(
        send(
            &app,
            "PUT",
            &publish,
            &token("publisher"),
            projection(1, true)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let id = Uuid::new_v4();
    let path = format!("/v1/companies/{company}/setup-requests");
    let item = format!("{path}/{id}");
    let submission = json!({
        "request_id":id,
        "provider":"zai",
        "account_mode":"standard_api",
        "declared_identity":"qa@example.invalid",
        "environment":"qa",
        "intended_use":"omniroute_qa"
    });
    let requester = token("requester");
    let reviewer = token("reviewer");
    let (status, created) = send(&app, "POST", &path, &requester, submission.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["state"], "pending");
    assert_eq!(created["revision"], 1);
    assert_eq!(
        send(&app, "POST", &path, &requester, submission.clone())
            .await
            .1,
        created
    );
    assert_eq!(
        send(&app, "GET", &item, &token("operator"), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &app,
            "GET",
            &item.replace(&company, &other),
            &requester,
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let review = json!({
        "review_id":Uuid::new_v4(),
        "expected_revision":1,
        "decision":"approved",
        "identity_evidence_ref":"qa-identity-001",
        "ownership_evidence_ref":"qa-ownership-001",
        "entitlement_evidence_ref":"qa-plan-001"
    });
    assert_eq!(
        send(
            &app,
            "PUT",
            &format!("{item}/review"),
            &requester,
            review.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, approved) = send(
        &app,
        "PUT",
        &format!("{item}/review"),
        &reviewer,
        review.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(approved["state"], "approved");
    assert_eq!(approved["revision"], 2);
    assert_eq!(
        send(
            &app,
            "PUT",
            &format!("{item}/review"),
            &reviewer,
            review.clone()
        )
        .await
        .1,
        approved
    );
    let mut changed = review;
    changed["decision"] = json!("rejected");
    changed["reason_code"] = json!("plan_unverified");
    assert_eq!(
        send(&app, "PUT", &format!("{item}/review"), &reviewer, changed)
            .await
            .0,
        StatusCode::CONFLICT
    );
    // Review alone must not add a status account or grant.
    let list = format!("/v1/companies/{company}/accounts?provider=zai");
    assert_eq!(
        send(&app, "GET", &list, &requester, Value::Null).await.1["accounts"],
        json!([])
    );
    verify_codex_enrollment(&app, &company, &tokens).await;
    server.abort();
}
