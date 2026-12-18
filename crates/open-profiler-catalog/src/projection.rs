//! Complete human access input for the existing 002 publisher.
//! This module cannot publish status or make launch decisions.
use super::{Catalog, Error, Grants};
use std::collections::BTreeSet;

/// Trusted authorization input. Visibility by itself confers no right to use.
pub struct Assignment {
    pub visibility: Grants,
    pub use_profiles: BTreeSet<String>,
}
pub struct Publication {
    pub company: String,
    pub generation: i64,
    pub expires_at: i64,
    /// All currently linked users, not a delta. An empty list explicitly withdraws them.
    pub assignments: Vec<Assignment>,
}
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct AccountAccess {
    pub subject: String,
    pub client_id: String,
    pub provider: String,
    pub account_ref: String,
    pub use_account: bool,
}
#[derive(Debug)]
pub struct CatalogProjection {
    company: String,
    generation: i64,
    expires_at: i64,
    access: Vec<AccountAccess>,
}
impl CatalogProjection {
    pub fn company(&self) -> &str {
        &self.company
    }
    pub fn generation(&self) -> i64 {
        self.generation
    }
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }
    pub fn access(&self) -> &[AccountAccess] {
        &self.access
    }
}
impl Catalog {
    /// The publisher supplies the last committed generation and one full, fresh
    /// snapshot. Reject ambiguous links rather than unioning two GitHub identities.
    pub fn project(
        &self,
        last: i64,
        snapshot: Publication,
        now: i64,
    ) -> Result<CatalogProjection, Error> {
        if snapshot.company != self.source.company
            || last < 0
            || snapshot.generation <= last
            || snapshot.expires_at <= now
            || snapshot.expires_at > now.saturating_add(86400)
            || snapshot.assignments.len() > 8000
        {
            return Err(Error::Projection);
        }
        let mut actors = BTreeSet::new();
        let mut expires_at = snapshot.expires_at;
        let mut rows = std::collections::BTreeMap::new();
        for assignment in snapshot.assignments {
            let who = assignment.visibility.principal.clone();
            let g = self.authorize(&who, || Ok(assignment.visibility), now)?;
            if g.generation != snapshot.generation as u64
                || !assignment.use_profiles.is_subset(&g.profile_ids)
                || !actors.insert((who.subject.clone(), who.client_id.clone()))
            {
                return Err(Error::Projection);
            }
            expires_at = expires_at.min(g.expires_at);
            for id in g.profile_ids {
                let p = self.profiles.get(&id).ok_or(Error::Projection)?;
                let key = (
                    who.subject.clone(),
                    who.client_id.clone(),
                    p.provider.clone(),
                    p.account_ref.clone(),
                );
                *rows.entry(key).or_insert(false) |= assignment.use_profiles.contains(&id);
                if rows.len() > 8000 {
                    return Err(Error::Projection);
                }
            }
        }
        let access = rows
            .into_iter()
            .map(
                |((subject, client_id, provider, account_ref), use_account)| AccountAccess {
                    subject,
                    client_id,
                    provider,
                    account_ref,
                    use_account,
                },
            )
            .collect();
        Ok(CatalogProjection {
            company: snapshot.company,
            generation: snapshot.generation,
            expires_at,
            access,
        })
    }
}
