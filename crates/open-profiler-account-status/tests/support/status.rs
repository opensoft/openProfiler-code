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
    http, model,
    store::{Engine, Store},
};
use rsa::{
    pkcs8::{EncodePrivateKey, LineEnding},
    traits::PublicKeyParts,
    RsaPrivateKey,
};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

struct Tokens {
    key: EncodingKey,
    issuer: String,
}
impl Tokens {
    fn create(&self, subject: &str, audience: &str, expires: i64) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("fixture".into());
        encode(
            &header,
            &json!({"iss":self.issuer, "aud":audience, "azp":"fixture-client",
            "sub":subject, "exp":expires}),
            &self.key,
        )
        .unwrap()
    }
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("Authorization", format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["Cache-Control"], "no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 256 * 1024).await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

fn principal(subject: &str) -> Value {
    json!({"subject":subject,"client_id":"fixture-client"})
}

fn projection(generation: i64, assigned: bool) -> Value {
    let account = |key| json!({"provider":"claude","account_ref":key});
    let workload = |factory| json!({"environment":"qa","factory_instance":factory,"role":"runner","host":null,"persona":null});
    let grant = |subject, name, use_account, manage, scope| {
        json!({
            "principal":principal(subject), "account":account(name),
            "use_account":use_account, "manage":manage, "workload":scope
        })
    };
    let mut grants = vec![
        grant("operator", "A", true, true, Value::Null),
        grant("operator", "a", true, true, Value::Null),
        grant("desktop2", "A", true, false, Value::Null),
        grant("mixed", "A", false, true, Value::Null),
        grant("mixed", "a", true, false, Value::Null),
        grant("factory2", "a", true, false, workload("ledger")),
    ];
    if assigned {
        grants.push(grant("hermes", "A", true, false, workload("hermes")));
        grants.push(grant("factory1", "A", true, false, workload("medx")));
    }
    json!({"generation":generation,"expires_at":model::now()+3600,
        "accounts":[{"account":account("A"),"display_name":"Company account A"},
                   {"account":account("a"),"display_name":"A distinct account"}],
        "members":(["operator","desktop2","hermes","factory1","factory2","empty","mixed","requester","reviewer"].map(principal)),
        "grants":grants})
}

async fn status_fixture(engine:Engine,db_url:&str,company:&str,https:bool)->(Store,Auth,Tokens,tokio::task::JoinHandle<()>) {
    let store = Store::connect(engine, db_url, true).await.unwrap();
    store.migrate().await.unwrap();
    store.migrate().await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local=format!("http://{}", listener.local_addr().unwrap());
    let issuer=if https {local.replacen("http:", "https:", 1)} else {local.clone()};
    let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let jwks = json!({"keys":[{"kty":"RSA","alg":"RS256","use":"sig","kid":"fixture",
        "n":URL_SAFE_NO_PAD.encode(private.n().to_bytes_be()),
        "e":URL_SAFE_NO_PAD.encode(private.e().to_bytes_be())}]});
    let pkcs8 = private.to_pkcs8_pem(LineEnding::LF).unwrap();
    let tokens = Tokens {
        issuer: issuer.clone(),
        key: EncodingKey::from_rsa_pem(pkcs8.as_bytes()).unwrap(),
    };
    let jwks_server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route("/jwks", get(move || async move { Json(jwks) })),
        )
        .await
        .unwrap();
    });
    let auth = Auth::connect(
        serde_json::from_value::<IdentityConfig>(json!({
            "issuer":issuer, "audience":"openprofiler", "jwks_url":format!("{local}/jwks"),
            "publishers":{(company):[principal("publisher")]},
            "setup_reviewers":{(company):[principal("reviewer")]},
            "access_reviewers":{(company):[principal("operator"),principal("mixed")]}
        }))
        .unwrap(),
        true,
    )
    .await
    .unwrap();
    (store,auth,tokens,jwks_server)
}
