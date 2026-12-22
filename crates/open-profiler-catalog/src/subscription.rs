//! Interactive verification only. Never select a profile or reuse the desktop's home.
//! The UI receives a closed plan name, never CLI output, tokens, or a login URL.
use serde_json::{json, Value};
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const FAILED: &str =
    "Could not verify the subscription. Check the selected login, plan and installed CLI.";
const WRONG: &str="The provider signed in a different account. Choose the requested account in your browser and try again.";
type Check<T> = Result<T, &'static str>;

fn cli(provider: &str) -> Check<PathBuf> {
    let name = format!("{}{}", provider, env::consts::EXE_SUFFIX);
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|path| path.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .ok_or("Install the provider's native CLI and restart openProfiler to sign in.")
}

fn command(program: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "LANG",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    for key in [
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "TMPDIR",
        "TEMP",
        "TMP",
        "LOCALAPPDATA",
        "APPDATA",
    ] {
        cmd.env(key, home);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn wait(child: &mut Child, stop: &AtomicBool, deadline: Instant) -> Check<()> {
    while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(s)) => return if s.success() { Ok(()) } else { Err(FAILED) },
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("Subscription check cancelled or timed out. You can sign in again.")
}

fn checked(provider: &str, email: &str, account: &Value, usage: &Value) -> Check<&'static str> {
    if !account["email"]
        .as_str()
        .is_some_and(|e| e.eq_ignore_ascii_case(email))
    {
        return Err(WRONG);
    }
    let plan = match provider {
        "codex"
            if account["type"] == "chatgpt"
                && account["planType"] == usage["planType"]
                && (usage["primary"].is_object() || usage["secondary"].is_object()) =>
        {
            &account["planType"]
        }
        "claude" if account["loggedIn"] == true && account["authMethod"] == "claude.ai" => {
            &account["subscriptionType"]
        }
        _ => return Err(FAILED),
    };
    match (provider, plan.as_str()) {
        ("codex", Some("plus")) => Ok("Plus"),
        ("codex", Some("business" | "self_serve_business_prolite")) => Ok("Business"),
        ("claude", Some("max")) => Ok("Max"),
        (_, Some("team")) => Ok("Team"),
        (_, Some("pro")) => Ok("Pro"),
        (_, Some("enterprise")) => Ok("Enterprise"),
        _ => Err(FAILED),
    }
}

fn codex_identity(child: &mut Child, email: &str, stop: &AtomicBool) -> Check<&'static str> {
    let mut input = child.stdin.take().ok_or(FAILED)?;
    let output = child.stdout.take().ok_or(FAILED)?;
    let (tx, rx) = mpsc::sync_channel(4);
    thread::spawn(move || {
        for line in BufReader::new(output.take(2 * 1024 * 1024))
            .lines()
            .take(256)
        {
            let Some(msg) = line
                .ok()
                .and_then(|line| serde_json::from_str::<Value>(&line).ok())
            else {
                break;
            };
            if msg.get("id").is_some() && tx.send(msg).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut call = |id: u8, method: &str, params: Value| -> Check<Value> {
        if id == 2 {
            writeln!(input, "{}", json!({"method":"initialized","params":{}}))
                .map_err(|_| FAILED)?;
        }
        writeln!(
            input,
            "{}",
            json!({"id":id,"method":method,"params":params})
        )
        .map_err(|_| FAILED)?;
        loop {
            if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
                return Err(FAILED);
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(mut msg) if msg["id"] == id && msg["result"].is_object() => {
                    return Ok(msg["result"].take())
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => return Err(FAILED),
            }
        }
    };
    call(
        1,
        "initialize",
        json!({"clientInfo":{"name":"openprofiler","version":"1"}}),
    )?;
    let identity = call(2, "account/read", json!({"refreshToken":true}))?;
    let usage = call(3, "account/rateLimits/read", json!({}))?;
    checked("codex", email, &identity["account"], &usage["rateLimits"])
}

fn run(
    program: &Path,
    provider: &str,
    email: &str,
    home: &Path,
    stop: &AtomicBool,
) -> Check<&'static str> {
    if stop.load(Ordering::Relaxed) {
        return Err(FAILED);
    }
    let make = || {
        let mut cmd = command(program, home);
        if provider == "codex" {
            cmd.args([
                "-c",
                "forced_login_method=\"chatgpt\"",
                "-c",
                "cli_auth_credentials_store=\"file\"",
            ]);
        }
        cmd
    };
    let mut login = make();
    if provider == "codex" {
        login.arg("login");
    } else {
        login.args(["auth", "login", "--email", email]);
    }
    let mut child = login.spawn().map_err(|_| FAILED)?;
    wait(&mut child, stop, Instant::now() + Duration::from_secs(300))?;
    if provider == "codex" {
        let mut child = make()
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| FAILED)?;
        let result = codex_identity(&mut child, email, stop);
        // This is the verifier we just spawned. Never locate or stop a desktop process.
        let _ = child.kill();
        let _ = child.wait();
        result
    } else {
        let mut child = make()
            .args(["auth", "status", "--json"])
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| FAILED)?;
        let output = child.stdout.take().ok_or(FAILED)?;
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let _ = tx.send(serde_json::from_reader::<_, Value>(output.take(65536)));
        });
        wait(&mut child, stop, Instant::now() + Duration::from_secs(30))?;
        let identity = rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| FAILED)?
            .map_err(|_| FAILED)?;
        checked("claude", email, &identity, &Value::Null)
    }
}

