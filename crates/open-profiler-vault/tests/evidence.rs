use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn proof(fault: &str) -> bool {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("qualification.md");
    fs::write(&file, include_str!("../qualification.md")).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let hash = |v: &[u8]| format!("{:x}", Sha256::digest(v));
    let revision = "a".repeat(40);
    let reference = hash(b"tested");
    let run = hash(b"same run");
    let mut receipts = vec![];
    for db in ["postgres", "mariadb", "mysql"] {
        let mut receipt = json!({"mode":"live","version":1,"revision":revision,"engine":db,"run_ref":run,"compatibility_ref":reference,
 "observed_at":now-3,"vault":"azure_key_vault","identity":"workload","delivery":"gateway_api_key",
 "service_observation":hash(db.as_bytes()),"provider_observation":hash(format!("provider-{db}").as_bytes()),
 "audit_observation":hash(format!("audit-{db}").as_bytes()),"client_roles":0,"cpc_roles":0,
 "denied_bytes":0,"approved_uses":1,"denial_audited":true,"pause_denied":true,"withdrawn_denied":true,
 "writes":1,"accepted_successors":1,"stale_writer_denied":true,"lost_ack":true,"restart_reconciled":true,
 "rollback_verified":true,"personal_unchanged":true,"leaks":0});
        if db == "mysql" {
            match fault {
                "missing" => continue,
                "mixed" => receipt["revision"] = json!("e".repeat(40)),
                "synthetic" => receipt["mode"] = json!("simulated"),
                "stale" => receipt["observed_at"] = json!(now - 86402),
                "role" => receipt["cpc_roles"] = json!(1),
                "bad_engine" => receipt["engine"] = json!("postgres"),
                "replay" => receipt["writes"] = json!(2),
                "unknown" => receipt["secret"] = json!("synthetic-canary"),
                "denied" => receipt["denied_bytes"] = json!(1),
                "other_run" => receipt["run_ref"] = json!(hash(b"other")),
                _ => (),
            }
        }
        let bytes = serde_json::to_vec(&receipt).unwrap();
        receipts.push(hash(&bytes));
        fs::write(root.path().join(format!("{db}.json")), bytes).unwrap();
    }
    let decision=serde_json::to_vec(&json!({"version":1,"mode":"live","revision":revision,"run_ref":run,
 "compatibility_ref":reference,"decision_ref":hash(b"approved"),"reviewed_at":now-1,"expires_at":now+120,"receipts":receipts})).unwrap();
    fs::write(root.path().join("approval.json"), &decision).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_verify-vault-evidence"))
        .env(
            "OPENPROFILER_APPROVAL_SHA256",
            if fault == "untrusted" {
                hash(b"no")
            } else {
                hash(&decision)
            },
        )
        .env(
            "OPENPROFILER_VAULT_REVISION",
            if fault == "wrong_build" {
                "d".repeat(40)
            } else {
                revision
            },
        )
        .arg("--require-live")
        .arg("--evidence")
        .arg(root.path())
        .arg("--record")
        .arg(&file)
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&output.stderr).contains("canary"));
    let updated = fs::read_to_string(file).unwrap();
    assert_eq!(
        output.status.success(),
        !updated.contains("Pending live qualification.")
    );
    output.status.success()
}

#[test]
fn only_a_reviewed_coherent_matrix_can_be_recorded() {
    assert!(proof(""));
    for fault in [
        "missing",
        "mixed",
        "synthetic",
        "stale",
        "role",
        "bad_engine",
        "replay",
        "unknown",
        "denied",
        "other_run",
        "untrusted",
        "wrong_build",
    ] {
        assert!(!proof(fault), "accepted {fault}");
    }
}
