#[path = "support/local.rs"]
mod workspace;
use workspace::local;
mod support;
use opensoft_open_profiler_catalog::{Assignment, Disposition, Error, Grants, ProtectedView};
use support::*;

fn allowed(g: Grants) -> Assignment {
    Assignment {
        use_profiles: g.profile_ids.clone(),
        visibility: g,
    }
}

#[test]
fn company_or_identity_switch_expiry_and_unavailability_clear_the_view() {
    let mut view = ProtectedView::default();
    let red = catalog("red");
    let blue = catalog("blue");
    let who = actor();
    let fresh = || Ok((&red, grant("red"), 100));
    view.sync("red", &who, fresh).unwrap();
    assert_eq!(view.profiles("red", &who, 101).unwrap().len(), 2);
    assert_eq!(
        view.sync("blue", &who, || Err(Error::Unavailable)),
        Err(Error::Unavailable)
    );
    assert!(view.profiles("red", &who, 102).is_none());
    let mut empty = grant("blue");
    empty.profile_ids.clear();
    view.sync("blue", &who, || Ok((&blue, empty, 103))).unwrap();
    assert_eq!(view.profiles("blue", &who, 103), Some([].as_slice()));
    assert!(view.profiles("blue", &who, 200).is_none());
    view.sync("red", &who, fresh).unwrap();
    let mut other = actor();
    other.github_id += 1;
    assert!(view.profiles("red", &other, 101).is_none());
    assert!(view.profiles("red", &who, 101).is_none());
    view.sync("red", &who, fresh).unwrap();
    assert!(view.sync("red", &who, || Err(Error::Unavailable)).is_err());
    assert!(view.profiles("red", &who, 101).is_none());
}

#[test]
fn revoked_names_and_paths_never_become_personal_or_bypass_per_profile_authority() {
    let h = tempfile::tempdir().unwrap();
    let store = local(h.path());
    let c = catalog("red");
    let who = actor();
    let current = || Ok((grant("red"), 100));
    let mut r = c.preview(&who, &store, &["alpha"], current).unwrap();
    r.apply(&c, &who, &store, "start", current).unwrap();
    let marker = h.path().join("openprofiler-managed-v1.json");
    let bytes = std::fs::read(&marker).unwrap();
    let path = "managed/alpha";
    let active = store
        .resolve("claude", "primary", path, || {
            Ok((&c, &who, allowed(grant("red")), 100))
        })
        .unwrap();
    assert!(
        matches!(active, Disposition::RequiresAdmission { account_ref, .. } if account_ref == "account-alpha")
    );
    let mut revoked = grant("red");
    revoked.profile_ids.remove("alpha");
    revoked.generation += 1;
    for name in ["alpha", "PRIMARY"] {
        for local_path in [path, "private", "managed/alpha/sub"] {
            assert!(store
                .resolve("claude", name, local_path, || Ok((
                    &c,
                    &who,
                    allowed(revoked.clone()),
                    101
                )))
                .is_err());
        }
    }
    let mut visible_only = allowed(grant("red"));
    visible_only.use_profiles.clear();
    assert!(store
        .resolve("claude", "alpha", path, || Ok((
            &c,
            &who,
            visible_only,
            102
        )))
        .is_err());
    assert_eq!(
        store.resolve("claude", "primary", path, || Err(Error::Unavailable)),
        Err(Error::Unavailable)
    );
    let blue = catalog("blue");
    assert!(store
        .resolve("claude", "primary", path, || Ok((
            &blue,
            &who,
            allowed(grant("blue")),
            102
        )))
        .is_err());
    assert_eq!(std::fs::read(&marker).unwrap(), bytes);
    let offline = || panic!("independent login must not contact company");
    assert_eq!(
        store.resolve("claude", "other", "private", offline),
        Ok(Disposition::Independent)
    );
    assert!(store
        .resolve("claude", "other", "managed/unregistered", offline)
        .is_err());
    assert!(store
        .resolve("claude", "other", "private/../managed/alpha", offline)
        .is_err());
}

#[test]
fn a_retired_alias_stays_reserved_after_a_reviewed_rename() {
    let h = tempfile::tempdir().unwrap();
    let store = local(h.path());
    let c = catalog("red");
    let who = actor();
    let current = || Ok((grant("red"), 100));
    let mut r = c.preview(&who, &store, &["alpha"], current).unwrap();
    r.apply(&c, &who, &store, "first", current).unwrap();
    let mut doc = document("red");
    doc["profiles"][2]["aliases"] = serde_json::json!(["replacement"]);
    let new = load("red", &doc).unwrap();
    let mut g = grant_for("red", &doc);
    g.generation += 1;
    let fresh = || Ok((g.clone(), 102));
    let now = || Ok((&new, &who, allowed(g.clone()), 103));
    assert!(store
        .resolve("claude", "primary", "managed/alpha", now)
        .is_err());
    let mut next = new.preview(&who, &store, &["alpha"], fresh).unwrap();
    next.apply(&new, &who, &store, "rename", fresh).unwrap();
    for path in ["managed/alpha", "local"] {
        assert!(store.resolve("claude", "primary", path, now).is_err());
    }
    assert!(matches!(
        store.resolve("claude", "replacement", "managed/alpha", now),
        Ok(Disposition::RequiresAdmission { .. })
    ));
}
