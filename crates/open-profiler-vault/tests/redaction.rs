mod support;
use opensoft_open_profiler_vault::{Action, Attempt, Error, Principal};
use uuid::Uuid;
#[test]
fn custody_errors_and_audit_never_echo_request_fields() {
    let marker = support::CANARY;
    let a = Principal {
        subject: marker.into(),
        issuer: "https://issuer.test".into(),
        client_id: marker.into(),
        audience: "qa".into(),
    };
    let t = Attempt::new(Some(&a), marker, marker, Uuid::new_v4(), Action::Use);
    assert!(support::exposed(marker.as_bytes()));
    assert!(!support::exposed(
        &serde_json::to_vec(&support::request()).unwrap()
    ));
    for error in [
        Error::Invalid,
        Error::Identity,
        Error::Unavailable,
        Error::Provider,
        Error::Reauthenticate,
        Error::Denied,
        Error::Conflict,
    ] {
        let safe = t.outcome(Some(error));
        assert!(!support::exposed(&serde_json::to_vec(&safe).unwrap()));
        assert!(!support::exposed(format!("{safe:?} {error}").as_bytes()));
    }
}
