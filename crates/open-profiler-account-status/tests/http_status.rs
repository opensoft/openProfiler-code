include!("support/status.rs");

#[tokio::test]
#[ignore = "requires the selected disposable PostgreSQL, MariaDB, or MySQL instance"]
async fn account_status_contract_on_real_database() {
    let db_url = std::env::var("OPENPROFILER_TEST_DB_URL").unwrap();
    let engine = Engine::parse(&std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap()).unwrap();
    let company = format!("company-{}", Uuid::new_v4());
    let prefix = format!("/v1/companies/{company}/accounts");
    let write = format!("{prefix}/claude/A/status");
    let detail = format!("{prefix}/claude/A");
    let admission = format!("{detail}/admissions");
    let publish = format!("/v1/control/companies/{company}/binding-projection");
    let (store, auth, tokens, jwks_server) = status_fixture(engine, &db_url, &company, false).await;
    let app = http::router(store.clone(), auth.clone());
    let fresh = http::router(Store::connect(engine, &db_url, true).await.unwrap(), auth);
    let token = |who| tokens.create(who, "openprofiler", model::now() + 300);
    let publisher = token("publisher");
    let operator = token("operator");
    assert_eq!(
        send(&app, "PUT", &publish, &publisher, projection(1, true))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let wrong = tokens.create("operator", "wrong-audience", model::now() + 300);
    let expired = tokens.create("operator", "openprofiler", model::now() - 1);
    for rejected in [wrong, expired] {
        assert_eq!(
            send(&app, "GET", &prefix, &rejected, Value::Null).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        send(&app, "GET", &prefix, &token("unknown"), Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&app, "GET", &prefix, &token("empty"), Value::Null)
            .await
            .1["accounts"],
        json!([])
    );
    assert_eq!(
        send(&app, "GET", &detail, &operator, Value::Null).await.1["status"],
        "unknown"
    );
    let (status, first) = send(
        &fresh,
        "GET",
        &format!("{prefix}?provider=claude&limit=1"),
        &operator,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(first["accounts"][0]["account_ref"], "A");
    assert_eq!(first["accounts"][0]["can_manage"], true);
    for reader in ["desktop2", "hermes"] {
        let (status, page) = send(&app, "GET", &prefix, &token(reader), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["accounts"][0]["account_ref"], "A");
        assert_eq!(page["accounts"][0]["can_manage"], false);
    }
    let (status, mixed) = send(&app, "GET", &prefix, &token("mixed"), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let rows = mixed["accounts"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["account_ref"], "A");
    assert_eq!(rows[0]["can_manage"], true);
    assert_eq!(rows[1]["account_ref"], "a");
    assert_eq!(rows[1]["can_manage"], false);
    assert_eq!(first["next_cursor"], "claude/A");
    let second_path = format!("{prefix}?provider=claude&limit=1&cursor=claude%2FA");
    let (status, second) = send(&fresh, "GET", &second_path, &operator, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(second["accounts"][0]["account_ref"], "a");
    assert_eq!(second["accounts"][0]["can_manage"], true);
    assert!(second["next_cursor"].is_null());
    let (status, restricted) =
        send(&fresh, "GET", &second_path, &token("desktop2"), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(restricted["accounts"], json!([]));
    let patch = |state, revision| json!({"desired_status":state,"expected_revision":revision,"request_id":Uuid::new_v4()});
    assert_eq!(
        send(
            &app,
            "PUT",
            &write,
            &token("desktop2"),
            patch("active", Value::Null)
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let same_first_a = patch("active", Value::Null);
    let same_first_b = patch("active", Value::Null);
    let (first, other) = tokio::join!(
        send(&app, "PUT", &write, &operator, same_first_a),
        send(&fresh, "PUT", &write, &operator, same_first_b)
    );
    assert!(matches!(
        (first.0, other.0),
        (StatusCode::OK, StatusCode::CONFLICT) | (StatusCode::CONFLICT, StatusCode::OK)
    ));
    let pause = patch("paused", json!("1"));
    assert_eq!(
        send(&app, "PUT", &write, &operator, pause.clone()).await.1["account"]["revision"],
        "2"
    );
    let operation = json!({"operation_id":Uuid::new_v4(),"operation_kind":"turn"});
    for consumer in ["desktop2", "hermes", "factory1"] {
        let consumer = token(consumer);
        let (_, observed) = send(&fresh, "GET", &detail, &consumer, Value::Null).await;
        assert_eq!(observed["status"], "paused");
        assert_eq!(observed["revision"], "2");
        let (_, denial) = send(&fresh, "POST", &admission, &consumer, operation.clone()).await;
        assert_eq!(denial["decision"], "paused");
        assert_eq!(denial["operation_id"], operation["operation_id"]);
    }
    let factory2 = token("factory2");
    let missing = send(
        &app,
        "GET",
        &format!("{prefix}/claude/missing"),
        &factory2,
        Value::Null,
    )
    .await;
    let denied = send(&app, "GET", &detail, &factory2, Value::Null).await;
    assert_eq!(denied.0, StatusCode::NOT_FOUND);
    assert_eq!(denied.1["code"], missing.1["code"]);
    assert_eq!(
        send(
            &app,
            "GET",
            &format!("{prefix}/claude/a"),
            &factory2,
            Value::Null
        )
        .await
        .1["status"],
        "unknown"
    );
    assert_eq!(
        send(&app, "PUT", &write, &operator, pause.clone()).await.1["outcome"],
        "replayed"
    );
    assert_eq!(
        send(&app, "PUT", &write, &operator, patch("paused", json!("2")))
            .await
            .1["outcome"],
        "noop"
    );
    assert_eq!(
        send(&app, "PUT", &write, &operator, patch("active", json!("2")))
            .await
            .1["account"]["revision"],
        "3"
    );
    let replay = send(&app, "PUT", &write, &operator, pause).await.1;
    assert_eq!(replay["outcome"], "replayed");
    assert_eq!(replay["accepted_revision"], "2");
    assert_eq!(replay["account"]["revision"], "3");
    let stale = send(&app, "PUT", &write, &operator, patch("paused", json!("1"))).await;
    assert_eq!(stale.0, StatusCode::CONFLICT);
    assert_eq!(stale.1["account"]["revision"], "3");
    assert_eq!(
        send(
            &app,
            "POST",
            &admission,
            &token("hermes"),
            operation.clone()
        )
        .await
        .1["decision"],
        "allow"
    );
    assert_eq!(
        send(&app, "PUT", &publish, &publisher, projection(2, false))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&app, "PUT", &publish, &publisher, projection(1, true))
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        send(&fresh, "GET", &detail, &token("hermes"), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&fresh, "POST", &admission, &token("factory1"), operation)
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    let pool = sqlx::AnyPool::connect(&db_url).await.unwrap();
    let count_sql = if engine == Engine::Postgres {
        "SELECT COUNT(*) FROM status_transition WHERE company_id=$1"
    } else {
        "SELECT COUNT(*) FROM status_transition WHERE company_id=?"
    };
    let count: i64 = sqlx::query_scalar(count_sql)
        .bind(&company)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 3);

    // Reserve the next audit key to force a failure after the status UPDATE.
    // The entire transition, including the status and request ID, must roll back.
    let insert_audit = if engine == Engine::Postgres {
        "INSERT INTO status_transition VALUES($1,'claude','A',4,'fixture','active','paused',0,'fixture')"
    } else {
        "INSERT INTO status_transition VALUES(?,'claude','A',4,'fixture','active','paused',0,'fixture')"
    };
    sqlx::query(insert_audit)
        .bind(&company)
        .execute(&pool)
        .await
        .unwrap();
    let rollback_edit = patch("paused", json!("3"));
    assert_eq!(
        send(&app, "PUT", &write, &operator, rollback_edit.clone())
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        send(&fresh, "GET", &detail, &operator, Value::Null).await.1["revision"],
        "3"
    );
    let delete_audit = if engine == Engine::Postgres {
        "DELETE FROM status_transition WHERE company_id=$1 AND revision=4"
    } else {
        "DELETE FROM status_transition WHERE company_id=? AND revision=4"
    };
    sqlx::query(delete_audit)
        .bind(&company)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        send(&app, "PUT", &write, &operator, rollback_edit).await.1["account"]["revision"],
        "4"
    );

    let approved = serde_json::from_value::<model::Projection>(projection(2, false)).unwrap();
    let superseded = serde_json::from_value::<model::Projection>(projection(1, true)).unwrap();
    assert!(matches!(
        store.renew_approved(&company, &superseded).await,
        Err(opensoft_open_profiler_account_status::store::Fault::ProjectionConflict)
    ));
    let (renewed_generation, renewed_expiry) = store
        .renew_approved(&company, &approved)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(renewed_generation, 3);
    assert!(renewed_expiry > approved.expires_at);
    assert_eq!(
        send(&fresh, "GET", &detail, &operator, Value::Null).await.1["revision"],
        "4"
    );

    let expire = if engine == Engine::Postgres {
        "UPDATE company_projection SET expires_at=0 WHERE company_id=$1"
    } else {
        "UPDATE company_projection SET expires_at=0 WHERE company_id=?"
    };
    sqlx::query(expire)
        .bind(&company)
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        store.renew_approved(&company, &approved).await,
        Err(opensoft_open_profiler_account_status::store::Fault::ProjectionConflict)
    ));
    assert_eq!(
        send(&fresh, "GET", &detail, &operator, Value::Null).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        send(
            &fresh,
            "POST",
            &admission,
            &operator,
            json!({"operation_id":Uuid::new_v4(),"operation_kind":"activation"})
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    // Reconciliation preserves the paused revision and the independent Medx
    // assignment. A later reactivation cannot reinstate a removed catalog grant.
    let human = token("empty");
    let turn = || json!({"operation_id":Uuid::new_v4(),"operation_kind":"turn"});
    let linked = composed(&company, 4, true);
    assert_eq!(
        send(&app, "PUT", &publish, &publisher, linked.clone())
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&fresh, "POST", &admission, &human, turn()).await.1["decision"],
        "paused"
    );
    assert_eq!(
        send(
            &app,
            "PUT",
            &publish,
            &publisher,
            composed(&company, 5, false)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&app, "PUT", &publish, &publisher, linked).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        send(&fresh, "POST", &admission, &human, turn()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&app, "PUT", &write, &operator, patch("active", json!("4")))
            .await
            .1["account"]["revision"],
        "5"
    );
    assert_eq!(
        send(&fresh, "POST", &admission, &human, turn()).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&fresh, "POST", &admission, &token("factory1"), turn())
            .await
            .1["decision"],
        "allow"
    );
    jwks_server.abort();
}

// Exercise the 003 composer through the same 002 endpoint the publisher uses.
fn composed(company: &str, generation: i64, linked: bool) -> Value {
    use opensoft_open_profiler_account_status::catalog::IndependentGrants;
    use opensoft_open_profiler_catalog::{
        Assignment, Catalog, Grants, Principal, Publication, Source,
    };
    use sha2::{Digest, Sha256};
    let now = model::now();
    let issuer = "https://issuer.example.invalid".to_owned();
    let source = Source {
        company: company.into(),
        issuer: issuer.clone(),
        required_team: None,
        broker_ref: "broker".into(),
        repository: "team/catalog".into(),
    };
    let bytes=serde_json::to_vec(&json!({"version":1,"company":company,"profiles":[
 {"profile_id":"p","provider":"claude","account_ref":"A","name":"p","aliases":["primary"],"display_name":"Shared","expected_identity":"one","destination":"managed/p","binding_ref":"binding"}]})).unwrap();
    let digest = Sha256::digest(&bytes).into();
    let catalog = Catalog::read(source, [13; 32], |_| Ok(bytes)).unwrap();
    let mut publication = Publication {
        company: company.into(),
        generation,
        expires_at: now + 600,
        assignments: vec![],
    };
    if linked {
        let visibility = Grants {
            company: company.into(),
            principal: Principal {
                issuer,
                subject: "empty".into(),
                client_id: "fixture-client".into(),
                github_id: 22,
            },
            catalog_digest: digest,
            generation: generation as u64,
            expires_at: now + 300,
            teams: Default::default(),
            profile_ids: ["p".into()].into(),
        };
        publication.assignments.push(Assignment {
            visibility,
            use_profiles: ["p".into()].into(),
        });
    }
    let scoped = catalog.project(generation - 1, publication, now).unwrap();
    let base = IndependentGrants {
        company: company.into(),
        approved: serde_json::from_value(projection(generation, true)).unwrap(),
    };
    serde_json::to_value(base.compose(&scoped, now).unwrap()).unwrap()
}
