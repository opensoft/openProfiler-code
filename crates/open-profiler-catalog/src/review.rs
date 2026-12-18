use super::{manifest::Action, Catalog, Error, Grants, LocalStore, Principal, Profile};
use std::collections::BTreeSet;

#[derive(Debug)]
pub struct Change {
    pub profile: Profile,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    CredentialPending,
    Unchanged,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub profile_id: String,
    pub outcome: Outcome,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub items: Vec<Receipt>,
    pub interrupted: Option<Error>,
}

/// A single-use, immutable review. Keep this on the trusted side of the
/// transport boundary. The caller may inspect changes but cannot edit them.
pub struct Review {
    who: Principal,
    source: super::Source,
    revision: String,
    generation: u64,
    grants: BTreeSet<String>,
    issued: i64,
    expires: i64,
    local: LocalStore,
    fingerprint: [u8; 32],
    original: Option<[u8; 32]>,
    changes: Vec<Change>,
    cancelled: bool,
    result: Option<(String, Report)>,
}

impl Catalog {
    pub fn preview(
        &self,
        who: &Principal,
        local: &LocalStore,
        ids: &[&str],
        refresh: impl FnOnce() -> Result<(Grants, i64), Error>,
    ) -> Result<Review, Error> {
        let (g, now) = refresh()?;
        let g = self.authorize(who, || Ok(g), now)?;
        let selected: BTreeSet<_> = ids.iter().copied().collect();
        if selected.is_empty() || selected.len() != ids.len() || selected.len() > 100 {
            return Err(Error::ReviewChanged);
        }
        let profiles = selected
            .into_iter()
            .map(|id| {
                if !g.profile_ids.contains(id) {
                    return Err(Error::NotFound);
                }
                self.profiles.get(id).cloned().ok_or(Error::NotFound)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let snapshot = local.snapshot(&profiles)?;
        let mut changes = Vec::new();
        for p in profiles {
            let action = snapshot.action(&self.source.company, &p, local.occupied(&p)?);
            changes.push(Change { profile: p, action });
        }
        Ok(Review {
            who: who.clone(),
            source: self.source.clone(),
            revision: self.revision.clone(),
            generation: g.generation,
            grants: g.profile_ids,
            issued: now,
            expires: g.expires_at.min(now.saturating_add(300)),
            local: local.clone(),
            fingerprint: snapshot.fingerprint,
            original: snapshot.original,
            changes,
            cancelled: false,
            result: None,
        })
    }
}

impl Review {
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.changes.clear();
        self.grants.clear();
        self.result = None;
    }

    fn check(
        &self,
        c: &Catalog,
        actor: &Principal,
        refresh: impl FnOnce() -> Result<(Grants, i64), Error>,
    ) -> Result<(), Error> {
        if self.cancelled {
            return Err(Error::Cancelled);
        }
        if actor != &self.who || c.source != self.source || c.revision != self.revision {
            return Err(Error::ReviewChanged);
        }
        let (g, now) = refresh()?;
        let g = c.authorize(actor, || Ok(g), now)?;
        if now < self.issued
            || now >= self.expires
            || g.generation != self.generation
            || g.profile_ids != self.grants
        {
            return Err(Error::ReviewChanged);
        }
        Ok(())
    }

    /// Replays of this review with the original ID return the receipt only.
    /// Resume a partial import by previewing again against the committed files.
    pub fn apply(
        &mut self,
        c: &Catalog,
        actor: &Principal,
        local: &LocalStore,
        request_id: &str,
        mut refresh: impl FnMut() -> Result<(Grants, i64), Error>,
    ) -> Result<Report, Error> {
        if local != &self.local || !super::identity::key(request_id) {
            return Err(Error::ReviewChanged);
        }
        self.check(c, actor, &mut refresh)?;
        if let Some((id, previous)) = &self.result {
            return if id == request_id {
                Ok(previous.clone())
            } else {
                Err(Error::ReviewChanged)
            };
        }
        let profiles: Vec<_> = self
            .changes
            .iter()
            .map(|item| item.profile.clone())
            .collect();
        let _guard = local.lock()?;
        let mut expected = self.original;
        let mut report = Report {
            items: Vec::new(),
            interrupted: None,
        };
        for change in &self.changes {
            let mut apply_one = || {
                self.check(c, actor, &mut refresh)?;
                let mut current = local.snapshot(&profiles)?;
                let p = &change.profile;
                if current.original != expected
                    || current.fingerprint != self.fingerprint
                    || current.action(&self.source.company, p, local.occupied(p)?) != change.action
                {
                    return Err(Error::ReviewChanged);
                }
                match change.action {
                    Action::Unchanged => Ok(Outcome::Unchanged),
                    Action::Conflict => Ok(Outcome::Conflict),
                    Action::Add | Action::Update => {
                        current.registry.install(&self.source.company, p);
                        expected = Some(local.write(&current.registry, expected)?);
                        Ok(Outcome::CredentialPending)
                    }
                }
            };
            match apply_one() {
                Ok(outcome) => report.items.push(Receipt {
                    profile_id: change.profile.profile_id.clone(),
                    outcome,
                }),
                Err(error) if report.items.is_empty() => return Err(error),
                Err(error) => {
                    report.interrupted = Some(error);
                    break;
                }
            }
        }
        self.result = Some((request_id.to_owned(), report.clone()));
        Ok(report)
    }
}
