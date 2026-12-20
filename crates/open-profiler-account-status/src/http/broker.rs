//! One explicitly configured company per writer. Every alias shares a canonical
//! journal and grant policy. A changed policy requires a restart and fails closed.
use super::bearer;
use crate::{
    auth::{Auth, AuthError},
    model,
    store::{Fault, Store},
};
use axum::{
    body::Bytes,
    extract::{rejection::BytesRejection, DefaultBodyLimit, Path, RawQuery, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use opensoft_open_profiler_vault::{
    self as vault, http::Gateway, Action, Admission, Attempt, Authority, Binding, Broker, Decision,
    Error, Journal, Permission, Principal, Publisher, Scope, Target, VersionedVault,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    actor: model::Principal,
    permissions: Vec<Permission>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    company: String,
    binding: String,
    aliases: Vec<String>,
    account: vault::Account,
    audience: String,
    mode: vault::Mode,
    operations: Vec<vault::OperationKind>,
    tenant: Uuid,
    client: Uuid,
    vault: String,
    target: Target,
    sources: BTreeMap<String, Target>,
    gateway_url: String,
    #[serde(default = "default_gateway_timeout")]
    gateway_timeout_seconds: u64,
    /// When configured, trust only this private CA for gateway requests.
    #[serde(default, deserialize_with = "private_ca")]
    gateway_ca_pem: Option<String>,
    expires_at: i64,
    grants: Vec<Grant>,
}
struct Policy {
    store: Store,
    journal: Journal,
    settings: Settings,
    seed: Binding,
    path: PathBuf,
    digest: [u8; 32],
}
impl Policy {
    async fn check(
        &self,
        user: &Principal,
        company: &str,
        id: &str,
    ) -> Result<Vec<Permission>, Error> {
        let s = &self.settings;
        if s.company != company
            || id != s.binding
            || user.audience != s.audience
            || model::now() >= s.expires_at
        {
            return Err(Error::Denied);
        }
        let current = tokio::fs::read(&self.path)
            .await
            .map_err(|_| Error::Unavailable)?;
        if <[u8; 32]>::from(Sha256::digest(current)) != self.digest {
            return Err(Error::Unavailable);
        }
        self.store.writer().await.map_err(|_| Error::Unavailable)?;
        s.grants
            .iter()
            .find(|g| g.actor.subject == user.subject && g.actor.client_id == user.client_id)
            .map(|g| g.permissions.clone())
            .ok_or(Error::Denied)
    }
    fn canonical<'a>(&'a self, id: &'a str) -> &'a str {
        if self.settings.aliases.iter().any(|a| a == id) {
            &self.settings.binding
        } else {
            id
        }
    }
}
struct RequestAuthority<'a> {
    policy: &'a Policy,
    auth: &'a Auth,
    headers: &'a HeaderMap,
}
impl Authority for RequestAuthority<'_> {
    async fn resolve(
        &self,
        caller: &Principal,
        company: &str,
        id: &str,
    ) -> Result<Option<Scope>, Error> {
        // Revalidate the original token on every admission, including after a vault wait.
        let fresh = authenticate(self.auth, self.headers, &self.policy.settings.audience).await?;
        if &fresh != caller {
            return Err(Error::Denied);
        }
        let permissions = self.policy.check(caller, company, id).await?;
        if !permissions.contains(&Permission::Use) {
            return Err(Error::Denied);
        }
        let (binding, _) = self.policy.journal.current(&self.policy.seed).await?;
        Ok(Some(Scope {
            principal: caller.clone(),
            binding,
            permissions,
        }))
    }
    async fn admit(&self, operation: &Admission) -> Result<Decision, Error> {
        let who = model::Principal {
            subject: operation.principal.subject.clone(),
            client_id: operation.principal.client_id.clone(),
        };
        let account = self
            .policy
            .store
            .account(
                &operation.company,
                &operation.account.provider,
                &operation.account.account_ref,
                &who,
                true,
            )
            .await
            .map_err(|e| match e {
                Fault::Unavailable => Error::Unavailable,
                _ => Error::Denied,
            })?;
        if account.status != "active" {
            return Err(Error::Denied);
        }
        let reply = serde_json::from_value(json!({
            "account":account,
            "operation_id":operation.operation_id,
            "operation_kind":operation.operation_kind,
            "decision":"allow"
        }))
        .map_err(|_| Error::Unavailable)?;
        Decision::from_status(operation.principal.clone(), reply)
    }
}

