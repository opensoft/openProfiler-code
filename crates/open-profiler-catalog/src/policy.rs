use super::{Catalog, Error, Grants, Page, Principal, Profile, Query};
use hmac::{Hmac, Mac};
use sha2::Sha256;

type Signature = Hmac<Sha256>;

impl Catalog {
    pub(crate) fn authorize(
        &self,
        who: &Principal,
        refresh: impl FnOnce() -> Result<Grants, Error>,
        now: i64,
    ) -> Result<Grants, Error> {
        if who.issuer != self.source.issuer
            || who.github_id == 0
            || who.subject.is_empty()
            || who.subject.len() > 256
            || who.client_id.is_empty()
            || who.client_id.len() > 256
        {
            return Err(Error::Forbidden);
        }
        let g = refresh()?;
        if g.generation == 0 || g.expires_at <= now || g.profile_ids.len() > 8000 {
            return Err(Error::Unavailable);
        }
        if g.company != self.source.company
            || &g.principal != who
            || self
                .source
                .required_team
                .is_some_and(|team| !g.teams.contains(&team))
        {
            return Err(Error::Forbidden);
        }
        if g.catalog_digest != self.digest {
            // An old grant for a reused ID must never reveal the new account.
            return Err(Error::Unavailable);
        }
        Ok(g)
    }

    /// Resolve a stable ID only. Guessed, hidden and missing rows are indistinguishable.
    pub fn get(
        &self,
        who: &Principal,
        refresh: impl FnOnce() -> Result<Grants, Error>,
        id: &str,
        now: i64,
    ) -> Result<&Profile, Error> {
        let g = self.authorize(who, refresh, now)?;
        if !g.profile_ids.contains(id) {
            return Err(Error::NotFound);
        }
        self.profiles.get(id).ok_or(Error::NotFound)
    }

    /// Refresh authority on every call. A cursor is only a position within a
    /// specific scoped inventory, never a reusable authorization decision.
    pub fn page(
        &self,
        who: &Principal,
        refresh: impl FnOnce() -> Result<Grants, Error>,
        q: Query<'_>,
        now: i64,
    ) -> Result<Page<'_>, Error> {
        let g = self.authorize(who, refresh, now)?;
        if !(1..=100).contains(&q.limit)
            || q.provider.is_some_and(|p| !matches!(p, "claude" | "codex"))
        {
            return Err(Error::InvalidPage);
        }
        let offset = match q.after {
            Some(token) => self.decode(&g, q.provider, token)?,
            None => 0,
        };
        let mut profiles = self
            .profiles
            .values()
            .filter(|p| g.profile_ids.contains(&p.profile_id))
            .filter(|p| q.provider.is_none_or(|provider| provider == p.provider))
            .skip(offset)
            .take(q.limit + 1)
            .collect::<Vec<_>>();
        let next_cursor = if profiles.len() > q.limit {
            profiles.pop();
            let next = offset + q.limit;
            let tag = self.sign(&g, q.provider, next).finalize().into_bytes();
            Some(format!("{next}.{}", hex::encode(tag)))
        } else {
            None
        };
        Ok(Page {
            company: &self.source.company,
            revision: &self.revision,
            profiles,
            next_cursor,
        })
    }

    fn sign(&self, g: &Grants, provider: Option<&str>, offset: usize) -> Signature {
        let mut mac =
            Signature::new_from_slice(&self.cursor_key).expect("HMAC accepts a 32-byte key");
        let principal = &g.principal;
        mac.update(b"openprofiler/catalog/v1");
        for field in [
            &self.source.company,
            &self.source.repository,
            &self.revision,
            &principal.issuer,
            &principal.subject,
            &principal.client_id,
            provider.unwrap_or_default(),
        ] {
            mac.update(&(field.len() as u64).to_be_bytes());
            mac.update(field.as_bytes());
        }
        for value in [principal.github_id, g.generation, offset as u64] {
            mac.update(&value.to_be_bytes());
        }
        for id in &g.profile_ids {
            mac.update(&(id.len() as u64).to_be_bytes());
            mac.update(id.as_bytes());
        }
        mac
    }

    fn decode(&self, g: &Grants, provider: Option<&str>, token: &str) -> Result<usize, Error> {
        if token.len() > 69 {
            return Err(Error::InvalidPage);
        }
        let (pos, tag) = token.split_once('.').ok_or(Error::InvalidPage)?;
        let offset: usize = pos.parse().map_err(|_| Error::InvalidPage)?;
        if offset == 0 || offset > 8000 || pos != offset.to_string() {
            return Err(Error::InvalidPage);
        }
        let mut bytes = [0; 32];
        hex::decode_to_slice(tag, &mut bytes).map_err(|_| Error::InvalidPage)?;
        self.sign(g, provider, offset)
            .verify_slice(&bytes)
            .map_err(|_| Error::InvalidPage)?;
        Ok(offset)
    }
}
