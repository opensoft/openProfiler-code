use super::{client, decode, identifier, CompanyState, Manager, SetupSubmission, StatusCode};
use opensoft_open_profiler_catalog::{setup::RegistrationRequest, subscription};
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ticket {
    company_id: String,
    submission: SetupSubmission,
    state: String,
    reason_code: Option<String>,
    proposal: Option<RegistrationRequest>,
    registered: bool,
    account_ref: Option<String>,
    created_at: i64,
}
impl Ticket {
    fn valid(&self, company: &str) -> bool {
        self.company_id == company
            && self.submission.valid()
            && self.created_at > 0
            && matches!(
                (self.state.as_str(), self.reason_code.as_deref()),
                ("pending" | "approved", None)
                    | (
                        "rejected",
                        Some(
                            "identity_unverified"
                                | "ownership_unverified"
                                | "plan_unverified"
                                | "other",
                        ),
                    )
            )
            && self
                .proposal
                .as_ref()
                .is_none_or(|p| p.valid() && self.state == "approved")
            && (!self.registered || self.proposal.is_some())
            && self
                .account_ref
                .as_ref()
                .is_none_or(|id| self.registered && identifier(id))
    }
}

#[tauri::command]
pub(crate) async fn company_enrollment(
    app: tauri::AppHandle,
    company_id: String,
    session_generation: u64,
    submission: Option<SetupSubmission>,
    proposal: Option<RegistrationRequest>,
) -> Result<Vec<Ticket>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CompanyState>();
        let config = state.config()?.ok_or("Select a company first")?;
        let (generation, token) = state.bearer(&config.company_id)?;
        if config.company_id != company_id || generation != session_generation {
            return Err("Company sign-in changed. Reopen Add account.".into());
        }
        let http = client()?;
        let req = match &submission {
            Some(s) if s.valid() => {
                let url = format!("{}/{}/registration", config.setup_url(), s.request_id);
                match &proposal {
                    Some(p) if p.valid() => http.put(url).json(p),
                    None => http.get(url),
                    _ => return Err("Check the account label and assignments.".into()),
                }
            }
            None if proposal.is_none() => http.get(config.setup_url()),
            _ => return Err("Invalid company registration.".into()),
        };
        let response = req
            .bearer_auth(&token.access)
            .send()
            .map_err(|_| "Company unavailable. Refresh to check the result.")?;
        state.verify_session(generation, &token, response.status())?;
        match response.status() {
            StatusCode::OK => (),
            StatusCode::CONFLICT => {
                return Err("Registration changed. Refresh before continuing.".into())
            }
            StatusCode::NOT_FOUND => {
                return Err("Registration or assignment unavailable. Check company access.".into())
            }
            _ => {
                return Err(
                    "Company enrollment is unavailable. Check your sign-in and service version."
                        .into(),
                )
            }
        }
        let tickets: Vec<Ticket> = if submission.is_some() {
            vec![decode(response)?]
        } else {
            decode(response)?
        };
        state.verify_session(generation, &token, StatusCode::OK)?;
        if tickets.len() > 50
            || tickets.iter().any(|t| {
                !t.valid(&company_id)
                    || submission.as_ref().is_some_and(|s| *s != t.submission)
                    || (proposal.is_some() && t.proposal != proposal)
            })
        {
            return Err("Mismatched enrollment response.".into());
        }
        Ok(tickets)
    })
    .await
    .map_err(|_| "Company enrollment unavailable".to_string())?
}

// Only this window's in-flight verifier can be cancelled. Nothing here can
// address, switch or stop a user's existing Codex or Claude session.
static VERIFICATION: Mutex<Option<(Uuid, Arc<AtomicBool>)>> = Mutex::new(None);

#[tauri::command]
pub(crate) fn cancel_subscription_check(id: Uuid) {
    if let Ok(guard) = VERIFICATION.lock() {
        if let Some((active, flag)) = guard.as_ref() {
            if *active == id {
                flag.store(true, Ordering::Relaxed)
            }
        }
    }
}

#[tauri::command]
pub(crate) async fn verify_subscription(
    app: tauri::AppHandle,
    company_id: String,
    session_generation: u64,
    submission: SetupSubmission,
) -> Result<String, String> {
    if !submission.valid() || submission.account_mode != "subscription" {
        return Err("Invalid subscription".into());
    }
    let check = move || {
        let (generation, _) = app.state::<CompanyState>().snapshot(&company_id)?;
        if generation != session_generation {
            return Err("Company sign-in changed.".to_string());
        }
        Ok(())
    };
    check()?;
    let flag = Arc::new(AtomicBool::new(false));
    {
        let mut guard = VERIFICATION
            .lock()
            .map_err(|_| "Verification unavailable")?;
        if guard.is_some() {
            return Err("A sign-in is already running. Wait for it to finish.".into());
        }
        *guard = Some((submission.request_id, flag.clone()));
    }
    let result = tauri::async_runtime::spawn_blocking(move || {
        subscription::verify(&submission.provider, &submission.declared_identity, &flag)
    })
    .await;
    *VERIFICATION
        .lock()
        .map_err(|_| "Verification unavailable")? = None;
    check()?;
    result
        .map_err(|_| "Subscription verification unavailable")?
        .map(String::from)
        .map_err(String::from)
}
