use super::{authorized, model, snapshot_value, AnyRow, Engine, Fault, Principal, Store};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub request_id: Uuid,
    pub provider: String,
    pub account_mode: String,
    pub declared_identity: String,
    pub environment: String,
    pub intended_use: String,
}

impl Submission {
    pub fn valid(&self) -> bool {
        !self.request_id.is_nil()
            && opensoft_open_profiler_catalog::setup::valid_claim(
                &self.provider,
                &self.account_mode,
                &self.environment,
                &self.intended_use,
                &self.declared_identity,
            )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub review_id: Uuid,
    pub expected_revision: i64,
    pub decision: String,
    pub reason_code: Option<String>,
    pub identity_evidence_ref: Option<String>,
    pub ownership_evidence_ref: Option<String>,
    pub entitlement_evidence_ref: Option<String>,
}

impl Review {
    pub fn valid(&self) -> bool {
        !self.review_id.is_nil()
            && self.expected_revision == 1
            && matches!(self.decision.as_str(), "approved" | "rejected")
            && [
                &self.identity_evidence_ref,
                &self.ownership_evidence_ref,
                &self.entitlement_evidence_ref,
            ]
            .iter()
            .all(|v| v.as_deref().is_none_or(model::key))
            && (self.decision != "approved"
                || (self.identity_evidence_ref.is_some()
                    && self.ownership_evidence_ref.is_some()
                    && self.entitlement_evidence_ref.is_some()))
            && matches!(
                (self.decision.as_str(), self.reason_code.as_deref()),
                ("approved", None)
                    | (
                        "rejected",
                        Some(
                            "identity_unverified"
                                | "ownership_unverified"
                                | "plan_unverified"
                                | "other"
                        )
                    )
            )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SetupRecord {
    pub company_id: String,
    pub submission: Submission,
    pub requester: String,
    pub revision: i64,
    pub state: String,
    pub review: Option<Review>,
    pub reviewer: Option<String>,
    pub created_at: i64,
    pub reviewed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registration: Option<registration::Progress>,
}

fn decode_record(row: &AnyRow, company: &str, id: Uuid) -> Result<SetupRecord, Fault> {
    let record: SetupRecord =
        serde_json::from_str(&snapshot_value(row)?).map_err(|_| Fault::Unavailable)?;
    if record.company_id != company
        || record.submission.request_id != id
        || record.requester != row.try_get::<String, _>("requester")?
        || record.revision != row.try_get::<i64, _>("revision")?
        || !matches!(
            (
                record.state.as_str(),
                record.revision,
                record.review.is_some()
            ),
            ("pending", 1, false) | ("approved" | "rejected", 2, true)
        )
    {
        return Err(Fault::Unavailable);
    }
    Ok(record)
}

impl Store {
    pub async fn create_setup(
        &self,
        company: &str,
        actor: &Principal,
        submission: Submission,
    ) -> Result<SetupRecord, Fault> {
        if !model::key(company) || !submission.valid() {
            return Err(Fault::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        self.check_writer(&mut tx).await?;
        let lock = match self.engine {
            Engine::Postgres => "SELECT expires_at,snapshot FROM company_projection WHERE company_id=? FOR SHARE",
            _ => "SELECT expires_at,snapshot FROM company_projection WHERE company_id=? LOCK IN SHARE MODE",
        };
        let projection = sqlx::query(&self.sql(lock))
            .bind(company)
            .fetch_optional(&mut *tx)
            .await?;
        authorized(projection.as_ref(), actor)?;
        let id = submission.request_id.to_string();
        let fingerprint = actor.fingerprint();
        let record = SetupRecord {
            company_id: company.into(),
            submission,
            requester: fingerprint.clone(),
            revision: 1,
            state: "pending".into(),
            review: None,
            reviewer: None,
            created_at: model::now(),
            reviewed_at: None,
            registration: None,
        };
        let snapshot = serde_json::to_string(&record).map_err(|_| Fault::Unavailable)?;
        let insert = match self.engine {
            Engine::Postgres => "INSERT INTO company_setup_request VALUES($1,$2,$3,1,$4) ON CONFLICT(company_id,request_id) DO NOTHING",
            _ => "INSERT INTO company_setup_request VALUES(?,?,?,1,?) ON DUPLICATE KEY UPDATE request_id=request_id",
        };
        sqlx::query(insert)
            .bind(company)
            .bind(&id)
            .bind(&fingerprint)
            .bind(snapshot)
            .execute(&mut *tx)
            .await?;
        let query = self.sql(
            "SELECT requester,revision,snapshot FROM company_setup_request WHERE company_id=? AND request_id=?",
        );
        let saved = sqlx::query(&query)
            .bind(company)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let saved = decode_record(&saved, company, record.submission.request_id)?;
        if saved.requester != fingerprint || saved.submission != record.submission {
            return Err(Fault::Conflict);
        }
        tx.commit().await?;
        Ok(saved)
    }

    pub async fn setup(
        &self,
        company: &str,
        id: Uuid,
        actor: &Principal,
        reviewer: bool,
    ) -> Result<SetupRecord, Fault> {
        if !model::key(company) {
            return Err(Fault::Invalid);
        }
        let mut conn = self.pool.acquire().await?;
        self.check_writer(&mut conn).await?;
        let query =
            self.sql("SELECT expires_at,snapshot FROM company_projection WHERE company_id=?");
        let projection = sqlx::query(&query)
            .bind(company)
            .fetch_optional(&mut *conn)
            .await?;
        authorized(projection.as_ref(), actor)?;
        let query = self.sql(
            "SELECT requester,revision,snapshot FROM company_setup_request WHERE company_id=? AND request_id=?",
        );
        let snapshot = sqlx::query(&query)
            .bind(company)
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
        let record = decode_record(&snapshot.ok_or(Fault::NotFound)?, company, id)?;
        if record.requester != actor.fingerprint() && !reviewer {
            return Err(Fault::NotFound);
        }
        Ok(record)
    }

    pub async fn review_setup(
        &self,
        company: &str,
        id: Uuid,
        actor: &Principal,
        review: Review,
    ) -> Result<SetupRecord, Fault> {
        if !model::key(company) || !review.valid() {
            return Err(Fault::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        self.check_writer(&mut tx).await?;
        let query = self.sql(
            "SELECT expires_at,snapshot FROM company_projection WHERE company_id=? FOR UPDATE",
        );
        let projection = sqlx::query(&query)
            .bind(company)
            .fetch_optional(&mut *tx)
            .await?;
        let scope = authorized(projection.as_ref(), actor)?;
        let query = self.sql(
            "SELECT requester,revision,snapshot FROM company_setup_request WHERE company_id=? AND request_id=? FOR UPDATE",
        );
        let snapshot = sqlx::query(&query)
            .bind(company)
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await?;
        let mut record = decode_record(&snapshot.ok_or(Fault::NotFound)?, company, id)?;
        if !scope
            .members
            .iter()
            .any(|p| p.fingerprint() == record.requester && p.subject != actor.subject)
        {
            return Err(Fault::Action);
        }
        if record.revision != review.expected_revision {
            if record.reviewer.as_deref() == Some(&actor.fingerprint())
                && record.review.as_ref() == Some(&review)
            {
                tx.commit().await?;
                return Ok(record);
            }
            return Err(Fault::SetupStale);
        }
        record.state = review.decision.clone();
        record.revision = 2;
        record.reviewer = Some(actor.fingerprint());
        record.review = Some(review);
        record.reviewed_at = Some(model::now());
        let query = self.sql(
            "UPDATE company_setup_request SET revision=?,snapshot=? WHERE company_id=? AND request_id=?",
        );
        sqlx::query(&query)
            .bind(record.revision)
            .bind(serde_json::to_string(&record).map_err(|_| Fault::Unavailable)?)
            .bind(company)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(record)
    }
}

pub mod registration;

impl SetupRecord {
    // Keep the original v1 reply closed. Even a successful retry must never disclose
    // a published reference after the caller loses its grant.
    pub(crate) fn legacy(mut self) -> Self {
        self.registration = None;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_input_rejects_control_characters_and_unverified_approval() {
        let mut item = Submission {
            request_id: Uuid::new_v4(),
            provider: "zai".into(),
            account_mode: "standard_api".into(),
            declared_identity: "account@example.invalid".into(),
            environment: "qa".into(),
            intended_use: "omniroute_qa".into(),
        };
        assert!(item.valid());
        item.intended_use = "bad\nvalue".into();
        assert!(!item.valid());
        let review = Review {
            review_id: Uuid::new_v4(),
            expected_revision: 1,
            decision: "approved".into(),
            reason_code: None,
            identity_evidence_ref: None,
            ownership_evidence_ref: None,
            entitlement_evidence_ref: None,
        };
        assert!(!review.valid());
    }
}
