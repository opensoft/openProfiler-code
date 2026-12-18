//! Line protocol for the openBenches client. No token or credential input.
use opensoft_open_profiler_catalog::{Action, HostedSelection, LocalStore, Outcome};
use serde_json::json;
use std::{
    env,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

fn read(input: &mut impl BufRead) -> Result<Option<HostedSelection>, ()> {
    let mut payload = vec![];
    let n = input
        .take(2_097_153)
        .read_until(b'\n', &mut payload)
        .map_err(|_| ())?;
    if n == 0 {
        return Ok(None);
    }
    if n > 2_097_152 || payload.last() != Some(&b'\n') {
        return Err(());
    }
    serde_json::from_slice(&payload).map(Some).map_err(|_| ())
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(i64::MAX, |d| d.as_secs() as i64)
}
fn store() -> Result<LocalStore, ()> {
    let home = PathBuf::from(env::var_os("HOME").ok_or(())?);
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let claude = env::var_os("CLAUDE_PROFILES_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude-profiles"));
    let codex = env::var_os("CODEX_PROFILES_HOME")
        .or_else(|| env::var_os("CHATGPT_PROFILES_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".chatgpt-profiles"));
    if [
        "CLAUDE_PROFILES_MANIFEST",
        "CODEX_PROFILES_MANIFEST",
        "CHATGPT_PROFILES_MANIFEST",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some())
    {
        return Err(());
    }
    Ok(LocalStore::new(
        &config,
        &claude.join("profiles"),
        &codex.join("profiles"),
        "managed",
    ))
}
fn run() -> Result<(), ()> {
    let mut input = io::stdin().lock();
    let review = read(&mut input)?
        .ok_or(())?
        .review(&store()?, now())
        .map_err(|_| ())?;
    let actions: Vec<_> = review
        .changes()
        .iter()
        .map(|item| {
            let action = match item.action {
                Action::Add => "add",
                Action::Update => "update",
                Action::Unchanged => "unchanged",
                Action::Conflict => "conflict",
            };
            json!({"profile_id":item.profile.profile_id,"action":action})
        })
        .collect();
    println!("{}", json!({"version":1,"changes":actions}));
    io::stdout().flush().map_err(|_| ())?;
    let Some(confirmed) = read(&mut input)? else {
        return Ok(());
    };
    let report = review.commit(confirmed, now).map_err(|_| ())?;
    let outcomes: Vec<_> = report
        .items
        .into_iter()
        .map(|item| {
            let outcome = match item.outcome {
                Outcome::CredentialPending => "credential_pending",
                Outcome::Conflict => "conflict",
                Outcome::Unchanged => "unchanged",
            };
            json!({"profile_id":item.profile_id,"outcome":outcome})
        })
        .collect();
    println!(
        "{}",
        json!({"version":1,"items":outcomes,"interrupted":report.interrupted.is_some()})
    );
    Ok(())
}
fn main() {
    if run().is_err() {
        eprintln!("Profile review unavailable or changed. Check local paths and preview again.");
        std::process::exit(1);
    }
}
