#[path = "support/local.rs"]
mod workspace;
use workspace::local;
mod support;
use opensoft_open_profiler_catalog::{Action, Error, Outcome};
use std::fs;
use support::*;
use tempfile::tempdir;

#[test]
fn interrupted_apply_is_resumable_and_replay_is_bound_to_one_request() {
    let h = tempdir().unwrap();
    let store = local(h.path());
    let c = catalog("red");
    let who = actor();
    let current = || Ok((grant("red"), 100));
    let ids = ["alpha", "omega"];
    let mut r = c.preview(&who, &store, &ids, current).unwrap();
    let mut n = 0;
    let partial = r
        .apply(&c, &who, &store, "first", || {
            n += 1;
            if n == 3 {
                return Err(Error::Unavailable);
            }
            current()
        })
        .unwrap();
    assert_eq!(partial.items.len(), 1);
    assert_eq!(partial.items[0].profile_id, "alpha");
    assert_eq!(partial.items[0].outcome, Outcome::CredentialPending);
    assert_eq!(partial.interrupted, Some(Error::Unavailable));
    assert_eq!(
        r.apply(&c, &who, &store, "first", current).unwrap(),
        partial
    );
    assert_eq!(
        r.apply(&c, &who, &store, "changed", current).unwrap_err(),
        Error::ReviewChanged
    );
    let mut resume = c.preview(&who, &store, &ids, current).unwrap();
    assert_eq!(resume.changes()[0].action, Action::Unchanged);
    assert_eq!(resume.changes()[1].action, Action::Add);
    assert_eq!(
        resume
            .apply(&c, &who, &store, "second", current)
            .unwrap()
            .interrupted,
        None
    );
    let path = h.path().join("openprofiler-managed-v1.json");
    let bytes = fs::read(&path).unwrap();
    for _ in 0..2 {
        let mut rerun = c.preview(&who, &store, &ids, current).unwrap();
        assert!(rerun
            .changes()
            .iter()
            .all(|i| i.action == Action::Unchanged));
        assert!(rerun.apply(&c, &who, &store, "retry", current).is_ok());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved["records"].as_array().unwrap().len(), 2);
    assert_eq!(saved["records"][0]["profile"]["aliases"][0], "primary");
    assert!(!String::from_utf8(bytes).unwrap().contains(HIDDEN));
}

#[test]
fn both_personal_manifests_and_untracked_credentials_are_preserved() {
    let h = tempdir().unwrap();
    let store = local(h.path());
    let canonical = h.path().join("openbenches/claude-profiles.json");
    let legacy = h.path().join("workbenches/claude-profiles.json");
    let auth = h.path().join("codex/managed/omega/auth.json");
    let personal = h.path().join("claude/private/.credentials.json");
    let files = [
        (
            &canonical,
            r#"{"version":1,"profiles":[{"name":"personal","custom":true}]}"#,
        ),
        (
            &legacy,
            r#"{"version":1,"profiles":[{"name":"work","aliases":["PRIMARY"]}]}"#,
        ),
        (&auth, "secret-canary"),
        (&personal, "personal-canary"),
    ];
    for (p, b) in files {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b).unwrap();
    }
    let c = catalog("red");
    let who = actor();
    let current = || Ok((grant("red"), 100));
    let ids = ["alpha", "omega"];
    let mut r = c.preview(&who, &store, &ids, current).unwrap();
    let result = r.apply(&c, &who, &store, "one", current).unwrap();
    assert!(result
        .items
        .iter()
        .all(|item| item.outcome == Outcome::Conflict));
    assert!(!h.path().join("openprofiler-managed-v1.json").exists());
    for (p, b) in files {
        assert_eq!(fs::read_to_string(p).unwrap(), b);
    }
    // The owner resolves one alias conflict outside the importer.
    let new_legacy = r#"{"version":1,"profiles":[{"name":"work","aliases":["work2"]}]}"#;
    fs::write(&legacy, new_legacy).unwrap();
    let mut r = c.preview(&who, &store, &ids, current).unwrap();
    let result = r.apply(&c, &who, &store, "two", current).unwrap();
    assert_eq!(result.items[0].outcome, Outcome::CredentialPending);
    assert_eq!(result.items[1].outcome, Outcome::Conflict);
    assert_eq!(fs::read_to_string(&legacy).unwrap(), new_legacy);
    for (p, b) in [files[0], files[2], files[3]] {
        assert_eq!(fs::read_to_string(p).unwrap(), b);
    }
    let state = fs::read_to_string(h.path().join("openprofiler-managed-v1.json")).unwrap();
    assert!(!state.contains("canary"));
}

#[cfg(unix)]
#[test]
fn symlinks_and_replaced_files_after_review_fail_closed() {
    use std::os::unix::fs::symlink;
    for target in ["openbenches", "claude", "openprofiler-managed-v1.json"] {
        let h = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let store = local(h.path());
        let c = catalog("red");
        let who = actor();
        let current = || Ok((grant("red"), 100));
        let mut r = c.preview(&who, &store, &["alpha"], current).unwrap();
        symlink(outside.path(), h.path().join(target)).unwrap();
        assert!(r.apply(&c, &who, &store, "one", current).is_err());
        assert!(c.preview(&who, &store, &["alpha"], current).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}

#[test]
fn core_directory_discovery_protects_personal_names_and_aliases_without_manifests() {
    let h = tempdir().unwrap();
    let store = local(h.path());
    let codex = h.path().join("codex/personal/secondary/auth.json");
    let info = h.path().join("claude/team/existing/.profile.json");
    let bytes = r#"{"name":"mine","email":"synthetic@example.invalid","aliases":["primary"]}"#;
    for (path, body) in [(&codex, "fake-auth"), (&info, bytes)] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    let c = catalog("red");
    let who = actor();
    let fresh = || Ok((grant("red"), 100));
    let mut review = c.preview(&who, &store, &["alpha", "omega"], fresh).unwrap();
    assert!(review
        .changes()
        .iter()
        .all(|change| change.action == Action::Conflict));
    let report = review.apply(&c, &who, &store, "preserve", fresh).unwrap();
    assert!(report
        .items
        .iter()
        .all(|item| item.outcome == Outcome::Conflict));
    assert_eq!(fs::read_to_string(&codex).unwrap(), "fake-auth");
    assert_eq!(fs::read_to_string(&info).unwrap(), bytes);
    assert!(!h.path().join("openprofiler-managed-v1.json").exists());
}

#[test]
fn stale_review_cannot_replace_a_newer_managed_file_or_an_unrecognized_one() {
    let h = tempdir().unwrap();
    let store = local(h.path());
    let c = catalog("red");
    let who = actor();
    let fresh = || Ok((grant("red"), 100));
    let mut other = c.preview(&who, &store, &["alpha"], fresh).unwrap();
    let mut accepted = c.preview(&who, &store, &["omega"], fresh).unwrap();
    accepted.apply(&c, &who, &store, "one", fresh).unwrap();
    let path = h.path().join("openprofiler-managed-v1.json");
    let bytes = fs::read(&path).unwrap();
    assert_eq!(
        other.apply(&c, &who, &store, "two", fresh).unwrap_err(),
        Error::ReviewChanged
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::write(&path, b"independent file").unwrap();
    assert!(c.preview(&who, &store, &["omega"], fresh).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"independent file");
}
