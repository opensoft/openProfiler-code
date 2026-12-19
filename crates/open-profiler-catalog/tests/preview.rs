#[path = "support/local.rs"]
mod workspace;
use workspace::local;
mod support;
use opensoft_open_profiler_catalog::{Action, Error};
use std::fs;
use support::*;

#[test]
fn preview_is_read_only_and_cancel_invalidates_confirmation() {
    let home = tempfile::tempdir().unwrap();
    let local = local(home.path());
    let c = catalog("red");
    let mut review = c
        .preview(&actor(), &local, &["alpha"], || Ok((grant("red"), 100)))
        .unwrap();
    assert_eq!(review.changes()[0].action, Action::Add);
    assert_eq!(review.changes()[0].profile.aliases, ["primary"]);
    review.cancel();
    assert_eq!(
        review
            .apply(&c, &actor(), &local, "abc", || Ok((grant("red"), 101)))
            .unwrap_err(),
        Error::Cancelled
    );
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn expiry_identity_selection_revision_or_grant_change_must_prevent_all_writes() {
    let h = tempfile::tempdir().unwrap();
    let local = local(h.path());
    let c = catalog("red");
    let fresh = || Ok((grant("red"), 100));
    for ids in [&["hidden"][..], &["alpha", "alpha"], &[]] {
        assert!(c.preview(&actor(), &local, ids, fresh).is_err());
    }
    for case in 0..6 {
        let mut r = c
            .preview(&actor(), &local, &["alpha", "omega"], fresh)
            .unwrap();
        let mut next = grant("red");
        let mut who = actor();
        let mut at = 101;
        match case {
            0 => at = 200,
            1 => {
                next.profile_ids.remove("omega");
            }
            2 => next.generation += 1,
            3 => {
                who.subject.push('x');
                next.principal = who.clone();
            }
            4 => next.catalog_digest = [1; 32],
            _ => next.company = "blue".into(),
        }
        assert!(r
            .apply(&c, &who, &local, "same", || Ok((next.clone(), at)))
            .is_err());
        assert_eq!(fs::read_dir(h.path()).unwrap().count(), 0);
    }
}

#[test]
fn existing_login_is_preserved_and_a_new_conflict_invalidates_the_review() {
    let h = tempfile::tempdir().unwrap();
    let dir = h.path().join("openbenches");
    fs::create_dir(&dir).unwrap();
    let personal = dir.join("claude-profiles.json");
    fs::write(
        &personal,
        br#"{"version":1,"profiles":[{"name":"personal","aliases":["home"],"custom":true}]}"#,
    )
    .unwrap();
    let local = local(h.path());
    let c = catalog("red");
    let fresh = || Ok((grant("red"), 100));
    let mut r = c.preview(&actor(), &local, &["alpha"], fresh).unwrap();
    assert_eq!(r.changes()[0].action, Action::Add);
    let bytes = br#"{"version":1,"profiles":[{"name":"personal","aliases":["PRIMARY"]}]}"#;
    fs::write(&personal, bytes).unwrap();
    assert_eq!(
        r.apply(&c, &actor(), &local, "abc", fresh).unwrap_err(),
        Error::ReviewChanged
    );
    let current = c.preview(&actor(), &local, &["alpha"], fresh).unwrap();
    assert_eq!(current.changes()[0].action, Action::Conflict);
    assert_eq!(fs::read(&personal).unwrap(), bytes);
    assert_eq!(fs::read_dir(h.path()).unwrap().count(), 1);
}

#[test]
fn changing_trusted_source_even_with_identical_content_requires_review() {
    let home = tempfile::tempdir().unwrap();
    let local = local(home.path());
    let who = actor();
    let fresh = || Ok((grant("red"), 100));
    let mut review = catalog("red")
        .preview(&who, &local, &["alpha"], fresh)
        .unwrap();
    let mut other = source("red");
    other.repository = "red/other".into();
    let c = opensoft_open_profiler_catalog::Catalog::read(other, KEY, |_| {
        Ok(serde_json::to_vec(&document("red")).unwrap())
    })
    .unwrap();
    assert_eq!(
        review.apply(&c, &who, &local, "one", fresh).unwrap_err(),
        Error::ReviewChanged
    );
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn transport_review_has_a_hard_deadline_and_is_company_bound() {
    use opensoft_open_profiler_catalog::http::{Apply, Preview, Scope};
    let at = |company: &str, now| {
        let mut g = grant(company);
        g.expires_at = 10_000;
        Scope::new(catalog(company), &actor(), g, now, |_, _| true).unwrap()
    };
    let red = at("red", 100);
    let preview = red
        .preview(
            Preview {
                profile_ids: vec!["alpha".into()],
                revision: None,
            },
            "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
        )
        .unwrap();
    assert_eq!(preview.expires_at, 400);
    let apply = || Apply {
        review_ref: preview.review_ref.clone().unwrap(),
        request_id: preview.request_id.clone(),
    };
    assert!(at("red", 399).apply(apply()).is_ok());
    for (company, now) in [("red", 400), ("red", 99), ("blue", 102)] {
        assert!(matches!(
            at(company, now).apply(apply()),
            Err(Error::ReviewChanged)
        ));
    }
}

#[test]
fn fresh_config_directory_is_created_only_on_confirmed_import() {
    let home = tempfile::tempdir().unwrap();
    let cfg = home.path().join(".config");
    let store = opensoft_open_profiler_catalog::LocalStore::new(
        &cfg,
        &home.path().join("claude"),
        &home.path().join("codex"),
        "managed",
    );
    let c = catalog("red");
    let first = c.preview(&actor(), &store, &["alpha"], || Ok((grant("red"), 100)));
    assert!(
        first.is_ok(),
        "A clean workstation must support a read-only preview"
    );
    first.unwrap().cancel();
    assert!(!cfg.exists());
    let mut review = c
        .preview(&actor(), &store, &["alpha"], || Ok((grant("red"), 100)))
        .unwrap();
    assert!(!cfg.exists());
    review
        .apply(&c, &actor(), &store, "confirm", || Ok((grant("red"), 101)))
        .unwrap();
    assert!(cfg.join("openprofiler-managed-v1.json").is_file());
}