struct Service<V, G> {
    auth: Auth,
    policy: Policy,
    vault: V,
    gateway: G,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    operation_id: Uuid,
}
enum Command {
    Use(vault::UseRequest),
    Publish(vault::PublishRequest),
    Reconcile(Operation),
    View(Operation),
    Audit(Operation),
}
fn parse(route: &str, bytes: &[u8]) -> Result<Command, Error> {
    match route {
        "use" => serde_json::from_slice(bytes).map(Command::Use),
        "publish" => serde_json::from_slice(bytes).map(Command::Publish),
        "reconcile" => serde_json::from_slice(bytes).map(Command::Reconcile),
        "view" => serde_json::from_slice(bytes).map(Command::View),
        "audit" => serde_json::from_slice(bytes).map(Command::Audit),
        _ => return Err(Error::Invalid),
    }
    .map_err(|_| Error::Invalid)
}
impl Command {
    fn context(&self) -> (Action, Uuid, Permission) {
        match self {
            Self::Use(r) => (Action::Use, r.operation_id, Permission::Use),
            Self::Publish(r) => (Action::Publish, r.operation_id, Permission::Publish),
            Self::Reconcile(r) => (Action::Reconcile, r.operation_id, Permission::Maintain),
            Self::View(r) => (Action::View, r.operation_id, Permission::View),
            Self::Audit(r) => (Action::Audit, r.operation_id, Permission::Maintain),
        }
    }
}
async fn authenticate(auth: &Auth, headers: &HeaderMap, aud: &str) -> Result<Principal, Error> {
    let token = bearer(headers).map_err(|_| Error::Reauthenticate)?;
    let p = auth
        .authenticate_for(token, Some(aud))
        .await
        .map_err(|e| match e {
            AuthError::Invalid => Error::Reauthenticate,
            AuthError::Unavailable => Error::Unavailable,
        })?;
    Ok(Principal {
        issuer: auth.issuer().into(),
        audience: aud.to_owned(),
        subject: p.subject,
        client_id: p.client_id,
    })
}
impl<V: Publisher + VersionedVault, G: Gateway> Service<V, G> {
    async fn handle(
        &self,
        actor: &Principal,
        headers: &HeaderMap,
        company: &str,
        id: &str,
        cmd: Command,
    ) -> Result<(Value, Option<String>), Error> {
        let p = &self.policy;
        let s = &p.settings;
        let (_, operation, right) = cmd.context();
        if operation.is_nil() {
            return Err(Error::Invalid);
        }
        if !p.check(actor, company, id).await?.contains(&right) {
            return Err(Error::Denied);
        }
        let journal = &p.journal;
        let committed = match cmd {
            Command::Use(request) => {
                if !s.operations.contains(&request.operation_kind) {
                    return Err(Error::Denied);
                }
                let authority = RequestAuthority {
                    policy: p,
                    auth: &self.auth,
                    headers,
                };
                let broker = Broker::new(authority, company, self.auth.issuer(), &s.audience)?;
                let v = broker
                    .execute(actor, id, request, journal, &self.vault, &self.gateway)
                    .await?;
                return Ok((json!({"outcome":"executed"}), Some(v)));
            }
            Command::Publish(r) => {
                let source = s
                    .sources
                    .get(&r.source_ref)
                    .ok_or(Error::Denied)?
                    .bind(company, id, &s.account, &s.vault)?;
                journal
                    .publish(&self.vault, actor, &p.seed, &source, &r)
                    .await?
            }
            Command::Reconcile(_) => journal.reconcile(&self.vault, &p.seed, operation).await?,
            Command::Audit(_) => {
                return Ok((json!({"events":journal.audit(company,id).await?}), None))
            }
            Command::View(_) => {
                let (b, generation) = journal.current(&p.seed).await?;
                return Ok((
                    json!({"generation":generation}),
                    Some(b.version().to_owned()),
                ));
            }
        };
        Ok((
            json!({"generation":committed.generation,"outcome":"committed"}),
            Some(committed.version),
        ))
    }
    async fn request(
        &self,
        company: &str,
        path: &str,
        headers: &HeaderMap,
        cmd: Result<Command, Error>,
    ) -> Result<(Value, String), (Error, String)> {
        let id = self.policy.canonical(path);
        let actor = authenticate(&self.auth, headers, &self.policy.settings.audience).await;
        let (action, op) = cmd
            .as_ref()
            .map(|c| {
                let (a, o, _) = c.context();
                (a, o)
            })
            .unwrap_or((Action::Invalid, Uuid::new_v4()));
        let attempt = Attempt::new(actor.as_ref().ok(), company, id, op, action);
        let journal = &self.policy.journal;
        let start = journal
            .start(&attempt)
            .await
            .map_err(|e| (e, Uuid::new_v4().to_string()))?;
        let result = async { self.handle(&actor?, headers, company, id, cmd?).await }.await;
        let reference = journal
            .record(
                &attempt,
                result.as_ref().err().copied(),
                result.as_ref().ok().and_then(|(_, v)| v.as_deref()),
            )
            .await
            .map_err(|e| (e, start))?;
        match result {
            Ok((mut body, _)) => {
                body["correlation_ref"] = json!(reference);
                Ok((body, reference))
            }
            Err(e) => Err((e, reference)),
        }
    }
}
async fn dispatch<V: Publisher + VersionedVault + Send + 'static, G: Gateway + Send + 'static>(
    State(service): State<Arc<Service<V, G>>>,
    Path((company, id, route)): Path<(String, String, String)>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let command = match body {
        Ok(bytes)
            if query.is_none()
                && headers
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.split(';').next() == Some("application/json")) =>
        {
            parse(&route, &bytes)
        }
        _ => Err(Error::Invalid),
    };
    let (status, body) = match service.request(&company, &id, &headers, command).await {
        Ok((value, _)) => (StatusCode::OK, value),
        Err((error, reference)) => {
            let status = match error {
                Error::Reauthenticate => StatusCode::UNAUTHORIZED,
                Error::Invalid => StatusCode::BAD_REQUEST,
                Error::Denied => StatusCode::FORBIDDEN,
                Error::Conflict => StatusCode::CONFLICT,
                Error::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                Error::Identity | Error::Provider => StatusCode::BAD_GATEWAY,
            };
            (
                status,
                json!({"code":error.code(),"correlation_ref":reference}),
            )
        }
    };
    (status, [("cache-control", "no-store")], Json(body)).into_response()
}

