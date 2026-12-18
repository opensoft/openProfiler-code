#[path = "support/local.rs"]
mod workspace;
use workspace::local;
mod support;
use opensoft_open_profiler_catalog::{Action, Assignment, Error, Outcome, Publication};
use support::*;

fn publish(g: opensoft_open_profiler_catalog::Grants) -> Publication {
    Publication {
        company: g.company.clone(),
        generation: g.generation as i64,
        expires_at: 300,
        assignments: vec![Assignment {
            use_profiles: g.profile_ids.clone(),
            visibility: g,
        }],
    }
}

#[test]
fn withdrawal_renames_an_independent_profile_and_rejects_stale_publication() {
    let h = tempfile::tempdir().unwrap();
    let store = local(h.path());
    let c = catalog("red");
    let who = actor();
    let fresh = || Ok((grant("red"), 100));
    let mut r = c.preview(&who, &store, &["alpha", "omega"], fresh).unwrap();
    assert_eq!(
        r.apply(&c, &who, &store, "start", fresh)
            .unwrap()
            .items
            .len(),
        2
    );
    let before = c.project(10, publish(grant("red")), 100).unwrap();
    assert_eq!(before.access().len(), 2);
    let mut doc = document("red");
    doc["profiles"][0]["aliases"] = serde_json::json!(["renamed"]);
    let updated = load("red", &doc).unwrap();
    let mut g = grant_for("red", &doc);
    g.profile_ids.remove("alpha");
    g.generation = 12;
    let access = updated.project(11, publish(g.clone()), 101).unwrap();
    assert_eq!(access.access().len(), 1);
    assert_eq!(access.access()[0].account_ref, "account-omega");
    assert!(access.access()[0].use_account);
    assert_eq!(access.expires_at(), 200);
    assert_eq!(
        c.project(12, publish(grant("red")), 102).unwrap_err(),
        Error::Projection
    );
    assert!(updated.get(&who, || Ok(g.clone()), "alpha", 102).is_err());
    let mut change = updated
        .preview(&who, &store, &["omega"], || Ok((g.clone(), 102)))
        .unwrap();
    assert_eq!(change.changes()[0].action, Action::Update);
    assert_eq!(
        change
            .apply(&updated, &who, &store, "renamed", || Ok((g.clone(), 102)))
            .unwrap()
            .items[0]
            .outcome,
        Outcome::CredentialPending
    );
}

#[test]
fn visibility_does_not_grant_use_and_invalid_publications_are_atomic() {
    let c = catalog("red");
    let mut input = publish(grant("red"));
    input.assignments[0].use_profiles.clear();
    assert!(c
        .project(10, input, 100)
        .unwrap()
        .access()
        .iter()
        .all(|g| !g.use_account));
    for case in 0..7 {
        let mut input = publish(grant("red"));
        match case {
            0 => input.company = "blue".into(),
            1 => input.expires_at = 99,
            2 => input.assignments[0].visibility.generation = 10,
            3 => {
                input.assignments[0].use_profiles.insert("hidden".into());
            }
            4 => input.assignments[0].visibility.catalog_digest = [0; 32],
            5 => {
                let mut other = grant("red");
                other.principal.github_id += 1;
                input.assignments.push(Assignment {
                    visibility: other,
                    use_profiles: Default::default(),
                });
            }
            _ => input.assignments[0].visibility.teams.clear(),
        }
        assert!(c.project(10, input, 100).is_err());
    }
    let mut empty = publish(grant("red"));
    empty.assignments.clear();
    assert!(c.project(10, empty, 100).unwrap().access().is_empty());
}

#[test]
fn independent_grant_on_same_account_survives_removal() {
    let mut doc = document("red");
    let mut other = doc["profiles"][2].clone();
    other["name"] = "additional".into();
    other["profile_id"] = "other".into();
    other["aliases"] = serde_json::json!([]);
    other["destination"] = "managed/other".into();
    doc["profiles"].as_array_mut().unwrap().push(other);
    let c = load("red", &doc).unwrap();
    let mut g = grant_for("red", &doc);
    g.profile_ids = ["alpha".into(), "other".into()].into();
    let mut full = publish(g.clone());
    full.assignments[0].use_profiles.remove("alpha");
    let p = c.project(10, full, 100).unwrap();
    assert_eq!(p.access().len(), 1);
    assert!(p.access()[0].use_account);
    g.profile_ids.remove("alpha");
    g.generation += 1;
    assert_eq!(p.access(), c.project(11, publish(g), 100).unwrap().access());
}
