//! The catalog has a different OAuth audience from status. Everything except
//! authorized display metadata and non-secret outcomes stays in the native process.
use super::{browser_login, client, CompanyState, Config, DiscoveryConfig, Provider};
use opensoft_open_profiler_catalog::{
    Action, HostedReview, HostedSelection, LocalStore, Outcome, Profile,
};
use reqwest::blocking::RequestBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::Read,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::Manager;
use uuid::Uuid;

const STALE: &str = "The profile review changed or expired. Browse the catalog again.";
const OFFLINE: &str = "The company catalog is unavailable. Check your connection and try again.";
const LOCAL: &str = "Check the profile roots and configuration folder, then review again.";
const DENIED: &str = "Catalog access was denied. Check your company and linked GitHub account.";
const MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Browse,
    Preview { ids: Vec<String> },
    Apply,
    Cancel,
}

#[derive(Deserialize)]
pub(crate) struct Request {
    company: String,
    flow: Uuid,
    #[serde(flatten)]
    operation: Operation,
}

pub(super) struct Flow {
    id: Uuid,
    expires: Instant,
    step: Option<Step>,
}
enum Step {
    Inventory {
        token: String,
        revision: String,
        profiles: Vec<Profile>,
    },
    Confirm {
        token: String,
        request_id: String,
        review_ref: String,
        review: Box<HostedReview>,
    },
}
impl Flow {
    fn active(&self, id: Uuid) -> bool {
        self.id == id && Instant::now() < self.expires
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    company: String,
    revision: String,
    profiles: Vec<Profile>,
    next_cursor: Option<String>,
}

#[derive(Serialize)]
struct Row<'a> {
    profile_id: &'a str,
    provider: &'a str,
    display_name: &'a str,
    name: &'a str,
    aliases: &'a [String],
    destination: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<&'static str>,
}

fn row(p: &Profile, action: Option<Action>) -> Row<'_> {
    Row {
        profile_id: &p.profile_id,
        provider: &p.provider,
        display_name: &p.display_name,
        name: &p.name,
        aliases: &p.aliases,
        destination: &p.destination,
        action: action.map(|a| match a {
            Action::Add => "add",
            Action::Update => "update",
            Action::Unchanged => "unchanged",
            Action::Conflict => "conflict",
        }),
    }
}

fn clock() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(i64::MAX, |v| v.as_secs() as i64)
}

fn store(discovery: &DiscoveryConfig) -> Result<LocalStore, String> {
    // Use the same resolved native or WSL locations as profile discovery.
    // A split configuration has no single registry that can safely cover both.
    let root = |provider, file: &str| {
        let entry = discovery
            .providers
            .iter()
            .find(|p| p.provider == provider)
            .ok_or(LOCAL)?;
        let folder = entry.manifest_path.parent().ok_or(LOCAL)?;
        if !entry.manifest_path.ends_with(file)
            || !(folder.ends_with("openbenches") || folder.ends_with("workbenches"))
        {
            return Err(LOCAL);
        }
        Ok((
            folder.parent().ok_or(LOCAL)?.to_path_buf(),
            entry.profiles_home.join("profiles"),
        ))
    };
    let (config, claude) = root(Provider::Claude, "claude-profiles.json")?;
    let (other, codex) = root(Provider::Codex, "openai-profiles.json")?;
    if config != other || claude == codex {
        return Err(LOCAL.into());
    }
    Ok(LocalStore::new(&config, &claude, &codex, "managed"))
}

fn local_store() -> Result<LocalStore, String> {
    if [
        "CLAUDE_PROFILES_MANIFEST",
        "CODEX_PROFILES_MANIFEST",
        "CHATGPT_PROFILES_MANIFEST",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return Err(LOCAL.into());
    }
    store(&DiscoveryConfig::from_env().map_err(|_| LOCAL)?)
}

fn fetch<T: serde::de::DeserializeOwned>(
    request: RequestBuilder,
    token: &str,
) -> Result<T, String> {
    let response = request.bearer_auth(token).send().map_err(|_| OFFLINE)?;
    match response.status().as_u16() {
        200 => (),
        401 | 403 => return Err(DENIED.into()),
        404 | 409 => return Err(STALE.into()),
        _ => return Err(OFFLINE.into()),
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OFFLINE)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(OFFLINE.into());
    }
    serde_json::from_slice(&bytes).map_err(|_| OFFLINE.into())
}