/// Inject server-owned adapters, including isolated fixtures, without a client-selected URL.
pub async fn configured<
    V: Publisher + VersionedVault + Send + 'static,
    G: Gateway + Send + 'static,
>(
    store: Store,
    auth: Auth,
    path: PathBuf,
    vault: V,
    gateway: G,
) -> Result<Router, Error> {
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| Error::Unavailable)?;
    install(store, auth, path, &bytes, vault, gateway).await
}
async fn install<V: Publisher + VersionedVault + Send + 'static, G: Gateway + Send + 'static>(
    store: Store,
    auth: Auth,
    path: PathBuf,
    bytes: &[u8],
    vault: V,
    gateway: G,
) -> Result<Router, Error> {
    let s: Settings = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    let vault::Mode::GatewayApiKey = s.mode;
    let mut ids = BTreeSet::from([&s.binding]);
    let mut actors = BTreeSet::new();
    if !path.is_absolute()
        || s.expires_at <= model::now()
        || s.tenant.is_nil()
        || s.client.is_nil()
        || s.audience == auth.audience()
        || !model::key(&s.audience)
        || s.aliases
            .iter()
            .any(|id| !model::key(id) || !ids.insert(id))
        || s.grants
            .iter()
            .any(|g| !g.actor.valid() || !actors.insert((&g.actor.subject, &g.actor.client_id)))
        || s.operations.is_empty()
        || s.operations
            .iter()
            .any(|kind| !matches!(kind, vault::OperationKind::Turn | vault::OperationKind::Job))
    {
        return Err(Error::Invalid);
    }
    let seed = s
        .target
        .bind(&s.company, &s.binding, &s.account, &s.vault)?;
    for (name, source) in &s.sources {
        if !model::key(name)
            || source
                .secret_name
                .eq_ignore_ascii_case(&s.target.secret_name)
        {
            return Err(Error::Invalid);
        }
        source.bind(&s.company, &s.binding, &s.account, &s.vault)?;
    }
    store.writer().await.map_err(|_| Error::Unavailable)?;
    let journal = Journal::migrate(store.pool.clone()).await?;
    journal.provision(&seed).await?;
    let policy = Policy {
        store,
        journal,
        settings: s,
        seed,
        path,
        digest: Sha256::digest(bytes).into(),
    };
    let state = Arc::new(Service {
        auth,
        policy,
        vault,
        gateway,
    });
    Ok(Router::new()
        .route(
            "/v1/companies/{company}/bindings/{binding}/{action}",
            post(dispatch::<V, G>),
        )
        .layer(DefaultBodyLimit::max(8192))
        .with_state(state))
}

