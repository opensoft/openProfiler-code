use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    routing::get,
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use opensoft_open_profiler_account_status::{
    auth::{Auth, IdentityConfig},
    http::{catalog_router, CatalogAuthority},
    model::{self, Principal, Projection},
    store::Fault,
};
use rsa::{
    pkcs8::{EncodePrivateKey, LineEnding},
    traits::PublicKeyParts,
    RsaPrivateKey,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

#[derive(Clone)]
struct Live(Arc<Mutex<Projection>>);
impl CatalogAuthority for Live {
    async fn projection(&self, company: &str, user: &Principal) -> Result<Projection, Fault> {
        let scope = self.0.lock().unwrap();
        if company != "red" || !scope.members.contains(user) {
            return Err(Fault::Scope);
        }
        Ok(scope.clone())
    }
}

async fn call(
    app: &Router,
    token: &str,
    method: &str,
    route: &str,
    body: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("/v1/companies/red/profiles{route}"))
        .header("Content-Type", "application/json");
    if !token.is_empty() {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(
        response
            .headers()
            .get("Cache-Control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "{status}"
    );
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("HIDDEN-SENTINEL"));
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn authenticated_bench_flow_rechecks_live_grants_at_every_boundary() {
    bench_flow(false).await;
}

#[tokio::test]
#[ignore = "requires the selected disposable status database"]
async fn authenticated_bench_flow_on_writer() {
    bench_flow(true).await;
}

async fn bench_flow(database: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let issuer = format!("https://{address}");
    let key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let jwks = json!({"keys":[{"kty":"RSA","alg":"RS256","use":"sig","kid":"test",
 "n":URL_SAFE_NO_PAD.encode(key.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(key.e().to_bytes_be())}]});
    let jwks_task = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route("/jwks", get(move || async move { Json(jwks) })),
        )
        .await
        .unwrap()
    });
    let config:IdentityConfig=serde_json::from_value(json!({"issuer":issuer,"jwks_url":format!("http://{address}/jwks"),"audience":"status","publishers":{"red":[{"subject":"publisher","client_id":"bench"}]}})).unwrap();
    let auth = Auth::connect(config, true).await.unwrap();
    let private =
        EncodingKey::from_rsa_pem(key.to_pkcs8_pem(LineEnding::LF).unwrap().as_bytes()).unwrap();
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test".into());
    let now = model::now();
    let jwt = |sub: &str, aud: Value| {
        encode(
            &header,
            &json!({"iss":issuer,"sub":sub,"aud":aud,"azp":"bench","exp":now+600,"github_id":9999}),
            &private,
        )
        .unwrap()
    };
    let user = jwt("alice", json!("profiles"));
    let person = |sub: &str| json!({"subject":sub,"client_id":"bench"});
    let account = |id: &str| json!({"provider":"claude","account_ref":id});
    let record = |id: &str| json!({"profile_id":id,"account_ref":id,"name":id,"provider":"claude","aliases":[],"display_name":id,"binding_ref":format!("binding-{id}"),"expected_identity":id,"destination":format!("managed/{id}")});
    let doc = json!({"version":1,"company":"red","profiles":[record("alpha"),record("omega"),record("HIDDEN-SENTINEL")]});
    let bytes = serde_json::to_vec(&doc).unwrap();
    fs::write(path("catalog"), &bytes).unwrap();
    let link = |sub: &str| json!({"subject":sub,"client_id":"bench","github_id":314,"teams":[72],"profile_ids":["omega","alpha"]});
    let policy = json!({"issuer":issuer,"company":"red","repository":"example/profiles","catalog_sha256":format!("{:x}",Sha256::digest(&bytes)),"generation":11,"expires_at":now+600,"links":[link("alice"),link("bob"),link("publisher")]});
    fs::write(path("policy"), policy.to_string()).unwrap();
    fs::write(path("key"), [8; 32]).unwrap();
    let settings = json!({"audience":"profiles","key_file":path("key"),"companies":[{"company":"red","repository":"example/profiles","broker_ref":"broker","required_team":72,"catalog_file":path("catalog"),"policy_file":path("policy")}]});
    fs::write(path("settings"), settings.to_string()).unwrap();
    let mut grants = Vec::new();
    for sub in ["alice", "bob"] {
        for id in ["alpha", "omega"] {
            grants.push(json!({"principal":person(sub),"account":account(id),"manage":false,"use_account":false,"workload":null}));
        }
    }
    let projection:Projection=serde_json::from_value(json!({"generation":11,"expires_at":now+500,"members":[person("alice"),person("bob"),person("publisher")],"accounts":[{"account":account("alpha")},{"account":account("omega")}],"grants":grants})).unwrap();
    let live = Live(Arc::new(Mutex::new(projection)));
    let app = catalog_router(auth.clone(), live.clone(), &path("settings"))
        .await
        .unwrap();
    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/companies/blue/profiles")
                .header("Authorization", format!("Bearer {user}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let (status, page) = call(&app, &user, "GET", "?limit=1", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["profiles"][0]["profile_id"], "alpha");
    let bob = jwt("bob", json!("profiles"));
    let cursor = format!("?limit=1&cursor={}", page["next_cursor"].as_str().unwrap());
    assert_eq!(
        call(&app, &user, "GET", &cursor, Value::Null).await.1["profiles"][0]["profile_id"],
        "omega"
    );
    assert_eq!(
        call(&app, &bob, "GET", &cursor, Value::Null).await.0,
        StatusCode::BAD_REQUEST
    );
    for token in [
        String::new(),
        "invalid".into(),
        jwt("alice", json!("status")),
        jwt("alice", json!(["status", "profiles"])),
    ] {
        assert_eq!(
            call(&app, &token, "GET", "", Value::Null).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    for subject in ["publisher", "unlinked"] {
        assert_eq!(
            call(
                &app,
                &jwt(subject, json!("profiles")),
                "GET",
                "",
                Value::Null
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    for id in ["HIDDEN-SENTINEL", "missing"] {
        let (status, body) =
            call(&app, &user, "POST", "/preview", json!({"profile_ids":[id]})).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], "profile_not_found");
    }
    for invalid in [
        json!({"profile_ids":[]}),
        json!({"profile_ids":["alpha","alpha"]}),
        json!({"profile_ids":["alpha"],"github_id":314}),
        json!({"profile_ids":["alpha"],"company":"blue"}),
        json!({"profile_ids":["alpha"],"destination":"private"}),
    ] {
        assert_eq!(
            call(&app, &user, "POST", "/preview", invalid).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        call(
            &app,
            &user,
            "POST",
            "/preview",
            json!({"profile_ids":["alpha"],"revision":"old"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let selected = json!({"profile_ids":["omega"],"revision":page["revision"]});
    let (status, preview) = call(&app, &user, "POST", "/preview", selected).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(preview["profiles"][0]["profile_id"], "omega");
    assert!(preview["expires_at"].as_i64().unwrap() <= model::now() + 300);
    let apply = json!({"review_ref":preview["review_ref"],"request_id":preview["request_id"]});
    let replica = catalog_router(auth.clone(), live.clone(), &path("settings"))
        .await
        .unwrap();
    let (status, accepted) = call(&replica, &user, "POST", "/apply", apply.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(accepted["profiles"], preview["profiles"]);
    assert_eq!(accepted["request_id"], apply["request_id"]);
    assert!(accepted.get("review_ref").is_none());
    assert_eq!(
        call(&app, &user, "POST", "/apply", apply.clone()).await.1,
        accepted
    );
    assert_eq!(
        call(&app, &bob, "POST", "/apply", apply.clone()).await.0,
        StatusCode::CONFLICT
    );
    for key in ["request_id", "review_ref"] {
        let mut altered = apply.clone();
        let value = apply[key].as_str().unwrap();
        let first = if value.starts_with('a') { "b" } else { "a" };
        altered[key] = format!("{first}{}", &value[1..]).into();
        assert_eq!(
            call(&app, &user, "POST", "/apply", altered).await.0,
            StatusCode::CONFLICT
        );
    }
    let mut changed = apply.clone();
    changed["profile_ids"] = json!(["alpha"]);
    assert_eq!(
        call(&app, &user, "POST", "/apply", changed).await.0,
        StatusCode::BAD_REQUEST
    );
    if database {
        check_writer(auth.clone(), &path("settings"), &user, &live, apply.clone()).await;
    }

    // A withdrawal on either side removes the profile before pagination.
    let mut duplicate = policy.clone();
    duplicate["links"]
        .as_array_mut()
        .unwrap()
        .push(link("alice"));
    fs::write(path("policy"), duplicate.to_string()).unwrap();
    assert_eq!(
        call(&app, &user, "GET", "", Value::Null).await.0,
        StatusCode::FORBIDDEN
    );
    let mut revoked = policy.clone();
    revoked["links"][0]["profile_ids"] = json!(["alpha"]);
    fs::write(path("policy"), revoked.to_string()).unwrap();
    assert_eq!(
        call(&app, &user, "POST", "/apply", apply.clone()).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&app, &user, "GET", "", Value::Null).await.1["profiles"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut other_link = policy.clone();
    other_link["links"][0]["github_id"] = json!(9999);
    fs::write(path("policy"), other_link.to_string()).unwrap();
    assert_eq!(
        call(&app, &user, "POST", "/apply", apply.clone()).await.0,
        StatusCode::CONFLICT
    );
    other_link["links"][0]["teams"] = json!([]);
    fs::write(path("policy"), other_link.to_string()).unwrap();
    assert_eq!(
        call(&app, &user, "GET", "", Value::Null).await.0,
        StatusCode::FORBIDDEN
    );

    let mut replacement = doc.clone();
    replacement["profiles"][1]["display_name"] = "Renamed".into();
    let updated = serde_json::to_vec(&replacement).unwrap();
    fs::write(path("catalog"), &updated).unwrap();
    fs::write(path("policy"), policy.to_string()).unwrap();
    assert_eq!(
        call(&app, &user, "POST", "/apply", apply.clone()).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let mut next = policy.clone();
    next["catalog_sha256"] = format!("{:x}", Sha256::digest(updated)).into();
    fs::write(path("policy"), next.to_string()).unwrap();
    assert_eq!(
        call(&app, &user, "POST", "/apply", apply.clone()).await.0,
        StatusCode::CONFLICT
    );
    fs::write(path("catalog"), bytes).unwrap();
    fs::write(path("policy"), policy.to_string()).unwrap();
    let human = live.0.lock().unwrap().clone();
    {
        let mut data = live.0.lock().unwrap();
        for g in data
            .grants
            .iter_mut()
            .filter(|g| g.principal.subject == "alice")
        {
            g.workload = Some(model::WorkloadScope {
                environment: "test".into(),
                factory_instance: "example".into(),
                role: "worker".into(),
                host: None,
                persona: None,
            });
        }
    }
    assert_eq!(
        call(&app, &user, "GET", "", Value::Null).await.0,
        StatusCode::FORBIDDEN
    );
    *live.0.lock().unwrap() = human;
    let mut renewal = policy.clone();
    renewal["generation"] = 12.into();
    fs::write(path("policy"), renewal.to_string()).unwrap();
    assert_eq!(
        call(&app, &user, "GET", "", Value::Null).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    live.0.lock().unwrap().generation = 12;
    assert_eq!(
        call(&app, &user, "POST", "/apply", apply.clone()).await.0,
        StatusCode::CONFLICT
    );
    live.0
        .lock()
        .unwrap()
        .grants
        .retain(|g| g.principal.subject != "alice");
    assert_eq!(
        call(&app, &user, "GET", "", Value::Null).await.1["profiles"],
        json!([])
    );
    renewal["expires_at"] = (now - 1).into();
    fs::write(path("policy"), renewal.to_string()).unwrap();
    assert_eq!(
        call(&app, &user, "GET", "", Value::Null).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    fs::write(path("policy"), b"unavailable").unwrap();
    assert_eq!(
        call(&app, &user, "POST", "/apply", apply).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let mut invalid = settings;
    invalid["audience"] = "status".into();
    fs::write(path("settings"), invalid.to_string()).unwrap();
    assert!(catalog_router(auth, live, &path("settings")).await.is_err());
    jwks_task.abort();
}

async fn check_writer(
    auth: Auth,
    settings: &std::path::Path,
    user: &str,
    live: &Live,
    apply: Value,
) {
    use opensoft_open_profiler_account_status::store::{Engine, Store};
    let engine = Engine::parse(&std::env::var("OPENPROFILER_TEST_DB_ENGINE").unwrap()).unwrap();
    let url = std::env::var("OPENPROFILER_TEST_DB_URL").unwrap();
    let store = Store::connect(engine, &url, true).await.unwrap();
    store.migrate().await.unwrap();
    let mut current = live.0.lock().unwrap().clone();
    store.publish("red", current.clone()).await.unwrap();
    let app = opensoft_open_profiler_account_status::http::router(store.clone(), auth.clone())
        .merge(catalog_router(auth, store.clone(), settings).await.unwrap());
    assert_eq!(
        call(&app, user, "POST", "/apply", apply.clone()).await.0,
        StatusCode::OK
    );
    current.generation += 1;
    current.grants.retain(|g| g.principal.subject != "alice");
    store.publish("red", current).await.unwrap();
    assert_eq!(
        call(&app, user, "POST", "/apply", apply).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}
