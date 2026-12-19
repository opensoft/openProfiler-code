mod support;
use opensoft_open_profiler_vault::{Mode, PublishRequest, Target, UseRequest};
use serde_json::json;
#[test]
fn gateway_only_custody_rejects_native_login_files_and_inline_keys() {
    assert!(serde_json::from_str::<Mode>("\"gateway_api_key\"").is_ok());
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("auth.json");
    std::fs::write(&file, b"untouched").unwrap();
    let before = std::fs::metadata(&file).unwrap().permissions();
    for field in [
        "auth.json",
        ".credentials.json",
        "destination",
        "path",
        "secret",
        "credentials",
        "value",
        "token",
    ] {
        let mut request = support::request();
        request[field] = json!(file);
        assert!(serde_json::from_value::<UseRequest>(request).is_err());
        let raw = json!({"operation_id":uuid::Uuid::new_v4(),"source_ref":"one","expected_generation":0,(field):support::CANARY});
        assert!(serde_json::from_value::<PublishRequest>(raw).is_err());
        assert!(serde_json::from_value::<Mode>(json!(field)).is_err());
        assert!(serde_json::from_value::<Target>(
            json!({"secret_name":"key","version":"1",(field):support::CANARY})
        )
        .is_err());
    }
    let bytes = std::fs::read(&file).unwrap();
    assert!(!support::exposed(&bytes));
    assert_eq!(bytes, b"untouched");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions(), before);
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
}
