mod support;
use opensoft_open_profiler_catalog::{Error, Query};
use support::*;

#[test]
fn visibility_precedes_filtering_paging_and_lookup() {
    let c = catalog("red");
    let who = actor();
    let current = || Ok(grant("red"));
    let first = c
        .page(
            &who,
            current,
            Query {
                limit: 1,
                ..Query::default()
            },
            100,
        )
        .unwrap();
    assert_eq!(first.profiles.len(), 1);
    assert_eq!(first.profiles[0].profile_id, "alpha");
    let next = first.next_cursor.as_deref().unwrap();
    let second = c
        .page(
            &who,
            current,
            Query {
                after: Some(next),
                ..Query::default()
            },
            100,
        )
        .unwrap();
    assert_eq!(second.profiles.len(), 1);
    assert_eq!(second.profiles[0].profile_id, "omega");
    assert_eq!(second.next_cursor, None);
    for page in [first, second] {
        let output = serde_json::to_string(&page).unwrap();
        for value in [HIDDEN, "hidden", "subject-1", "red/profiles", "red-broker"] {
            assert!(!output.contains(value));
        }
    }
    let only = c
        .page(
            &who,
            current,
            Query {
                provider: Some("claude"),
                limit: 1,
                after: None,
            },
            100,
        )
        .unwrap();
    assert_eq!(only.profiles.len(), 1);
    assert_eq!(only.next_cursor, None);
    assert_eq!(
        c.get(&who, current, "hidden", 100).unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        c.get(&who, current, "missing", 100).unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        c.get(&who, current, "alpha", 100).unwrap().aliases,
        ["primary"]
    );
}
#[test]
fn same_alias_across_companies_never_grants_visibility() {
    let red = catalog("red");
    let blue = catalog("blue");
    let who = actor();
    let red_grants = || Ok(grant("red"));
    assert_eq!(
        blue.get(&who, red_grants, "alpha", 100).unwrap_err(),
        Error::Forbidden
    );
    let mut other = who.clone();
    other.github_id = 99;
    let blue_grants = || {
        let mut g = grant("blue");
        g.principal = other.clone();
        Ok(g)
    };
    assert!(blue.get(&other, blue_grants, "alpha", 100).is_ok());
    assert_eq!(
        red.get(&other, red_grants, "alpha", 100).unwrap_err(),
        Error::Forbidden
    );
}
#[test]
fn each_identity_component_and_current_team_are_required() {
    let c = catalog("red");
    let who = actor();
    for i in 0..7 {
        let mut g = grant("red");
        match i {
            0 => g.principal.issuer.push('x'),
            1 => g.principal.subject.push('x'),
            2 => g.principal.client_id.push('x'),
            3 => g.principal.github_id = 42,
            4 => g.teams.clear(),
            5 => g.principal.github_id = 0,
            _ => g.company = "blue".into(),
        }
        assert_eq!(
            c.page(&who, || Ok(g), Query::default(), 100).unwrap_err(),
            Error::Forbidden
        );
    }
    let mut wrong = actor();
    wrong.issuer.push('x');
    let mut g = grant("red");
    g.principal = wrong.clone();
    assert_eq!(
        c.get(&wrong, || Ok(g), "alpha", 100).unwrap_err(),
        Error::Forbidden
    );
}
#[test]
fn stale_unavailable_and_empty_have_distinct_results() {
    let c = catalog("red");
    let who = actor();
    assert_eq!(
        c.get(&who, || Ok(grant("red")), "alpha", 200).unwrap_err(),
        Error::Unavailable
    );
    assert_eq!(
        c.page(&who, || Err(Error::Unavailable), Query::default(), 100)
            .unwrap_err(),
        Error::Unavailable
    );
    let empty = || {
        let mut g = grant("red");
        g.profile_ids.clear();
        Ok(g)
    };
    assert!(c
        .page(&who, empty, Query::default(), 100)
        .unwrap()
        .profiles
        .is_empty());
    assert_eq!(
        c.get(&who, empty, "alpha", 100).unwrap_err(),
        Error::NotFound
    );
}