pub fn verify(provider: &str, email: &str, stop: &AtomicBool) -> Check<&'static str> {
    if !super::setup::valid_claim(provider, "subscription", "qa", "desktop", email) {
        return Err(FAILED);
    }
    if cfg!(target_os = "macos") {
        return Err("Isolated CLI sign-in requires Windows or Linux.");
    }
    let program = cli(provider)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("openprofiler-verify-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let temp = builder.tempdir().map_err(|_| FAILED)?;
    let result = run(&program, provider, email, temp.path(), stop);
    temp.close().map_err(|_|"Temporary profile cleanup could not be confirmed. Check the temporary folder before retrying.")?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_wrong_or_unconfirmed_accounts() {
        let email = "qa@example.invalid";
        let account = json!({"email":email,"type":"chatgpt","planType":"plus"});
        let usage = json!({"planType":"plus","primary":{}});
        assert_eq!(checked("codex", email, &account, &usage), Ok("Plus"));
        assert_eq!(
            checked("codex", "other@example.invalid", &account, &usage),
            Err(WRONG)
        );
        assert!(checked(
            "codex",
            email,
            &account,
            &json!({"planType":"free","secondary":{}})
        )
        .is_err());
        let mut claude = json!({"loggedIn":true,"email":email,"authMethod":"claude.ai","subscriptionType":"max"});
        assert_eq!(checked("claude", email, &claude, &Value::Null), Ok("Max"));
        claude["authMethod"] = json!("api_key");
        assert!(checked("claude", email, &claude, &Value::Null).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn isolated_cli_protocol_and_cleanup() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("fixture");
        std::fs::write(&file,r#"#!/bin/sh
set -eu
test "$HOME" = "$PWD" && test "$HOME" = "$CODEX_HOME" && test "$HOME" = "$CLAUDE_CONFIG_DIR" || exit 1
test -z "${OPENAI_API_KEY:-}${ANTHROPIC_API_KEY:-}" || exit 2
case "$*" in
 *login*) case "$*" in *app-server) ;; *) touch "$HOME/signed"; exit 0;; esac ;;
esac
test -f "$HOME/signed"
if [ "$1" = auth ]; then
 echo '{"loggedIn":true,"authMethod":"claude.ai","email":"me@example.invalid","subscriptionType":"team"}'
else
 read -r request; echo '{"id":1,"result":{}}'
 read -r notice
 read -r request; echo '{"id":2,"result":{"account":{"type":"chatgpt","email":"me@example.invalid","planType":"plus"}}}'
 read -r request; echo '{"id":3,"result":{"rateLimits":{"primary":{},"planType":"plus"}}}'
fi
"#).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        let unused = tempfile::tempdir().unwrap();
        assert!(run(
            &file,
            "codex",
            "me@example.invalid",
            unused.path(),
            &AtomicBool::new(true)
        )
        .is_err());
        assert!(!unused.path().join("signed").exists());
        for (provider, plan) in [("claude", "Team"), ("codex", "Plus")] {
            let home = tempfile::tempdir().unwrap();
            assert_eq!(
                run(
                    &file,
                    provider,
                    "me@example.invalid",
                    home.path(),
                    &AtomicBool::new(false)
                ),
                Ok(plan)
            );
            home.close().unwrap();
        }
    }
}
