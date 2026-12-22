//! The webview can only use the selected company's authenticated access endpoint.
use super::{client, decode, CompanyState, Manager, StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AccountKey {
    provider: String,
    account_ref: String,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Level {
    Read,
    Use,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Purpose {
    Planning,
    Job,
    Turn,
    Validation,
}
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Request {
        level: Level,
        purpose: Purpose,
        hours: u16,
    },
    Review {
        request_id: Uuid,
        approve: bool,
    },
    EndTemporary {},
    Revoke {},
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Action {
    operation_id: Uuid,
    revision: String,
    account: AccountKey,
    target: String,
    change: Change,
}
#[derive(Deserialize, Serialize)]
struct Scope {
    environment: String,
    factory_instance: String,
    role: String,
    host: Option<String>,
    persona: Option<String>,
}
#[derive(Deserialize, Serialize)]
struct Column {
    id: String,
    label: String,
    workload: Option<Scope>,
}
#[derive(Deserialize, Serialize)]
struct Pending {
    id: Uuid,
    requested_by: String,
    level: Level,
    purpose: Purpose,
    hours: u16,
    at: i64,
}
#[derive(Deserialize, Serialize)]
struct Temporary {
    restores: Option<Level>,
}
#[derive(Deserialize, Serialize)]
struct Cell {
    account: AccountKey,
    target: String,
    level: Option<Level>,
    manage: bool,
    until: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temporary: Option<Temporary>,
    pending: Option<Pending>,
    can_review: bool,
}
#[derive(Deserialize, Serialize)]
struct Event {
    actor: String,
    action: Action,
    at: i64,
}
#[derive(Deserialize, Serialize)]
pub(crate) struct Matrix {
    company_id: String,
    revision: String,
    actor: String,
    columns: Vec<Column>,
    cells: Vec<Cell>,
    managed: Vec<AccountKey>,
    history: Vec<Event>,
}
fn scoped(
    state: &CompanyState,
    company: &str,
    generation: u64,
    action: Option<Action>,
) -> Result<Matrix, String> {
    let config = state.config()?.ok_or("Select a company first")?;
    let (current, token) = state.bearer(&config.company_id)?;
    if config.company_id != company || generation != current {
        return Err("Company sign-in changed. Refresh access.".into());
    }
    let url = format!(
        "{}/v1/companies/{}/access",
        config.service_origin.trim_end_matches('/'),
        config.company_id
    );
    let http = client()?;
    let req = match action {
        Some(cmd) => http.post(url).json(&cmd),
        None => http.get(url),
    };
    let response = req
        .header("OpenProfiler-Access-History", "2")
        .bearer_auth(&token.access)
        .send()
        .map_err(|_| "Access unavailable. Refresh to check the current decision.")?;
    state.verify_session(current, &token, response.status())?;
    match response.status() {
        StatusCode::OK => (),
        StatusCode::CONFLICT => {
            return Err("Access changed. Refresh and review the current permissions.".into())
        }
        StatusCode::FORBIDDEN => return Err("You do not have permission for this action.".into()),
        _ => return Err("Company access is unavailable. Refresh and try again.".into()),
    }
    let result: Matrix = decode(response)?;
    state.verify_session(current, &token, StatusCode::OK)?;
    if result.company_id != company
        || result.actor.len() != 64
        || result.revision.is_empty()
        || !result
            .columns
            .iter()
            .any(|column| column.id == result.actor)
    {
        return Err("The response did not match this company session.".into());
    }
    Ok(result)
}
#[tauri::command]
pub(crate) async fn company_access(
    app: tauri::AppHandle,
    company_id: String,
    session_generation: u64,
    action: Option<Action>,
) -> Result<Matrix, String> {
    tauri::async_runtime::spawn_blocking(move || {
        scoped(
            &app.state::<CompanyState>(),
            &company_id,
            session_generation,
            action,
        )
    })
    .await
    .map_err(|_| "Company access unavailable".to_string())?
}
