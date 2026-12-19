//! Append-only dispositions. Hash every untrusted identifier before persistence.
use crate::{
    journal::{actor_ref, digest},
    Error, Journal, Principal,
};
use sqlx::Row;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub enum Action {
    View,
    Use,
    Publish,
    Reconcile,
    Audit,
    Invalid,
}
impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Use => "use",
            Self::View => "view",
            Self::Publish => "publish",
            Self::Reconcile => "reconcile",
            Self::Audit => "audit",
            Self::Invalid => "invalid",
        }
    }
}
pub struct Attempt {
    actor: String,
    company: String,
    binding: String,
    operation: Uuid,
    action: Action,
}
#[derive(serde::Serialize, Debug)]
pub struct Event {
    correlation_ref: String,
    occurred_at: i64,
    actor_ref: String,
    company_ref: String,
    binding_key: String,
    operation_ref: String,
    action_name: String,
    disposition: String,
    version_ref: String,
}
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Error::Denied => "denied",
            Error::Unavailable => "unavailable",
            Error::Conflict => "conflict",
            Error::Reauthenticate => "reauthenticate",
            Error::Provider => "provider_failure",
            Error::Invalid => "invalid_request",
            Error::Identity => "invalid_identity",
        }
    }
}
impl Attempt {
    pub fn new(
        actor: Option<&Principal>,
        company: &str,
        binding: &str,
        operation: Uuid,
        action: Action,
    ) -> Self {
        Self {
            actor: actor
                .map(actor_ref)
                .unwrap_or_else(|| "unauthenticated".into()),
            company: digest(&[company]),
            binding: digest(&[company, binding]),
            operation,
            action,
        }
    }
    pub fn outcome(&self, error: Option<Error>) -> Event {
        Event {
            correlation_ref: Uuid::new_v4().to_string(),
            occurred_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64,
            actor_ref: self.actor.clone(),
            company_ref: self.company.clone(),
            binding_key: self.binding.clone(),
            operation_ref: self.operation.to_string(),
            action_name: self.action.label().into(),
            disposition: error.map(Error::code).unwrap_or("allowed").into(),
            version_ref: String::new(),
        }
    }
}
impl Journal {
    pub async fn start(&self, t: &Attempt) -> Result<String, Error> {
        let mut event = t.outcome(None);
        event.disposition = "started".into();
        self.append(event).await
    }
    pub async fn record(
        &self,
        t: &Attempt,
        error: Option<Error>,
        version: Option<&str>,
    ) -> Result<String, Error> {
        let mut event = t.outcome(error);
        if let Some(v) = version {
            if v.len() != 32 || !v.bytes().all(|x| x.is_ascii_hexdigit()) {
                return Err(Error::Invalid);
            }
            event.version_ref = v.into();
        }
        self.append(event).await
    }
    async fn append(&self, e: Event) -> Result<String, Error> {
        let sql=self.sql("INSERT INTO op_vault_audit (correlation_ref,occurred_at,actor_ref,company_ref,binding_key,operation_ref,action_name,disposition,version_ref)
             VALUES (?,?,?,?,?,?,?,?,?)");
        sqlx::query(&sql)
            .bind(&e.correlation_ref)
            .bind(e.occurred_at)
            .bind(e.actor_ref)
            .bind(e.company_ref)
            .bind(e.binding_key)
            .bind(e.operation_ref)
            .bind(e.action_name)
            .bind(e.disposition)
            .bind(e.version_ref)
            .execute(&self.pool)
            .await?;
        Ok(e.correlation_ref)
    }
    /// Only call after checking the current maintain grant on this binding.
    pub async fn audit(&self, company: &str, binding: &str) -> Result<Vec<Event>, Error> {
        let sql = self.sql(
            "SELECT *
             FROM op_vault_audit
             WHERE binding_key=?
             ORDER BY occurred_at DESC,correlation_ref DESC LIMIT 100",
        );
        let rows = sqlx::query(&sql)
            .bind(digest(&[company, binding]))
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| {
                Ok(Event {
                    correlation_ref: r.try_get("correlation_ref")?,
                    occurred_at: r.try_get("occurred_at")?,
                    actor_ref: r.try_get("actor_ref")?,
                    company_ref: r.try_get("company_ref")?,
                    binding_key: r.try_get("binding_key")?,
                    operation_ref: r.try_get("operation_ref")?,
                    action_name: r.try_get("action_name")?,
                    disposition: r.try_get("disposition")?,
                    version_ref: r.try_get("version_ref")?,
                })
            })
            .collect()
    }
    pub(crate) async fn claim_use(&self, t: &Attempt, version: &str) -> Result<(), Error> {
        sqlx::query(
            &self.sql(
                "INSERT INTO op_vault_use (binding_key,operation_ref,version_ref) VALUES(?,?,?)",
            ),
        )
        .bind(&t.binding)
        .bind(t.operation.to_string())
        .bind(version)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