fn url(config: &Config) -> String {
    format!(
        "{}/v1/companies/{}/profiles",
        config.service_origin.trim_end_matches('/'),
        config.company_id
    )
}

fn browse(config: &Config, current: impl Fn() -> bool) -> Result<(Value, Step), String> {
    let id = config.catalog_client_id.as_deref().ok_or(DENIED)?;
    let token = browser_login(config, id, |_| Ok(()), &current)?;
    inventory(config, token.access, &local_store()?, current)
}
fn inventory(
    config: &Config,
    token: String,
    local: &LocalStore,
    current: impl Fn() -> bool,
) -> Result<(Value, Step), String> {
    let http = client()?;
    let mut profiles = Vec::new();
    let mut revision = None;
    let mut cursor: Option<String> = None;
    let mut seen = BTreeSet::new();
    for _ in 0..80 {
        if !current() {
            return Err(STALE.into());
        }
        let mut request = http.get(url(config)).query(&[("limit", 100)]);
        if let Some(after) = &cursor {
            request = request.query(&[("cursor", after)]);
        }
        let page: Page = fetch(request, &token)?;
        if page.company != config.company_id
            || page.revision.len() != 64
            || !page.revision.bytes().all(|v| v.is_ascii_hexdigit())
            || revision.as_ref().is_some_and(|r| *r != page.revision)
            || page.profiles.len() > 100
        {
            return Err(STALE.into());
        }
        revision = Some(page.revision.clone());
        profiles.extend(page.profiles);
        let Some(after) = page.next_cursor else {
            HostedSelection::validate_inventory(&profiles).map_err(|_| STALE)?;
            let unavailable = local
                .has_unavailable(&config.company_id, &profiles)
                .map_err(|_| LOCAL)?;
            let rows: Vec<_> = profiles.iter().map(|p| row(p, None)).collect();
            let view = json!({"stage":"list","profiles":rows,"unavailable_local":unavailable});
            return Ok((
                view,
                Step::Inventory {
                    token,
                    revision: page.revision,
                    profiles,
                },
            ));
        };
        if after.is_empty() || after.len() > 256 || !seen.insert(after.clone()) {
            return Err(STALE.into());
        }
        cursor = Some(after);
    }
    Err(OFFLINE.into())
}

fn selected<'a>(
    config: &Config,
    profiles: &'a [Profile],
    ids: &[String],
) -> Result<Vec<&'a Profile>, String> {
    if !(1..=100).contains(&ids.len()) {
        return Err(STALE.into());
    }
    let wanted: BTreeSet<_> = ids.iter().collect();
    let rows: Vec<_> = profiles
        .iter()
        .filter(|p| wanted.contains(&p.profile_id))
        .collect();
    if rows.len() != ids.len() {
        return Err(STALE.into());
    }
    for item in &rows {
        let provider = match item.provider.as_str() {
            "claude" => Provider::Claude,
            "codex" => Provider::Codex,
            _ => return Err(STALE.into()),
        };
        if !config
            .managed_roots
            .iter()
            .any(|root| root.matches(provider, &item.destination))
            || config
                .profiles
                .iter()
                .any(|b| b.provider == provider && super::same_path(&b.path, &item.destination))
        {
            return Err("This destination needs a separate enrolled managed root. Check your company settings.".into());
        }
    }
    Ok(rows)
}

