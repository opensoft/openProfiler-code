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
const MARK: &str = "<!-- verified catalog decision -->";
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
    receipts: [String; 2],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    mode: String,
    revision: String,
    compatibility_ref: String,
    company_ref: String,
    subject_ref: String,
    observed_at: u64,
    source_revision: String,
    reviewed_mapping: String,
    baseline: Vec<String>,
    visible: Vec<String>,
    applied: Vec<String>,
    manifests: Manifests,
    controls: Controls,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifests {
    before: String,
    cancelled: String,
    after: String,
    retry_one: String,
    retry_two: String,
    restored: String,
    personal_before: String,
    personal_after: String,
    personal_restored: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Controls {
    hidden_absent_equal: bool,
    stale_preview_denied: bool,
    conflict_preserved: bool,
    interrupted_resume: bool,
    withdrawal_denied: bool,
    reactivation_denied: bool,
    unavailable_denied: bool,
    personal_offline: bool,
    protected_view_cleared: bool,
    credentials_pending: bool,
    markers_retained: bool,
    rollback_verified: bool,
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

fn load<T: serde::de::DeserializeOwned>(path: &Path, expected: &str) -> Check<T> {
    check(digest(expected, 64))?;
    let bytes = read_file(path)?;
    check(hex::encode(Sha256::digest(&bytes)) == expected)?;
    serde_json::from_slice(&bytes).map_err(|_| INVALID)
}

fn inventory(rows: &[String]) -> Check<BTreeSet<&str>> {
    let distinct: BTreeSet<_> = rows.iter().map(String::as_str).collect();
    check(
        !rows.is_empty()
            && rows.len() <= 8000
            && distinct.len() == rows.len()
            && rows.iter().all(|v| digest(v, 64)),
    )?;
    Ok(distinct)
}

impl Receipt {
    fn validate(&self, approval: &Approval, now: u64) -> Check<()> {
        check(
            self.mode == "live"
                && self.version == 1
                && self.revision == approval.revision
                && self.compatibility_ref == approval.compatibility_ref
                && self.observed_at <= approval.reviewed_at
                && now.saturating_sub(self.observed_at) <= 86400,
        )?;
        check(
            [
                &self.company_ref,
                &self.subject_ref,
                &self.source_revision,
                &self.reviewed_mapping,
            ]
            .iter()
            .all(|s| digest(s, 64)),
        )?;
        let expected = inventory(&self.baseline)?;
        check(expected == inventory(&self.visible)? && expected == inventory(&self.applied)?)?;
        let m = &self.manifests;
        check(
            digest(&m.before, 64)
                && digest(&m.after, 64)
                && digest(&m.personal_before, 64)
                && m.before != m.after
                && m.before == m.cancelled
                && m.after == m.retry_one
                && m.after == m.retry_two
                && m.before == m.restored
                && m.personal_before == m.personal_after
                && m.personal_before == m.personal_restored,
        )?;
        let c = &self.controls;
        check(
            c.hidden_absent_equal
                && c.stale_preview_denied
                && c.conflict_preserved
                && c.interrupted_resume
                && c.withdrawal_denied
                && c.reactivation_denied
                && c.unavailable_denied
                && c.personal_offline
                && c.protected_view_cleared
                && c.credentials_pending
                && c.markers_retained
                && c.rollback_verified,
        )
    }
}

fn verify(root: &Path, anchor: &str, now: u64) -> Check<Approval> {
    check(root.is_absolute() && root.symlink_metadata().is_ok_and(|m| m.is_dir()))?;
    let a: Approval = load(&root.join("approval.json"), anchor)?;
    check(
        a.mode == "live"
            && a.version == 1
            && digest(&a.revision, 40)
            && digest(&a.compatibility_ref, 64)
            && digest(&a.decision_ref, 64)
            && a.compatibility_ref != a.decision_ref
            && a.reviewed_at <= now
            && a.expires_at > now
            && a.expires_at - a.reviewed_at <= 86400,
    )?;
    let mut companies = BTreeSet::new();
    let mut subjects = BTreeSet::new();
    for (i, expected) in a.receipts.iter().enumerate() {
        let r: Receipt = load(&root.join(format!("company-{}.json", i + 1)), expected)?;
        r.validate(&a, now)?;
        check(companies.insert(r.company_ref) && subjects.insert(r.subject_ref))?;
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
    let next=format!("\n\nQualified for two independent companies at Unix time {}.\n\n- Revision `{}`\n- Compatibility reference `{}`\n- Decision reference `{}`\n",approval.reviewed_at,approval.revision,approval.compatibility_ref,approval.decision_ref);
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
        eprintln!("Catalog qualification refused. {message}");
        std::process::exit(1);
    }
    println!("Verified both approved live receipts and recorded redacted decision references.");
}
