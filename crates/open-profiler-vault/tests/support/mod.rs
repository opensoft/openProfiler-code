use serde_json::{json, Value};

pub const CANARY: &str = "synthetic-004-keep-private";

pub fn request() -> Value {
    json!({
        "operation_id": "ddc698b6-8c3d-46c6-9d58-b527f5696f6e",
        "operation_kind": "turn",
        "expected_account": {"provider":"example", "account_ref":"primary"}
    })
}

pub fn exposed(bytes: &[u8]) -> bool {
    bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes())
}
