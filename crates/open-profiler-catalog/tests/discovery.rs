mod support;
use opensoft_open_profiler_catalog::{Catalog, Error, Query};
use serde_json::json;
use support::*;

#[test]
fn unknown_fields_are_rejected_without_echoing_input() {
    for field in [
        "credential",
        "token",
        "password",
        "api_key",
        "status",
        "accessToken",
        "use_account",
    ] {
        let mut doc = document("red");
        doc["profiles"][0][field] = json!(HIDDEN);
        let result = load("red", &doc).err().unwrap();
        assert_eq!(result, Error::InvalidCatalog);
        assert!(!format!("{result:?} {result}").contains(HIDDEN));
    }
    let mut root = document("red");
    root["credentials"] = json!({});
    assert!(matches!(load("red", &root), Err(Error::InvalidCatalog)));
}

#[test]
fn a_bad_source_never_reaches_the_reader() {
    for path in [
        "../private",
        "https://invalid/private",
        "a/b/c",
        "owner/",
        "/empty",
    ] {
        let mut config = source("red");
        config.repository = path.into();
        assert!(matches!(
            Catalog::read(config, KEY, |_| panic!("invalid source")),
            Err(Error::InvalidCatalog)
        ));
    }
    assert!(matches!(
        Catalog::read(source("red"), KEY, |_| Err(Error::NotFound)),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        load("red", &document("blue")),
        Err(Error::InvalidCatalog)
    ));
    assert!(matches!(
        Catalog::read(source("red"), KEY, |_| Ok(b"not json".to_vec())),
        Err(Error::InvalidCatalog)
    ));
}

#[test]
fn invalid_profile_fields_and_ambiguous_mappings_are_rejected() {
    for (field, value) in [
        ("provider", "other"),
        ("profile_id", "alpha"),
        ("account_ref", "../x"),
        ("binding_ref", "binding-alpha"),
        ("expected_identity", ""),
        ("name", "--help"),
        ("display_name", "bad\nvalue"),
        ("destination", "/outside"),
        ("destination", "managed/../a"),
        ("destination", "managed/CLOCK:foo"),
        ("destination", "managed/aux.txt"),
        ("destination", r"C:\folder"),
        ("destination", "MANAGED/ALPHA"),
        ("destination", "managed/alpha/sub"),
        ("destination", "managed//profile"),
    ] {
        let mut d = document("red");
        d["profiles"][1][field] = json!(value);
        assert!(
            matches!(load("red", &d), Err(Error::InvalidCatalog)),
            "{field}"
        );
    }
    let mut d = document("red");
    d["profiles"][1]["aliases"] = json!(["PRIMARY"]);
    assert!(matches!(load("red", &d), Err(Error::InvalidCatalog)));
}

#[test]
fn aliases_do_not_imply_an_account_or_a_grant() {
    let mut d = document("red");
    let sibling = &mut d["profiles"][1];
    sibling["account_ref"] = json!("account-alpha");
    assert!(matches!(load("red", &d), Err(Error::InvalidCatalog)));
    d["profiles"][1]["expected_identity"] = json!("id-alpha");
    d["profiles"][1]["binding_ref"] = json!("binding-alpha");
    let c = load("red", &d).unwrap();
    let current = || Ok(grant_for("red", &d));
    assert_eq!(
        c.get(&actor(), current, "hidden", 100).unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        c.get(&actor(), current, "primary", 100).unwrap_err(),
        Error::NotFound
    );
    assert_eq!(
        c.get(&actor(), current, "alpha", 100).unwrap().profile_id,
        "alpha"
    );
}

#[test]
fn a_cursor_is_bound_to_the_actor_company_filter_snapshot_and_grant() {
    let c = catalog("red");
    let who = actor();
    let current = || Ok(grant("red"));
    let token = c
        .page(
            &who,
            current,
            Query {
                limit: 1,
                ..Query::default()
            },
            100,
        )
        .unwrap()
        .next_cursor
        .unwrap();
    let query = || Query {
        after: Some(&token),
        ..Query::default()
    };
    let other = catalog("blue");
    assert_eq!(
        other
            .page(&who, || Ok(grant("blue")), query(), 100)
            .unwrap_err(),
        Error::InvalidPage
    );
    let mut changed = document("red");
    changed["profiles"][0]["display_name"] = json!("renamed");
    assert_eq!(
        load("red", &changed)
            .unwrap()
            .page(&who, || Ok(grant_for("red", &changed)), query(), 100)
            .unwrap_err(),
        Error::InvalidPage
    );
    assert_eq!(
        c.page(
            &who,
            current,
            Query {
                provider: Some("claude"),
                ..query()
            },
            100
        )
        .unwrap_err(),
        Error::InvalidPage
    );
    let mut new_actor = actor();
    new_actor.github_id = 456;
    let mut changed_grant = grant("red");
    changed_grant.principal = new_actor.clone();
    assert_eq!(
        c.page(&new_actor, || Ok(changed_grant), query(), 100)
            .unwrap_err(),
        Error::InvalidPage
    );
    let mut advanced = grant("red");
    advanced.generation += 1;
    assert_eq!(
        c.page(&who, || Ok(advanced), query(), 100).unwrap_err(),
        Error::InvalidPage
    );
    let mut revoked = grant("red");
    revoked.profile_ids.remove("omega");
    assert_eq!(
        c.page(&who, || Ok(revoked), query(), 100).unwrap_err(),
        Error::InvalidPage
    );
    assert_eq!(
        c.page(&who, current, query(), 200).unwrap_err(),
        Error::Unavailable
    );
    for malformed in ["", "1.", "2.invalid", &token.replacen("1.", "2.", 1)] {
        assert_eq!(
            c.page(
                &who,
                current,
                Query {
                    after: Some(malformed),
                    ..Query::default()
                },
                100
            )
            .unwrap_err(),
            Error::InvalidPage
        );
    }
    for limit in [0, 101, usize::MAX] {
        assert_eq!(
            c.page(
                &who,
                current,
                Query {
                    limit,
                    ..Query::default()
                },
                100
            )
            .unwrap_err(),
            Error::InvalidPage
        );
    }
}

#[test]
fn reused_id_needs_a_grant_for_the_new_document() {
    let mut d = document("red");
    d["profiles"][2]["account_ref"] = json!("other-account");
    d["profiles"][2]["expected_identity"] = json!("other-identity");
    d["profiles"][2]["binding_ref"] = json!("other-binding");
    let c = load("red", &d).unwrap();
    let stale = || Ok(grant("red"));
    assert_eq!(
        c.get(&actor(), stale, "alpha", 100).unwrap_err(),
        Error::Unavailable
    );
    assert_eq!(
        c.page(&actor(), stale, Query::default(), 100).unwrap_err(),
        Error::Unavailable
    );
    let current = || Ok(grant_for("red", &d));
    let page = c.page(&actor(), current, Query::default(), 100).unwrap();
    assert_ne!(
        page.revision,
        hex::encode(grant_for("red", &d).catalog_digest)
    );
    assert_eq!(page.profiles[0].account_ref, "other-account");
}
