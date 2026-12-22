//! Registration is a separate, publisher-controlled operation after independent review.
//! The setup snapshot and binding projection commit under the same company lock.
use super::{decode_record, Fault, Principal, SetupRecord, Store, Submission};
use crate::{
    model::{self, AccountKey, Projection},
    store::snapshot_value,
};
use opensoft_open_profiler_catalog::setup::RegistrationRequest;
use serde::{Deserialize, Serialize};
use sqlx::{any::AnyRow, AnyConnection, Row};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Progress {
    proposal: RegistrationRequest,
    published: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Link {
    review_id: Uuid,
    submission: Submission,
    account_ref: String,
    proposal: RegistrationRequest,
}

#[derive(Serialize)]
pub(crate) struct Ticket {
    company_id: String,
    submission: Submission,
    state: String,
    reason_code: Option<String>,
    proposal: Option<RegistrationRequest>,
    registered: bool,
    account_ref: Option<String>,
    created_at: i64,
}

impl Ticket {
    fn from_record(r: SetupRecord, scope: &Projection, actor: &Principal) -> Self {
        let reference = r.registration.as_ref().and_then(|p| p.published.clone());
        let provider = &r.submission.provider;
        let registered = reference.as_ref().is_some_and(|id| {
            scope
                .accounts
                .iter()
                .any(|a| a.account.provider == *provider && a.account.account_ref == *id)
        });
        let account_ref = reference.filter(|id| {
            registered
                && scope
                    .grant(actor, provider, id)
                    .is_some_and(|grant| grant.workload.is_none())
        });
        Self {
            company_id: r.company_id,
            submission: r.submission,
            state: r.state,
            reason_code: r.review.and_then(|v| v.reason_code),
            proposal: r.registration.map(|p| p.proposal),
            registered,
            account_ref,
            created_at: r.created_at,
        }
    }
}

impl Store {
    async fn registration_record(
        &self,
        db: &mut AnyConnection,
        company: &str,
        id: Uuid,
    ) -> Result<SetupRecord, Fault> {
        let row=sqlx::query(&self.sql("SELECT requester,revision,snapshot FROM company_setup_request WHERE company_id=? AND request_id=? FOR UPDATE"))
            .bind(company).bind(id.to_string()).fetch_optional(db).await?.ok_or(Fault::NotFound)?;
        decode_record(&row, company, id)
    }

    async fn save_registration(
        &self,
        db: &mut AnyConnection,
        r: &SetupRecord,
    ) -> Result<(), Fault> {
        sqlx::query(&self.sql("UPDATE company_setup_request SET snapshot=? WHERE company_id=? AND request_id=? AND revision=2"))
            .bind(serde_json::to_string(r).map_err(|_|Fault::Unavailable)?)
            .bind(&r.company_id).bind(r.submission.request_id.to_string()).execute(db).await?;
        Ok(())
    }

    pub(crate) async fn my_setups(
        &self,
        company: &str,
        actor: &Principal,
    ) -> Result<Vec<Ticket>, Fault> {
        if !model::key(company) {
            return Err(Fault::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        self.check_writer(&mut tx).await?;
        let scope = self.access_scope(&mut tx, company, actor, false).await?;
        // All engines store the closed setup record as JSON text.
        let order = match self.engine {
            super::Engine::Postgres => "(snapshot::jsonb->>'created_at')::bigint",
            _ => "CAST(JSON_VALUE(snapshot, '$.created_at') AS SIGNED)",
        };
        let query=format!("SELECT request_id,requester,revision,snapshot FROM company_setup_request WHERE company_id=? AND requester=? ORDER BY {order} DESC,request_id LIMIT 50");
        let rows = sqlx::query(&self.sql(&query))
            .bind(company)
            .bind(actor.fingerprint())
            .fetch_all(&mut *tx)
            .await?;
        let mut tickets = Vec::new();
        for row in rows {
            let id = Uuid::parse_str(&row.try_get::<String, _>("request_id")?)
                .map_err(|_| Fault::Unavailable)?;
            let r = decode_record(&row, company, id)?;
            if r.requester != actor.fingerprint() {
                return Err(Fault::Unavailable);
            }
            tickets.push(Ticket::from_record(r, &scope, actor));
        }
        tx.commit().await?;
        Ok(tickets)
    }

    pub(crate) async fn registration(
        &self,
        company: &str,
        actor: &Principal,
        id: Uuid,
        proposal: Option<RegistrationRequest>,
        reviewer: bool,
        access_manager: bool,
    ) -> Result<Ticket, Fault> {
        if !model::key(company) || id.is_nil() {
            return Err(Fault::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        self.check_writer(&mut tx).await?;
        let scope = self
            .access_scope(&mut tx, company, actor, proposal.is_some())
            .await?;
        let mut r = self.registration_record(&mut tx, company, id).await?;
        let mine = r.requester == actor.fingerprint();
        if !mine && (!reviewer || proposal.is_some()) {
            return Err(Fault::NotFound);
        }
        if let Some(proposal) = proposal {
            if !proposal.valid() {
                return Err(Fault::Invalid);
            }
            if r.state != "approved" || r.revision != 2 {
                return Err(Fault::SetupStale);
            }
            if let Some(old) = &r.registration {
                if old.proposal != proposal {
                    return Err(Fault::Conflict);
                }
            } else {
                // Reapply matrix visibility on the server. A guessed fingerprint is insufficient.
                for user in &proposal.users {
                    let target = scope
                        .members
                        .iter()
                        .find(|p| p.fingerprint() == user.target)
                        .ok_or(Fault::NotFound)?;
                    if scope
                        .grants
                        .iter()
                        .any(|g| g.principal == *target && g.workload.is_some())
                        || (target != actor
                            && !(access_manager
                                && scope.grants.iter().any(|g| {
                                    g.principal == *target
                                        && scope
                                            .grant(
                                                actor,
                                                &g.account.provider,
                                                &g.account.account_ref,
                                            )
                                            .is_some_and(model::Grant::can_manage)
                                })))
                    {
                        return Err(Fault::NotFound);
                    }
                }
                r.registration = Some(Progress {
                    proposal,
                    published: None,
                });
                self.save_registration(&mut tx, &r).await?;
            }
        }
        tx.commit().await?;
        Ok(Ticket::from_record(r, &scope, actor))
    }

    pub(crate) async fn link_registration(
        &self,
        db: &mut AnyConnection,
        company: &str,
        next: &Projection,
        link: Link,
        old: &AnyRow,
    ) -> Result<(), Fault> {
        let mut r = self
            .registration_record(db, company, link.submission.request_id)
            .await?;
        let progress = r.registration.as_mut().ok_or(Fault::SetupStale)?;
        if r.state != "approved"
            || r.revision != 2
            || link.submission != r.submission
            || r.review.as_ref().is_none_or(|v| {
                v.review_id != link.review_id || !v.valid() || v.decision != "approved"
            })
            || r.reviewer.as_ref().is_none_or(|who| who == &r.requester)
            || link.proposal != progress.proposal
        {
            return Err(Fault::SetupStale);
        }
        let key = AccountKey {
            provider: r.submission.provider.clone(),
            account_ref: link.account_ref,
        };
        if let Some(id) = &progress.published {
            // Only an exact retry of an already committed projection can succeed.
            return if id == &key.account_ref
                && next.generation == old.try_get::<i64, _>("generation")?
            {
                Ok(())
            } else {
                Err(Fault::Conflict)
            };
        }
        let current: Projection =
            serde_json::from_str(&snapshot_value(old)?).map_err(|_| Fault::Unavailable)?;
        if !current.valid(model::now())
            || !current
                .members
                .iter()
                .any(|p| p.fingerprint() == r.requester)
            || current.accounts.iter().any(|a| {
                a.account == key
                    || (a.account.provider == key.provider
                        && a.display_name
                            .as_ref()
                            .is_some_and(|name| name.eq_ignore_ascii_case(&link.proposal.label)))
            })
            || next.accounts.len() != current.accounts.len() + 1
            || !next.accounts.starts_with(&current.accounts)
            || next.accounts.last().is_none_or(|a| {
                a.account != key || a.display_name.as_ref() != Some(&link.proposal.label)
            })
            || next.expires_at != current.expires_at
            || next.members != current.members
            || !next.grants.starts_with(&current.grants)
            || next.generation <= current.generation
        {
            return Err(Fault::ProjectionConflict);
        }
        // A withdrawn registration may have an active decision in the durable store.
        // Refuse to reuse it or resurrect that decision as a new account.
        if sqlx::query(&self.sql("SELECT account_ref FROM company_account WHERE company_id=? AND provider=? AND account_ref=?"))
            .bind(company).bind(&key.provider).bind(&key.account_ref).fetch_optional(&mut *db).await?.is_some() {
            return Err(Fault::Conflict)
        }
        let added = &next.grants[current.grants.len()..];
        if added.len() != progress.proposal.users.len()
            || added.iter().any(|g| {
                g.account != key
                    || g.workload.is_some()
                    || g.manage
                    || !progress.proposal.users.iter().any(|u| {
                        u.target == g.principal.fingerprint() && u.use_account == g.use_account
                    })
            })
        {
            return Err(Fault::Action);
        }
        progress.published = Some(key.account_ref);
        self.save_registration(db, &r).await
    }
}
