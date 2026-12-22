//! A company-controlled read-only file, separate from account decisions and renewal.
use crate::{model, store::AccountPage};
use opensoft_open_profiler_catalog::usage::Usage;
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};
use tokio::io::AsyncReadExt;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    company_id: String,
    provider: String,
    account_ref: String,
    usage: Usage,
}

async fn read(path: &Path) -> Option<Vec<Reading>> {
    const MAX: u64 = 4 * 1024 * 1024;
    let file = tokio::fs::File::open(path).await.ok()?;
    let meta = file.metadata().await.ok()?;
    if !meta.is_file() || meta.len() > MAX {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX + 1).read_to_end(&mut buf).await.ok()?;
    if buf.len() as u64 > MAX {
        return None;
    }
    let entries: Vec<Reading> = serde_json::from_slice(&buf).ok()?;
    (entries.len() <= 4096).then_some(entries)
}

pub(super) async fn attach(page: &mut AccountPage, path: &Path) {
    if !page.accounts.iter().any(|a| a.can_manage) {
        return;
    }
    let Ok(Some(rows)) =
        tokio::time::timeout(std::time::Duration::from_millis(400), read(path)).await
    else {
        return;
    };
    let mut readings = BTreeMap::new();
    let now = model::now();
    for item in rows {
        if !model::key(&item.company_id)
            || !model::provider(&item.provider)
            || !model::key(&item.account_ref)
            || !item.usage.valid(now)
            || readings
                .insert(
                    (item.company_id, item.provider, item.account_ref),
                    item.usage,
                )
                .is_some()
        {
            return;
        }
    }
    for entry in page.accounts.iter_mut().filter(|item| item.can_manage) {
        let a = &entry.account;
        entry.usage = readings.remove(&(
            a.company_id.clone(),
            a.provider.clone(),
            a.account_ref.clone(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::Account, store::ListedAccount};
    use serde_json::json;
    #[tokio::test]
    async fn joins_only_current_manager_rows_and_ignores_untrusted_input() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let entry = |provider: &str, can_manage| ListedAccount {
            account: Account {
                company_id: "one".into(),
                provider: provider.into(),
                account_ref: "same".into(),
                status: "paused".into(),
                revision: Some("7".into()),
                display_name: None,
            },
            can_manage,
            usage: None,
        };
        let mut page = AccountPage {
            accounts: vec![
                entry("codex", true),
                entry("claude", true),
                entry("openai", false),
            ],
            next_cursor: None,
        };
        let row = |company: &str, provider: &str| json!({"company_id":company,"provider":provider,"account_ref":"same","usage":{"observed_at":model::now(),"credits":"0"}});
        let good = row("one", "codex");
        for invalid in [
            json!([good, good]),
            json!([good,{"unexpected":true}]),
            json!([row("two", "codex"), row("one", "openai")]),
        ] {
            std::fs::write(file.path(), invalid.to_string()).unwrap();
            attach(&mut page, file.path()).await;
            assert!(page.accounts.iter().all(|a| a.usage.is_none()));
        }
        std::fs::write(
            file.path(),
            json!([good, row("two", "claude"), row("one", "openai")]).to_string(),
        )
        .unwrap();
        attach(&mut page, file.path()).await;
        assert_eq!(
            page.accounts[0].usage.as_ref().unwrap().credits.as_deref(),
            Some("0")
        );
        assert_eq!(page.accounts[0].account.status, "paused");
        assert!(page.accounts[1..].iter().all(|a| a.usage.is_none()));
        assert!(serde_json::to_value(&page.accounts[2])
            .unwrap()
            .get("usage")
            .is_none());
    }
}
