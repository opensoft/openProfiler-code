mod support;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use support::*;

#[test]
fn cli_cancellation_changed_receipts_and_retry_preserve_personal_state() {
    let home = tempfile::tempdir().unwrap();
    let cfg = home.path().join(".config");
    fs::create_dir_all(cfg.join("openbenches")).unwrap();
    let personal = cfg.join("openbenches/claude-profiles.json");
    let data = br#"{"version":1,"profiles":[{"name":"personal"}]}"#;
    fs::write(&personal, data).unwrap();
    let target = cfg.join("openprofiler-managed-v1.json");
    let c = catalog("red");
    let who = actor();
    let p = c.get(&who, || Ok(grant("red")), "alpha", 100).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let request = json!({"company":"red","profiles":[p],"request_id":"request-1","revision":"a".repeat(64),"expires_at":now+290});
    for case in ["cancel", "mismatch", "race", "accepted", "repeat"] {
        let mut process = Command::new(env!("CARGO_BIN_EXE_openprofiler-catalog-local"));
        for name in [
            "CLAUDE_PROFILES_HOME",
            "CODEX_PROFILES_HOME",
            "CHATGPT_PROFILES_HOME",
            "CLAUDE_PROFILES_MANIFEST",
            "CODEX_PROFILES_MANIFEST",
            "CHATGPT_PROFILES_MANIFEST",
        ] {
            process.env_remove(name);
        }
        let mut child = process
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", &cfg)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        writeln!(input, "{request}").unwrap();
        let actions: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
        assert_eq!(
            actions["changes"][0]["action"],
            if case == "repeat" { "unchanged" } else { "add" }
        );
        let mut applied = request.clone();
        if case == "mismatch" {
            applied["company"] = "other".into();
        }
        if case == "race" {
            fs::write(
                &personal,
                br#"{"version":1,"profiles":[{"name":"primary"}]}"#,
            )
            .unwrap();
        }
        if case != "cancel" {
            writeln!(input, "{applied}").unwrap();
        }
        drop(input);
        let status = child.wait().unwrap();
        assert_eq!(status.success(), !matches!(case, "mismatch" | "race"));
        if matches!(case, "accepted" | "repeat") {
            let response: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
            assert_eq!(
                response["items"][0]["outcome"],
                if case == "repeat" {
                    "unchanged"
                } else {
                    "credential_pending"
                }
            );
            assert!(!fs::read_to_string(&target).unwrap().contains(HIDDEN));
        } else {
            assert!(!target.exists());
        }
        if case == "race" {
            fs::write(&personal, data).unwrap();
        }
        assert_eq!(fs::read(&personal).unwrap(), data);
    }
}

// Stop the actual importer inside its second write, before any destructor runs.
#[cfg(target_os = "linux")]
#[test]
fn fatal_write_keeps_the_first_record_and_leaves_no_partial_on_retry() {
    use rustix::process::{prlimit, Pid, Resource, Rlimit, Signal};
    use std::{os::unix::process::ExitStatusExt, path::Path};

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let profiles = document("red")["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["profile_id"] != "hidden")
        .cloned()
        .collect::<Vec<_>>();
    let request = json!({"company":"red","profiles":profiles,"request_id":"test-1",
        "revision":"a".repeat(64),"expires_at":now+290});
    let import = |home: &Path, cap: Option<u64>| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_openprofiler-catalog-local"))
            .env_clear()
            .env("HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        writeln!(input, "{request}").unwrap();
        let preview: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
        assert_eq!(preview["changes"].as_array().unwrap().len(), 2);
        if let Some(limit) = cap {
            let pid = Some(Pid::from_child(&child));
            for (resource, n) in [(Resource::Core, 0), (Resource::Fsize, limit)] {
                prlimit(
                    pid,
                    resource,
                    Rlimit {
                        current: Some(n),
                        maximum: Some(n),
                    },
                )
                .unwrap();
            }
        }
        writeln!(input, "{request}").unwrap();
        drop(input);
        let status = child.wait().unwrap();
        if cap.is_some() {
            assert_eq!(status.signal(), Some(Signal::XFSZ.as_raw()));
        } else {
            assert!(status.success());
            let report: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
            assert_eq!(report["interrupted"], false);
        }
    };
    let control = tempfile::tempdir().unwrap();
    import(control.path(), None);
    let target = ".config/openprofiler-managed-v1.json";
    let expected = fs::read(control.path().join(target)).unwrap();
    let trial = tempfile::tempdir().unwrap();
    let config = trial.path().join(".config");
    fs::create_dir(&config).unwrap();
    let unrelated = config.join(".tmp-unrelated");
    fs::write(&unrelated, b"keep").unwrap();
    import(trial.path(), Some(expected.len() as u64 - 1));
    let saved: Value =
        serde_json::from_slice(&fs::read(trial.path().join(target)).unwrap()).unwrap();
    assert_eq!(saved["records"].as_array().unwrap().len(), 1);
    for _ in 0..3 {
        import(trial.path(), None);
        assert_eq!(fs::read(trial.path().join(target)).unwrap(), expected);
        assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
        assert_eq!(fs::read_dir(&config).unwrap().count(), 2);
    }
}
