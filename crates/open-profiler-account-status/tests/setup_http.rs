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

#[tokio::test]
#[ignore = "requires disposable SQL"]
async fn add_account_registration_is_atomic_and_scoped() {
    let db_url = std::env::var("OPENPROFILER_TEST_DB_URL").unwrap();
    let engine = Engine::parse(&std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap()).unwrap();
    let company = format!("company-{}", Uuid::new_v4());
    let (store, auth, tokens, server) = status_fixture(engine, &db_url, &company, false).await;
    let app = http::router(store, auth);
    let token = |who| tokens.create(who, "openprofiler", model::now() + 300);
    let root = format!("/v1/control/companies/{company}");
    let publish = format!("{root}/binding-projection");
    let register = format!("{root}/setup-registrations");
    let path = format!("/v1/companies/{company}/setup-requests");
    let me = token("requester");
    let admin = token("publisher");
    let reviewer = token("reviewer");
    let mut current = projection(1, true);
    assert_eq!(
        send(&app, "PUT", &publish, &admin, current.clone()).await.0,
        StatusCode::NO_CONTENT
    );
    for provider in ["codex", "claude", "openai", "zai"] {
        let id = Uuid::new_v4();
        let subscription = matches!(provider, "codex" | "claude");
        let submission = json!({"request_id":id,"provider":provider,"account_mode":if subscription{"subscription"}else{"standard_api"},"declared_identity":"seat@example.invalid","environment":"qa","intended_use":if subscription{"desktop"}else{"omniroute_qa"}});
        let (status, receipt) = send(&app, "POST", &path, &me, submission.clone()).await;
        assert_eq!(status, StatusCode::OK);
        let proposal = json!({"label":"seat-01","users":[{"target":receipt["requester"],"use_account":false}]});
        let progress = format!("{path}/{id}/registration");
        assert_eq!(
            send(&app, "PUT", &progress, &me, proposal.clone()).await.0,
            StatusCode::CONFLICT
        );
        let review = json!({"review_id":Uuid::new_v4(),"expected_revision":1,"decision":"approved","identity_evidence_ref":"identity","ownership_evidence_ref":"ownership","entitlement_evidence_ref":"plan"});
        assert_eq!(
            send(
                &app,
                "PUT",
                &format!("{path}/{id}/review"),
                &reviewer,
                review.clone()
            )
            .await
            .0,
            StatusCode::OK
        );
        assert_eq!(
            send(&app, "PUT", &progress, &reviewer, proposal.clone())
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let mut bad = proposal.clone();
        bad["users"][0]["target"] = json!("a".repeat(64));
        assert_eq!(
            send(&app, "PUT", &progress, &me, bad).await.0,
            StatusCode::NOT_FOUND
        );
        let pending = send(&app, "PUT", &progress, &me, proposal.clone()).await;
        assert_eq!(pending.0, StatusCode::OK);
        assert_eq!(pending.1["registered"], false);
        assert_eq!(
            send(&app, "PUT", &progress, &me, proposal.clone()).await,
            pending
        );
        let mut replacement = proposal.clone();
        replacement["users"][0]["use_account"] = json!(true);
        assert_eq!(
            send(&app, "PUT", &progress, &me, replacement).await.0,
            StatusCode::CONFLICT
        );
        let mut next = current.clone();
        next["generation"] = json!(current["generation"].as_i64().unwrap() + 1);
        let key = json!({"provider":provider,"account_ref":"ref-01"});
        next["accounts"]
            .as_array_mut()
            .unwrap()
            .push(json!({"account":key,"display_name":"seat-01"}));
        next["grants"].as_array_mut().unwrap().push(json!({"account":key,"principal":principal("requester"),"use_account":false,"manage":false,"workload":null}));
        let publication = json!({"projection":next,"link":{"review_id":review["review_id"],"submission":submission,"account_ref":"ref-01","proposal":proposal}});
        assert_eq!(
            send(&app, "PUT", &register, &me, publication.clone())
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        let mut changed = publication.clone();
        changed["link"]["submission"]["declared_identity"] = json!("other@example.invalid");
        assert_eq!(
            send(&app, "PUT", &register, &admin, changed).await.0,
            StatusCode::CONFLICT
        );
        let mut stale = publication.clone();
        stale["projection"]["expires_at"] = json!(current["expires_at"].as_i64().unwrap() + 1);
        assert_eq!(
            send(&app, "PUT", &register, &admin, stale).await.0,
            StatusCode::CONFLICT
        );
        let mut extra = publication.clone();
        extra["projection"]["grants"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()["manage"] = json!(true);
        assert_eq!(
            send(&app, "PUT", &register, &admin, extra).await.0,
            StatusCode::FORBIDDEN
        );
        for _ in 0..2 {
            assert_eq!(
                send(&app, "PUT", &register, &admin, publication.clone())
                    .await
                    .0,
                StatusCode::NO_CONTENT
            );
        }
        let (status, tickets) = send(&app, "GET", &path, &me, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let ticket = tickets
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["submission"] == submission)
            .unwrap();
        assert_eq!(ticket["account_ref"], "ref-01");
        assert!(ticket.get("review").is_none());
        assert_eq!(
            send(&app, "GET", &path, &reviewer, Value::Null).await.1,
            json!([])
        );
        assert_eq!(
            send(&app, "GET", &progress, &reviewer, Value::Null).await.1["account_ref"],
            Value::Null
        );
        let visible = format!("/v1/companies/{company}/accounts/{provider}/ref-01");
        let account = send(&app, "GET", &visible, &me, Value::Null).await;
        assert_eq!(account.1["status"], "unknown");
        assert_eq!(account.1["revision"], Value::Null);
        current = next;
        current["generation"] = json!(current["generation"].as_i64().unwrap() + 1);
        current["grants"].as_array_mut().unwrap().pop();
        assert_eq!(
            send(&app, "PUT", &publish, &admin, current.clone()).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            send(&app, "GET", &progress, &me, Value::Null).await.1["account_ref"],
            Value::Null
        );
    }
    server.abort();
}