fn preview(
    config: &Config,
    step: Step,
    ids: Vec<String>,
    local: &LocalStore,
) -> Result<(Value, Step), String> {
    let Step::Inventory {
        token,
        revision,
        profiles,
    } = step
    else {
        return Err(STALE.into());
    };
    let expected = selected(config, &profiles, &ids)?
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let mut response: Value = fetch(
        client()?
            .post(format!("{}/preview", url(config)))
            .json(&json!({"profile_ids":ids,"revision":revision})),
        &token,
    )?;
    let review_ref = response
        .as_object_mut()
        .and_then(|v| v.remove("review_ref"))
        .ok_or(STALE)?;
    let review_ref = review_ref
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .ok_or(STALE)?
        .to_string();
    let selection: HostedSelection = serde_json::from_value(response).map_err(|_| STALE)?;
    if !selection.matches_listing(&config.company_id, &revision, &expected) {
        return Err(STALE.into());
    }
    let request_id = selection.request_id().to_string();
    let review = selection.review(local, clock()).map_err(|_| LOCAL)?;
    let changes: Vec<_> = review
        .changes()
        .iter()
        .map(|c| row(&c.profile, Some(c.action)))
        .collect();
    let view = json!({"stage":"review","changes":changes});
    Ok((
        view,
        Step::Confirm {
            token,
            request_id,
            review_ref,
            review: Box::new(review),
        },
    ))
}

fn apply(state: &CompanyState, config: &Config, id: Uuid, step: Step) -> Result<Value, String> {
    let Step::Confirm {
        token,
        request_id,
        review_ref,
        review,
    } = step
    else {
        return Err(STALE.into());
    };
    let result: HostedSelection = fetch(
        client()?
            .post(format!("{}/apply", url(config)))
            .json(&json!({"request_id":request_id,"review_ref":review_ref})),
        &token,
    )?;
    // Serialize the last check and local commit with sign-out and company selection.
    let _operation = state.activation.lock().map_err(|_| LOCAL)?;
    let mut session = state.session.lock().map_err(|_| STALE)?;
    if !session.catalog.as_ref().is_some_and(|f| f.active(id)) {
        return Err(STALE.into());
    }
    session.catalog = None;
    let report = review.commit(result, clock).map_err(|_| STALE)?;
    let items: Vec<_> = report
        .items
        .into_iter()
        .map(|i| {
            let outcome = match i.outcome {
                Outcome::CredentialPending => "credential_pending",
                Outcome::Conflict => "conflict",
                Outcome::Unchanged => "unchanged",
            };
            json!({"profile_id":i.profile_id,"outcome":outcome})
        })
        .collect();
    Ok(json!({"stage":"result","items":items,"interrupted":report.interrupted.is_some()}))
}

fn run(state: &CompanyState, request: Request) -> Result<Value, String> {
    let Request {
        company,
        flow,
        operation,
    } = request;
    let (config, step) = {
        let mut session = state.session.lock().map_err(|_| STALE)?;
        let config = state
            .configs()?
            .get(session.company)
            .filter(|c| c.company_id == company && c.catalog_client_id.is_some())
            .ok_or(STALE)?;
        match operation {
            Operation::Cancel => {
                if session.catalog.as_ref().is_some_and(|f| f.id == flow) {
                    session.catalog = None;
                }
                return Ok(Value::Null);
            }
            Operation::Browse => {
                session.catalog = Some(Flow {
                    id: flow,
                    expires: Instant::now() + Duration::from_secs(300),
                    step: None,
                });
                (config, None)
            }
            _ => {
                let step = session
                    .catalog
                    .as_mut()
                    .filter(|f| f.active(flow))
                    .and_then(|f| f.step.take())
                    .ok_or(STALE)?;
                (config, Some(step))
            }
        }
    };
    let (view, next) = match (operation, step) {
        (Operation::Browse, None) => browse(config, || {
            state
                .session
                .lock()
                .is_ok_and(|s| s.catalog.as_ref().is_some_and(|f| f.active(flow)))
        })?,
        (Operation::Preview { ids }, Some(step)) => preview(config, step, ids, &local_store()?)?,
        (Operation::Apply, Some(step)) => return apply(state, config, flow, step),
        _ => return Err(STALE.into()),
    };
    let mut session = state.session.lock().map_err(|_| STALE)?;
    let active = session
        .catalog
        .as_mut()
        .filter(|f| f.active(flow))
        .ok_or(STALE)?;
    active.step = Some(next);
    Ok(view)
}

