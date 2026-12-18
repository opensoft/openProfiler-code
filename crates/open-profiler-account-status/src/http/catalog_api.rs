//! Opt-in reader for private, publisher-mounted catalog snapshots. Request
//! data never selects a file, an identity link, a repository or a broker.
use super::{bearer, Page};
use crate::{
    auth::{Auth, AuthError},
    model::{self, Principal, Projection},
    store::{self, Fault, Store},
};
use axum::{
    extract::{
        rejection::{JsonRejection, QueryRejection},
        DefaultBodyLimit, Path, Query, RawQuery, State,
    },
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use opensoft_open_profiler_catalog::{
    self as catalog,
    http::{Apply, Preview, Scope},
    Catalog, Grants, Source,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::{Path as FilePath, PathBuf},
    sync::Arc,
};

pub trait CatalogAuthority: Clone + Send + Sync + 'static {
    fn projection(
        &self,
        company: &str,
        user: &Principal,
    ) -> impl Future<Output = Result<Projection, Fault>> + Send;
}
impl CatalogAuthority for Store {
    async fn projection(&self, company: &str, user: &Principal) -> Result<Projection, Fault> {
        self.catalog_projection(company, user).await
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    audience: String,
    key_file: PathBuf,
    companies: Vec<Company>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Company {
    company: String,
    repository: String,
    broker_ref: String,
    required_team: Option<u64>,
    catalog_file: PathBuf,
    policy_file: PathBuf,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    issuer: String,
    company: String,
    repository: String,
    catalog_sha256: String,
    generation: u64,
    expires_at: i64,
    links: Vec<Link>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    subject: String,
    client_id: String,
    github_id: u64,
    teams: BTreeSet<u64>,
    profile_ids: BTreeSet<String>,
}

struct Service<A> {
    auth: Auth,
    authority: A,
    audience: String,
    key: [u8; 32],
    companies: BTreeMap<String, Company>,
}

#[derive(Debug)]
enum Failure {
    Authentication,
    Denied,
    Unavailable,
    Invalid,
    Missing,
    Stale,
}
impl From<catalog::Error> for Failure {
    fn from(v: catalog::Error) -> Self {
        match v {
            catalog::Error::Forbidden => Self::Denied,
            catalog::Error::NotFound => Self::Missing,
            catalog::Error::ReviewChanged => Self::Stale,
            catalog::Error::InvalidPage => Self::Invalid,
            _ => Self::Unavailable,
        }
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Authentication => (StatusCode::UNAUTHORIZED, "authentication_required"),
            Self::Denied => (StatusCode::FORBIDDEN, "scope_forbidden"),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "authority_unavailable"),
            Self::Invalid => (StatusCode::BAD_REQUEST, "invalid_request"),
            Self::Missing => (StatusCode::NOT_FOUND, "profile_not_found"),
            Self::Stale => (StatusCode::CONFLICT, "review_required"),
        };
        (
            status,
            Json(json!({"code":code,"correlation_ref":store::correlation()})),
        )
            .into_response()
    }
}

async fn read(path: &FilePath, max: u64) -> Result<Vec<u8>, Failure> {
    use tokio::io::AsyncReadExt;
    if !path.is_absolute() {
        return Err(Failure::Unavailable);
    }
    let mut bytes = Vec::new();
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| Failure::Unavailable)?;
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| Failure::Unavailable)?;
    if bytes.len() as u64 > max {
        return Err(Failure::Unavailable);
    }
    Ok(bytes)
}

impl Company {
    fn source(&self, auth: &Auth) -> Source {
        Source {
            company: self.company.clone(),
            repository: self.repository.clone(),
            broker_ref: self.broker_ref.clone(),
            issuer: auth.issuer().into(),
            required_team: self.required_team,
        }
    }

