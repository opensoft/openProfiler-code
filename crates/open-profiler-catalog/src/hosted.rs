//! Local planning for the metadata returned by an authenticated T015 client.
//! Never interpret a local file or this helper's output as launch authority.
use super::{identity, review::LocalPlan, Change, Error, LocalStore, Profile, Report};
use serde::Deserialize;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostedSelection {
    company: String,
    revision: String,
    profiles: Vec<Profile>,
    request_id: String,
    expires_at: i64,
}

pub struct HostedReview {
    selected: HostedSelection,
    plan: LocalPlan,
}

impl HostedSelection {
    /// The remote review reference stays with the HTTP client.
    pub fn review(self, local: &LocalStore, now: i64) -> Result<HostedReview, Error> {
        if !identity::key(&self.company)
            || !identity::key(&self.request_id)
            || self.revision.len() != 64
            || !self.revision.bytes().all(|c| c.is_ascii_hexdigit())
            || !(1..=100).contains(&self.profiles.len())
            || self.expires_at <= now
            || self.expires_at > now.saturating_add(300)
        {
            return Err(Error::ReviewChanged);
        }
        identity::validate(&self.profiles)?;
        let plan = LocalPlan::prepare(local, &self.company, self.profiles.clone())?;
        Ok(HostedReview {
            selected: self,
            plan,
        })
    }
}

impl HostedReview {
    pub fn changes(&self) -> &[Change] {
        &self.plan.changes
    }
    /// Consume the review only after the client has reauthorized the exact
    /// selection through /apply. Recheck local state before each replacement.
    pub fn commit(
        self,
        applied: HostedSelection,
        clock: impl Fn() -> i64,
    ) -> Result<Report, Error> {
        if applied != self.selected {
            return Err(Error::ReviewChanged);
        }
        self.plan.commit(&self.selected.company, || {
            if clock() >= self.selected.expires_at {
                Err(Error::ReviewChanged)
            } else {
                Ok(())
            }
        })
    }
}
