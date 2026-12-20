use crate::{Account, Admission, Error, OperationKind, Principal, Verdict};
use serde::Deserialize;
use uuid::Uuid;

/// Closed 002 admission response. The actor comes from the authenticated adapter,
/// never from JSON. A caller-supplied decision or display label grants nothing.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusReply {
    account: StatusAccount,
    operation_id: Uuid,
    operation_kind: OperationKind,
    decision: Verdict,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusAccount {
    company_id: String,
    provider: String,
    account_ref: String,
    status: Status,
    revision: Option<String>,
    #[serde(rename = "display_name")]
    _display_name: Option<String>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Status {
    Active,
    Paused,
    Unknown,
}

/// Only a consistent active/allow response carries an admissible revision.
pub struct Decision {
    scope: Admission,
    revision: i64,
}

impl Decision {
    pub fn from_status(principal: Principal, reply: StatusReply) -> Result<Self, Error> {
        let account = reply.account;
        match (account.status, reply.decision) {
            (Status::Active, Verdict::Allow) => {}
            (Status::Paused, Verdict::Paused) | (Status::Unknown, Verdict::Unknown) => {
                return Err(Error::Denied)
            }
            _ => return Err(Error::Unavailable),
        }
        let revision = account
            .revision
            .as_deref()
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|&n| n > 0)
            .ok_or(Error::Unavailable)?;
        Ok(Self {
            scope: Admission {
                principal,
                company: account.company_id,
                account: Account {
                    provider: account.provider,
                    account_ref: account.account_ref,
                },
                operation_id: reply.operation_id,
                operation_kind: reply.operation_kind,
            },
            revision,
        })
    }

    pub(crate) fn verify(&self, operation: &Admission, floor: i64) -> Result<i64, Error> {
        if self.scope != *operation || self.revision < floor {
            return Err(Error::Denied);
        }
        Ok(self.revision)
    }
}