    async fn load(
        &self,
        auth: &Auth,
        user: &Principal,
        key: [u8; 32],
    ) -> Result<(Catalog, Grants), Failure> {
        let policy: Policy =
            serde_json::from_slice(&read(&self.policy_file, 4 * 1024 * 1024).await?)
                .map_err(|_| Failure::Unavailable)?;
        if policy.issuer != auth.issuer()
            || policy.company != self.company
            || policy.repository != self.repository
            || policy.generation == 0
            || policy.expires_at <= model::now()
            || policy.expires_at > model::now() + 86400
            || policy.links.len() > 8000
        {
            return Err(Failure::Unavailable);
        }
        let mut links = policy
            .links
            .into_iter()
            .filter(|l| l.subject == user.subject && l.client_id == user.client_id);
        let link = links.next().ok_or(Failure::Denied)?;
        if links.next().is_some()
            || link.github_id == 0
            || self
                .required_team
                .is_some_and(|team| !link.teams.contains(&team))
        {
            return Err(Failure::Denied);
        }
        let principal = catalog::Principal {
            issuer: policy.issuer,
            subject: link.subject,
            client_id: link.client_id,
            github_id: link.github_id,
        };
        let bytes = read(&self.catalog_file, 4 * 1024 * 1024).await?;
        let digest = Sha256::digest(&bytes);
        if policy.catalog_sha256 != format!("{digest:x}") {
            return Err(Failure::Unavailable);
        }
        let catalog = Catalog::read(self.source(auth), key, |_| Ok(bytes))?;
        let grants = Grants {
            company: self.company.clone(),
            principal,
            catalog_digest: digest.into(),
            generation: policy.generation,
            expires_at: policy.expires_at,
            teams: link.teams,
            profile_ids: link.profile_ids,
        };
        Ok((catalog, grants))
    }
}
impl<A: CatalogAuthority> Service<A> {
    async fn scope(&self, headers: &HeaderMap, company: &str) -> Result<Scope, Failure> {
        let token = bearer(headers).map_err(|_| Failure::Authentication)?;
        let user = self
            .auth
            .authenticate_for(token, Some(&self.audience))
            .await
            .map_err(|e| match e {
                AuthError::Invalid => Failure::Authentication,
                AuthError::Unavailable => Failure::Unavailable,
            })?;
        let source = self.companies.get(company).ok_or(Failure::Denied)?;
        if self.auth.may_publish(company, &user) {
            return Err(Failure::Denied);
        }
        let (catalog, mut grants) = source.load(&self.auth, &user, self.key).await?;
        let scope = self
            .authority
            .projection(company, &user)
            .await
            .map_err(|e| match e {
                Fault::Scope | Fault::Action => Failure::Denied,
                _ => Failure::Unavailable,
            })?;
        let now = model::now();
        if !scope.valid(now) || scope.generation as u64 != grants.generation {
            return Err(Failure::Unavailable);
        }
        if !scope.members.contains(&user) {
            return Err(Failure::Denied);
        }
        let mut accounts = BTreeSet::new();
        for g in scope.grants.iter().filter(|g| g.principal == user) {
            if g.workload.is_some() {
                return Err(Failure::Denied);
            }
            accounts.insert((g.account.provider.as_str(), g.account.account_ref.as_str()));
        }
        grants.expires_at = grants.expires_at.min(scope.expires_at);
        let who = grants.principal.clone();
        Ok(Scope::new(catalog, &who, grants, now, |p, a| {
            accounts.contains(&(p, a))
        })?)
    }
}

/// Mount separately so existing deployments have no catalog endpoints until
/// the administrator explicitly provides company sources and a user audience.
pub async fn catalog_router<A: CatalogAuthority>(
    auth: Auth,
    authority: A,
    path: &FilePath,
) -> Result<Router, &'static str> {
    const INVALID: &str = "invalid catalog configuration";
    let cfg: Settings =
        serde_json::from_slice(&read(path, 1024 * 1024).await.map_err(|_| INVALID)?)
            .map_err(|_| INVALID)?;
    if cfg.audience.trim().is_empty() || cfg.audience == auth.audience() || cfg.companies.is_empty()
    {
        return Err(INVALID);
    }
    let key: [u8; 32] = read(&cfg.key_file, 32)
        .await
        .map_err(|_| INVALID)?
        .try_into()
        .map_err(|_| INVALID)?;
    if key == [0; 32] {
        return Err(INVALID);
    }
    let mut companies = BTreeMap::new();
    for entry in cfg.companies {
        if !entry.source(&auth).valid()
            || !entry.catalog_file.is_absolute()
            || !entry.policy_file.is_absolute()
            || companies.insert(entry.company.clone(), entry).is_some()
        {
            return Err(INVALID);
        }
    }
    let service = Arc::new(Service {
        auth,
        authority,
        audience: cfg.audience,
        key,
        companies,
    });
    Ok(Router::new()
        .route("/v1/companies/{company}/profiles", get(list::<A>))
        .route(
            "/v1/companies/{company}/profiles/preview",
            post(preview::<A>),
        )
        .route("/v1/companies/{company}/profiles/apply", post(apply::<A>))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(axum::middleware::map_response(
            |mut response: Response| async move {
                response
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                response
            },
        ))
        .with_state(service))
}

async fn list<A: CatalogAuthority>(
    State(app): State<Arc<Service<A>>>,
    headers: HeaderMap,
    Path(company): Path<String>,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<Value>, Failure> {
    let scope = app.scope(&headers, &company).await?;
    let Query(page) = page.map_err(|_| Failure::Invalid)?;
    let out = scope.list(catalog::Query {
        provider: page.provider.as_deref(),
        after: page.cursor.as_deref(),
        limit: page.limit.unwrap_or(50),
    })?;
    Ok(Json(json!(out)))
}
async fn preview<A: CatalogAuthority>(
    State(app): State<Arc<Service<A>>>,
    headers: HeaderMap,
    Path(company): Path<String>,
    RawQuery(query): RawQuery,
    body: Result<Json<Preview>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    let scope = app.scope(&headers, &company).await?;
    if query.is_some() {
        return Err(Failure::Invalid);
    }
    let Json(input) = body.map_err(|_| Failure::Invalid)?;
    Ok(Json(json!(
        scope.preview(input, uuid::Uuid::new_v4().to_string())?
    )))
}
async fn apply<A: CatalogAuthority>(
    State(app): State<Arc<Service<A>>>,
    headers: HeaderMap,
    Path(company): Path<String>,
    RawQuery(query): RawQuery,
    body: Result<Json<Apply>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    let scope = app.scope(&headers, &company).await?;
    if query.is_some() {
        return Err(Failure::Invalid);
    }
    let Json(input) = body.map_err(|_| Failure::Invalid)?;
    Ok(Json(json!(scope.apply(input)?)))
}
