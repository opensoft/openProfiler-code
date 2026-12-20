//! Compare independently approved, redacted release evidence offline.
//! The approval digest must come from the review channel, never the bundle.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

type Check<T> = Result<T, &'static str>;
const INVALID: &str = "invalid or incomplete live evidence";
const MARK: &str = "<!-- verified vault decision -->";
const TEMPLATE: &str = include_str!("../../qualification.md");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    version: u8,
    mode: String,
    revision: String,
    compatibility_ref: String,
    decision_ref: String,
    reviewed_at: u64,
    expires_at: u64,
    run_ref: String,
    receipts: [String; 3],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    mode: String,
    revision: String,
    compatibility_ref: String,
    run_ref: String,
    engine: String,
    observed_at: u64,
    vault: String,
    identity: String,
    delivery: String,
    service_observation: String,
    provider_observation: String,
    audit_observation: String,
    client_roles: u64,
    cpc_roles: u64,
    denied_bytes: u64,
    approved_uses: u64,
    denial_audited: bool,
    pause_denied: bool,
    withdrawn_denied: bool,
    writes: u64,
    accepted_successors: u64,
    stale_writer_denied: bool,
    lost_ack: bool,
    restart_reconciled: bool,
    rollback_verified: bool,
    personal_unchanged: bool,
    leaks: u64,
}
fn check(ok: bool) -> Check<()> {
    if ok {
        Ok(())
    } else {
        Err(INVALID)
    }
}
fn digest(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && s.bytes().any(|b| b != b'0')
}

fn read_file(path: &Path) -> Check<Vec<u8>> {
    let meta = path
        .symlink_metadata()
        .map_err(|_| "missing evidence or record template")?;
    check(meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= 4_194_304)?;
    let mut bytes = vec![];
    fs::File::open(path)
        .map_err(|_| INVALID)?
        .take(4_194_305)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    check(bytes.len() <= 4_194_304)?;
    Ok(bytes)
}

fn load<T: serde::de::DeserializeOwned>(root: &Path, name: &str, expected: &str) -> Check<T> {
    check(digest(expected, 64))?;
    let bytes = read_file(&root.join(name))?;
    check(format!("{:x}", Sha256::digest(&bytes)) == expected)?;
    serde_json::from_slice(&bytes).map_err(|_| INVALID)
}
fn verify(root: &Path, anchor: &str, now: u64) -> Check<Approval> {
    check(root.is_absolute() && root.symlink_metadata().is_ok_and(|m| m.is_dir()))?;
    let a: Approval = load(root, "approval.json", anchor)?;
    check(
        a.version == 1
            && a.mode == "live"
            && digest(&a.revision, 40)
            && a.revision == env::var("OPENPROFILER_VAULT_REVISION").map_err(|_| INVALID)?
            && a.reviewed_at <= now
            && a.expires_at > now
            && a.expires_at - a.reviewed_at <= 86400,
    )?;
    let mut refs = BTreeSet::new();
    for key in [&a.compatibility_ref, &a.decision_ref, &a.run_ref] {
        check(digest(key, 64) && refs.insert(key.clone()))?;
    }
    for (engine, expected) in ["postgres", "mariadb", "mysql"]
        .into_iter()
        .zip(&a.receipts)
    {
        let r: Receipt = load(root, &format!("{engine}.json"), expected)?;
        check(
            r.version == a.version
                && r.mode == a.mode
                && r.revision == a.revision
                && r.run_ref == a.run_ref
                && r.compatibility_ref == a.compatibility_ref
                && r.engine == engine
                && r.observed_at <= a.reviewed_at
                && now - r.observed_at < 86400,
        )?;
        check(
            r.vault == "azure_key_vault"
                && r.identity == "workload"
                && r.delivery == "gateway_api_key"
                && r.client_roles == 0
                && r.cpc_roles == 0
                && r.denied_bytes == 0
                && r.approved_uses > 0
                && r.denial_audited
                && r.pause_denied
                && r.withdrawn_denied,
        )?;
        check(
            r.writes == 1
                && r.accepted_successors == 1
                && r.stale_writer_denied
                && r.lost_ack
                && r.restart_reconciled
                && r.rollback_verified
                && r.personal_unchanged
                && r.leaks == 0,
        )?;
        for reference in [
            r.service_observation,
            r.provider_observation,
            r.audit_observation,
        ] {
            check(digest(&reference, 64) && refs.insert(reference))?;
        }
    }
    Ok(a)
}
fn record(path: &Path, approval: &Approval) -> Check<()> {
    check(path.file_name().is_some_and(|v| v == "qualification.md"))?;
    let original = read_file(path)?;
    let text = std::str::from_utf8(&original).map_err(|_| INVALID)?;
    let (prefix, prior) = text.split_once(MARK).ok_or(INVALID)?;
    check(
        TEMPLATE
            .split_once(MARK)
            .is_some_and(|(template, _)| prefix == template),
    )?;
    let next=format!("\n\nQualified for Azure Key Vault with PostgreSQL, MariaDB and MySQL at Unix time {}.\n\n- Revision `{}`\n- Compatibility reference `{}`\n- Decision reference `{}`\n",approval.reviewed_at,approval.revision,approval.compatibility_ref,approval.decision_ref);
    if prior == next {
        return Ok(());
    }
    check(prior.trim() == "Pending live qualification.")?;
    let parent = path.parent().ok_or(INVALID)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|_| INVALID)?;
    write!(tmp, "{prefix}{MARK}{next}").map_err(|_| INVALID)?;
    tmp.as_file().sync_all().map_err(|_| INVALID)?;
    check(original == read_file(path)?)?;
    tmp.persist(path).map_err(|_| INVALID)?;
    Ok(())
}
fn run() -> Check<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() != 5
        || args[0] != "--require-live"
        || args[1] != "--evidence"
        || args[3] != "--record"
    {
        return Err("expected --require-live --evidence DIRECTORY --record PATH/qualification.md");
    }
    let root = PathBuf::from(&args[2]);
    let anchor = env::var("OPENPROFILER_APPROVAL_SHA256")
        .map_err(|_| "independent approval digest required")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| INVALID)?
        .as_secs();
    let approved = verify(&root, &anchor, now)?;
    record(Path::new(&args[4]), &approved)
}
fn main() {
    if let Err(message) = run() {
        eprintln!("Vault qualification refused. {message}");
        std::process::exit(1);
    }
    println!(
        "Verified all three approved live receipts and recorded redacted decision references."
    );
}