#[tauri::command]
pub(crate) async fn company_profiles(
    app: tauri::AppHandle,
    request: Request,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || run(&app.state::<CompanyState>(), request))
        .await
        .map_err(|_| OFFLINE.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    fn settings() -> Config {
        serde_json::from_value(json!({
            "company_id":"example", "service_origin":"https://company.example.invalid",
            "authorization_endpoint":"https://issuer.example.invalid/authorize",
            "token_endpoint":"https://issuer.example.invalid/token",
            "client_id":"desktop", "catalog_client_id":"catalog",
            "managed_roots":[{"provider":"claude","path":"managed"}]
        }))
        .unwrap()
    }

    fn sample() -> Value {
        json!({"profile_id":"one","provider":"claude","account_ref":"private-account",
            "name":"example","display_name":"Example profile","aliases":["short-name"],
            "expected_identity":"private-identity","binding_ref":"private-binding","destination":"managed/example"})
    }

    #[test]
    fn dedicated_client_and_enrolled_paths_are_required() {
        let mut config = settings();
        assert!(config.validate().is_ok());
        config.catalog_client_id = Some(config.client_id.clone());
        assert!(config.validate().is_err());
        let profiles: Vec<Profile> = serde_json::from_value(json!([sample()])).unwrap();
        let ids = vec!["one".to_string()];
        assert!(selected(&config, &profiles, &ids).is_ok());
        assert!(selected(&config, &profiles, &["other".into()]).is_err());
        assert!(selected(&config, &profiles, &["one".into(), "one".into()]).is_err());
        config.managed_roots.clear();
        assert!(selected(&config, &profiles, &ids).is_err());
    }

    #[test]
    fn desktop_checks_the_scoped_preview_and_applies_only_reauthorized_metadata() {
        let dir = std::env::temp_dir().join(format!("op-catalog-test-{}", Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let local = LocalStore::new(&dir, &dir.join("claude"), &dir.join("codex"), "managed");
        let mut config = settings();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        config.service_origin = format!("http://{}", server.local_addr().unwrap());
        let revision = "a".repeat(64);
        let reply = json!({"company":"example","revision":revision,"profiles":[sample()],
            "request_id":"request-one","expires_at":clock()+250});
        let fixture = thread::spawn(move || {
            for suffix in ["?limit=100", "/preview", "/apply"] {
                let (mut stream, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                assert!(first.contains(&format!("/v1/companies/example/profiles{suffix} ")));
                let mut length = 0;
                let mut authenticated = false;
                for line in reader.by_ref().lines() {
                    let line = line.unwrap().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if line == "authorization: bearer only-test-catalog" {
                        authenticated = true;
                    }
                    if let Some(value) = line.strip_prefix("content-length: ") {
                        length = value.parse().unwrap();
                    }
                }
                assert!(authenticated);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let mut response = reply.clone();
                if suffix == "/preview" {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        json!({"revision":revision,"profile_ids":["one"]})
                    );
                    response["review_ref"] = json!("native-only-reference");
                } else if suffix == "/apply" {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        json!({"request_id":"request-one","review_ref":"native-only-reference"})
                    );
                } else {
                    response = json!({"company":"example","revision":revision,"profiles":[sample()],"next_cursor":null});
                }
                let body = response.to_string();
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let (list, step) = inventory(&config, "only-test-catalog".into(), &local, || true).unwrap();
        let (ui, confirmation) = preview(&config, step, vec!["one".into()], &local).unwrap();
        for v in [&list, &ui] {
            let rendered = v.to_string();
            for s in [
                "private-",
                "only-test-catalog",
                "native-only-reference",
                "request-one",
            ] {
                assert!(!rendered.contains(s));
            }
        }
        let registry = dir.join("openprofiler-managed-v1.json");
        assert!(!registry.exists());
        assert_eq!(ui["changes"][0]["action"], "add");
        let state = CompanyState {
            settings: Ok(vec![]),
            session: Default::default(),
            renewal: Default::default(),
            activation: Default::default(),
        };
        let id = Uuid::new_v4();
        state.session.lock().unwrap().catalog = Some(Flow {
            id,
            expires: Instant::now() + Duration::from_secs(60),
            step: None,
        });
        let result = apply(&state, &config, id, confirmation).unwrap();
        fixture.join().unwrap();
        assert_eq!(result["items"][0]["outcome"], "credential_pending");
        assert!(local.has_unavailable("example", &[]).unwrap());
        assert!(!local.has_unavailable("second", &[]).unwrap());
        assert!(state.session.lock().unwrap().catalog.is_none());
        fs::remove_file(registry).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
