//! Metadata-only transport for a single authenticated request. The service
//! constructs a new scope from its current publisher inputs for every call.
use super::{Catalog, Error, Grants, Page, Principal, Profile, Query};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub profile_ids: Vec<String>,
    pub revision: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Apply {
    pub review_ref: String,
    pub request_id: String,
}

#[derive(Serialize)]
pub struct Selection<'a> {
    pub company: &'a str,
    pub revision: &'a str,
    pub profiles: Vec<&'a Profile>,
    pub request_id: String,
    pub expires_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_ref: Option<String>,
}

pub struct Scope {
    catalog: Catalog,
    grants: Grants,
    now: i64,
}

const MAX_SELECTION: usize = 100;
const TAG: usize = 32;
const CLOCK: usize = 8;
type Signature = Hmac<Sha256>;

impl Scope {
    /// Only the intersection of profile visibility and independent human
    /// account visibility may be counted, paged or selected.
    pub fn new(
        catalog: Catalog,
        actor: &Principal,
        grants: Grants,
        now: i64,
        visible: impl Fn(&str, &str) -> bool,
    ) -> Result<Self, Error> {
        let mut grants = catalog.authorize(actor, || Ok(grants), now)?;
        grants.profile_ids.retain(|id| {
            catalog
                .profiles
                .get(id)
                .is_some_and(|p| visible(&p.provider, &p.account_ref))
        });
        Ok(Self {
            catalog,
            grants,
            now,
        })
    }

    pub fn list(&self, q: Query<'_>) -> Result<Page<'_>, Error> {
        self.catalog.page(
            &self.grants.principal,
            || Ok(self.grants.clone()),
            q,
            self.now,
        )
    }

    // Positions address only the caller's ordered visible IDs. Bind that
    // entire ordered set and the exact source, link and policy to the MAC.
    fn sign(&self, request_id: &str, payload: &[u8]) -> Result<Signature, Error> {
        let s = &self.catalog.source;
        let g = &self.grants;
        let p = &g.principal;
        let data = serde_json::to_vec(&(
            (
                &s.company,
                &s.repository,
                &s.broker_ref,
                s.required_team,
                &self.catalog.revision,
            ),
            (&p.issuer, &p.subject, &p.client_id, p.github_id),
            (g.generation, g.expires_at, &g.teams, &g.profile_ids),
            request_id,
        ))
        .map_err(|_| Error::Unavailable)?;
        let mut mac =
            Signature::new_from_slice(&self.catalog.cursor_key).map_err(|_| Error::Unavailable)?;
        mac.update(b"openprofiler/review/v1");
        mac.update(&data);
        mac.update(payload);
        Ok(mac)
    }

    /// Supply a fresh server-generated request ID. The client echoes it on
    /// apply. Retries work across replicas without a shared receipt cache.
    pub fn preview(&self, input: Preview, request_id: String) -> Result<Selection<'_>, Error> {
        if input.revision.is_some_and(|v| v != self.catalog.revision) {
            return Err(Error::ReviewChanged);
        }
        let n = input.profile_ids.len();
        if !(1..=MAX_SELECTION).contains(&n) {
            return Err(Error::InvalidPage);
        }
        let ids: BTreeSet<_> = input.profile_ids.into_iter().collect();
        if ids.len() != n {
            return Err(Error::InvalidPage);
        }
        if !ids.is_subset(&self.grants.profile_ids) {
            return Err(Error::NotFound);
        }
        let expires_at = self.grants.expires_at.min(self.now.saturating_add(300));
        let mut payload = expires_at.to_be_bytes().to_vec();
        let mut profiles = Vec::with_capacity(n);
        for (idx, id) in self.grants.profile_ids.iter().enumerate() {
            if ids.contains(id) {
                payload.extend_from_slice(&(idx as u16).to_be_bytes());
                profiles.push(&self.catalog.profiles[id]);
            }
        }
        let tag = self.sign(&request_id, &payload)?.finalize().into_bytes();
        payload.extend_from_slice(&tag);
        Ok(Selection {
            company: &self.catalog.source.company,
            revision: &self.catalog.revision,
            profiles,
            request_id,
            expires_at,
            review_ref: Some(hex::encode(payload)),
        })
    }

    /// Authenticate before resolving any positions. No local file, credential,
    /// availability or work-admission state is read or modified here.
    pub fn apply(&self, input: Apply) -> Result<Selection<'_>, Error> {
        let encoded = input.review_ref;
        if !(2 * (CLOCK + 2 + TAG)..=2 * (CLOCK + 2 * MAX_SELECTION + TAG)).contains(&encoded.len())
            || encoded.bytes().any(|b| b.is_ascii_uppercase())
            || input.request_id.len() != 36
        {
            return Err(Error::ReviewChanged);
        }
        let bytes = hex::decode(encoded).map_err(|_| Error::ReviewChanged)?;
        let (payload, tag) = bytes.split_at(bytes.len() - TAG);
        self.sign(&input.request_id, payload)?
            .verify_slice(tag)
            .map_err(|_| Error::ReviewChanged)?;
        let (expiry, positions) = payload.split_at(CLOCK);
        let expires_at = i64::from_be_bytes(expiry.try_into().map_err(|_| Error::ReviewChanged)?);
        if self.now >= expires_at || expires_at > self.now.saturating_add(300) {
            return Err(Error::ReviewChanged);
        }
        let ids: Vec<_> = self.grants.profile_ids.iter().collect();
        let mut profiles = Vec::new();
        let (pairs, trailing) = positions.as_chunks::<2>();
        if !trailing.is_empty() {
            return Err(Error::ReviewChanged);
        }
        for &pair in pairs {
            let idx = u16::from_be_bytes(pair) as usize;
            let id = *ids.get(idx).ok_or(Error::ReviewChanged)?;
            profiles.push(&self.catalog.profiles[id]);
        }
        Ok(Selection {
            company: &self.catalog.source.company,
            revision: &self.catalog.revision,
            profiles,
            request_id: input.request_id,
            expires_at,
            review_ref: None,
        })
    }
}
