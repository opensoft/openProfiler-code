mod support;
use opensoft_open_profiler_vault::{Error, UseRequest};
use support::{exposed, request, CANARY};

#[test]
fn detects_leaks_in_storage_and_output_with_positive_controls() {
    let private = serde_json::json!({"credential": CANARY, "version": "one"});
    let stored = serde_json::to_vec(&private).unwrap();
    assert!(exposed(&stored));
    assert!(exposed(format!("diagnostic: {CANARY}").as_bytes()));
    assert!(!exposed(&serde_json::to_vec(&request()).unwrap()));
    for error in [Error::Invalid, Error::Denied, Error::Unavailable] {
        assert!(!exposed(format!("{error:?} {error}").as_bytes()));
    }
}

#[test]
fn consumers_cannot_supply_trust_or_custody_fields() {
    let parse = |v| serde_json::from_value::<UseRequest>(v);
    assert!(parse(request()).is_ok());
    for key in [
        "principal",
        "client_id",
        "audience",
        "issuer",
        "grants",
        "binding",
        "company",
        "vault",
        "secret_name",
        "path",
        "mode",
        "destination",
        "credential",
    ] {
        let mut value = request();
        value[key] = CANARY.into();
        assert!(parse(value).is_err(), "accepted field {key}");
    }
    let mut nested = request();
    nested["expected_account"]["vault"] = CANARY.into();
    assert!(parse(nested).is_err());
    let mut bad_kind = request();
    bad_kind["operation_kind"] = "unrestricted".into();
    assert!(parse(bad_kind).is_err());
}
