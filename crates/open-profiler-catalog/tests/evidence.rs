use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn hash(b: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(b))
}

fn bundle(dir: &Path, case: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let revision = "a".repeat(40);
    let mut sums = vec![];
    for n in 1..=2 {
        let id = hash(format!("scope-{n}"));
        let set = [hash("a"), hash("b")];
        let mut row = json!({
        "version":1,"mode":"live","revision":revision,"compatibility_ref":hash("compat"),
        "company_ref":id,"subject_ref":hash(format!("subject-{n}")),"observed_at":now-20,
        "source_revision":hash(format!("catalog-{n}")),"reviewed_mapping":hash("mapping"),
        "baseline":set,"visible":[set[1],set[0]],"applied":set,
        "manifests":{"before":hash("before"),"cancelled":hash("before"),"after":hash("applied"),"retry_one":hash("applied"),
        "retry_two":hash("applied"),"restored":hash("before"),"personal_before":hash("personal"),"personal_after":hash("personal"),"personal_restored":hash("personal")},
        "controls":{"hidden_absent_equal":true,"stale_preview_denied":true,"conflict_preserved":true,"interrupted_resume":true,
        "withdrawal_denied":true,"reactivation_denied":true,"unavailable_denied":true,"personal_offline":true,
        "protected_view_cleared":true,"credentials_pending":true,"markers_retained":true,"rollback_verified":true}
        });
        if n == 2 {
            match case {
                "mixed" => row["revision"] = "b".repeat(40).into(),
                "synthetic" => row["mode"] = "synthetic".into(),
                "wrong_release" => row["compatibility_ref"] = hash("another").into(),
                "stale" => row["observed_at"] = (now - 86401).into(),
                "same_company" => row["company_ref"] = hash("scope-1").into(),
                "same_person" => row["subject_ref"] = hash("subject-1").into(),
                "missing_id" => row["visible"] = json!([set[0]]),
                "duplicate" => row["baseline"] = json!([set[0], set[0]]),
                "personal" => row["manifests"]["personal_after"] = hash("changed").into(),
                "rollback" => row["manifests"]["restored"] = hash("wrong").into(),
                "drift" => row["applied"] = json!([hash("a"), hash("c")]),
                "failed" => row["controls"]["withdrawal_denied"] = false.into(),
                "leak" => row["token"] = "PRIVATE-CANARY".into(),
                _ => {}
            }
        }
        let bytes = serde_json::to_vec(&row).unwrap();
        sums.push(hash(&bytes));
        if case != "missing" || n != 2 {
            fs::write(dir.join(format!("company-{n}.json")), bytes).unwrap();
        }
    }
    let mut doc = json!({"version":1,"mode":"live","revision":revision,"compatibility_ref":hash("compat"),
 "decision_ref":hash("approval"),"reviewed_at":now-10,"expires_at":now+500,"receipts":sums});
    if case == "expired" {
        doc["expires_at"] = (now - 1).into();
    }
    let approval = serde_json::to_vec(&doc).unwrap();
    fs::write(dir.join("approval.json"), &approval).unwrap();
    if case == "tamper" {
        fs::write(dir.join("company-1.json"), b"{}").unwrap();
    }
    if case == "anchor" {
        hash("another")
    } else {
        hash(approval)
    }
}

fn verify(root: &Path, anchor: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_verify-catalog-evidence"))
        .args(["--require-live", "--evidence"])
        .arg(root)
        .arg("--record")
        .arg(root.join("qualification.md"))
        .env("OPENPROFILER_APPROVAL_SHA256", anchor)
        .output()
        .unwrap()
}
fn template(root: &Path) -> String {
    let before = include_str!("../qualification.md")
        .split_once("<!-- verified catalog decision -->")
        .unwrap()
        .0;
    let data =
        format!("{before}<!-- verified catalog decision -->\n\nPending live qualification.\n");
    fs::write(root.join("qualification.md"), &data).unwrap();
    data
}
#[test]
fn corrupted_incomplete_or_unapproved_evidence_never_changes_the_record() {
    for case in [
        "mixed",
        "missing",
        "synthetic",
        "wrong_release",
        "stale",
        "same_company",
        "same_person",
        "missing_id",
        "duplicate",
        "personal",
        "rollback",
        "drift",
        "failed",
        "leak",
        "expired",
        "tamper",
        "anchor",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let before = template(root);
        let out = verify(root, &bundle(root, case));
        assert!(!out.status.success(), "{case}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE-CANARY"));
        assert!(out.stdout.is_empty());
        assert_eq!(
            fs::read_to_string(root.join("qualification.md")).unwrap(),
            before
        );
    }
}
#[test]
fn controlled_fixture_checks_the_positive_path_only_in_temporary_storage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    template(root);
    let anchor = bundle(root, "valid");
    for _ in 0..2 {
        assert!(verify(root, &anchor).status.success());
        let record = fs::read_to_string(root.join("qualification.md")).unwrap();
        assert!(record.contains(&hash("approval")));
        assert!(!record.contains(&hash("subject-1")));
        assert!(!record.contains(&hash("scope-2")));
    }
}