struct HttpsGateway {
    client: reqwest::Client,
    endpoint: reqwest::Url,
}
impl Gateway for HttpsGateway {
    async fn execute(&self, b: &Binding, o: &Admission, key: &str) -> Result<(), Error> {
        let response=self.client.post(self.endpoint.clone()).bearer_auth(key)
 .json(&json!({"operation_id":o.operation_id,"operation_kind":o.operation_kind,"provider":b.account().provider,
 "account_ref":b.account().account_ref,"company":b.company(),"binding":b.id()}))
 .send().await.map_err(|_|Error::Provider)?;
        // A successful gateway must confirm the exact operation and authenticated account.
        if response.status() != reqwest::StatusCode::NO_CONTENT {
            return Err(Error::Provider);
        }
        let headers = response.headers();
        if headers
            .get("x-openprofiler-operation")
            .and_then(|h| h.to_str().ok())
            != Some(o.operation_id.to_string().as_str())
            || headers
                .get("x-openprofiler-account")
                .and_then(|h| h.to_str().ok())
                != Some(b.account().account_ref.as_str())
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
}
// A missing field retains public roots. An explicit null must not restore them.
fn private_ca<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

fn default_gateway_timeout() -> u64 {
    8
}

fn gateway_client(private_ca: Option<&str>, seconds: u64) -> Result<reqwest::Client, Error> {
    // Keep the HTTP ceiling inside the broker's 30-second operation deadline.
    if !(1..=25).contains(&seconds) {
        return Err(Error::Invalid);
    }
    let mut builder = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(std::time::Duration::from_secs(seconds));
    if let Some(pem) = private_ca {
        let pem = pem.trim();
        if pem.len() > 16 * 1024
            || !pem.starts_with("-----BEGIN CERTIFICATE-----")
            || !pem.ends_with("-----END CERTIFICATE-----")
            || pem.matches("-----BEGIN ").count() != 1
            || pem.matches("-----END ").count() != 1
        {
            return Err(Error::Invalid);
        }
        let mut certificates =
            reqwest::Certificate::from_pem_bundle(pem.as_bytes()).map_err(|_| Error::Invalid)?;
        let ca = certificates.pop().ok_or(Error::Invalid)?;
        builder = builder
            .tls_built_in_root_certs(false)
            .add_root_certificate(ca);
    }
    builder.build().map_err(|_| Error::Invalid)
}

pub async fn router(store: Store, auth: Auth, path: PathBuf) -> Result<Router, Error> {
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| Error::Unavailable)?;
    let s: Settings = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    let vault = vault::AzureVault::workload(&s.company, &s.vault, &s.vault, s.tenant, s.client)?;
    let endpoint = crate::auth::endpoint(&s.gateway_url, false).map_err(|_| Error::Invalid)?;
    if endpoint.query().is_some() || endpoint.path() == "/" {
        return Err(Error::Invalid);
    }
    let client = gateway_client(s.gateway_ca_pem.as_deref(), s.gateway_timeout_seconds)?;
    install(
        store,
        auth,
        path,
        &bytes,
        vault,
        HttpsGateway { client, endpoint },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_budget_stays_inside_operation_deadline() {
        assert_eq!(default_gateway_timeout(), 8);
        for seconds in [0, 26, u64::MAX] {
            assert!(matches!(gateway_client(None, seconds), Err(Error::Invalid)));
        }
        for seconds in [1, 8, 25] {
            assert!(gateway_client(None, seconds).is_ok());
        }
    }

    #[test]
    fn private_gateway_trust_fails_closed() {
        assert!(gateway_client(None, default_gateway_timeout()).is_ok());
        let invalid = "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----";
        for pem in ["", "garbage", invalid, &format!("{invalid}\n{invalid}")] {
            assert!(matches!(gateway_client(Some(pem), 8), Err(Error::Invalid)));
        }
        let null = serde_json::Value::Null;
        assert!(private_ca(null).is_err());
    }
}
