use super::{
    identity, manifest::names, Assignment, Catalog, Error, Grants, LocalStore, Principal, Profile,
};

/// UI cache only. Never consult this view to authorize a managed operation.
#[derive(Default)]
pub struct ProtectedView(Option<Visible>);

struct Visible {
    company: String,
    who: Principal,
    expires_at: i64,
    profiles: Vec<Profile>,
}

impl ProtectedView {
    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// Drop the old view even when switching to an unreachable company.
    pub fn sync<'a>(
        &mut self,
        company: &str,
        who: &Principal,
        refresh: impl FnOnce() -> Result<(&'a Catalog, Grants, i64), Error>,
    ) -> Result<(), Error> {
        self.clear();
        let (c, g, now) = refresh()?;
        if company != c.source.company {
            return Err(Error::Forbidden);
        }
        let g = c.authorize(who, || Ok(g), now)?;
        let profiles = g
            .profile_ids
            .iter()
            .filter_map(|id| c.profiles.get(id).cloned())
            .collect();
        self.0 = Some(Visible {
            company: company.into(),
            who: who.clone(),
            expires_at: g.expires_at,
            profiles,
        });
        Ok(())
    }

    /// None means unavailable. Some(&[]) is an authoritative empty set.
    pub fn profiles(&mut self, company: &str, who: &Principal, now: i64) -> Option<&[Profile]> {
        if self
            .0
            .as_ref()
            .is_some_and(|v| now >= v.expires_at || v.company != company || &v.who != who)
        {
            self.clear();
        }
        self.0.as_ref().map(|v| v.profiles.as_slice())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Disposition {
    Independent,
    /// Still requires separate live 002 admission and local binding verification.
    RequiresAdmission {
        company: String,
        provider: String,
        account_ref: String,
        profile_id: String,
    },
}
impl LocalStore {
    /// Only a genuinely independent local profile can bypass the company reader.
    /// All errors are terminal for this attempt. Never fall back on an error.
    pub fn resolve<'a>(
        &self,
        provider: &str,
        name: &str,
        path: &str,
        refresh: impl FnOnce() -> Result<(&'a Catalog, &'a Principal, Assignment, i64), Error>,
    ) -> Result<Disposition, Error> {
        if !matches!(provider, "claude" | "codex")
            || !identity::component(name)
            || !path.split('/').all(identity::component)
        {
            return Err(Error::Local);
        }
        self.check_path(provider, path)?;
        let (registry, _) = self.registry()?;
        let mut matches = registry.records.iter().filter(|m| {
            m.profile.provider == provider
                && (m.claims(name) || m.profile.destination.eq_ignore_ascii_case(path))
        });
        let Some(marker) = matches.next() else {
            return if self.reserved(path) {
                Err(Error::Forbidden)
            } else {
                Ok(Disposition::Independent)
            };
        };
        let p = &marker.profile;
        if matches.next().is_some()
            || p.destination != path
            || !names(p).any(|n| n.eq_ignore_ascii_case(name))
        {
            return Err(Error::Forbidden);
        }
        let (c, who, assignment, now) = refresh()?;
        if c.source.company != marker.company || !assignment.use_profiles.contains(&p.profile_id) {
            return Err(Error::Forbidden);
        }
        let current = c.get(who, || Ok(assignment.visibility), &p.profile_id, now)?;
        if current != p {
            return Err(Error::ReviewChanged);
        }
        Ok(Disposition::RequiresAdmission {
            company: marker.company.clone(),
            provider: p.provider.clone(),
            account_ref: p.account_ref.clone(),
            profile_id: p.profile_id.clone(),
        })
    }
}
