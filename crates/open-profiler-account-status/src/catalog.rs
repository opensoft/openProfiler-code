//! Compose grants for the existing single publisher. No account status writes.
use crate::model::{AccountKey, Grant, Principal, Projection, Registration};
use opensoft_open_profiler_catalog::{CatalogProjection, Error};
use std::collections::BTreeSet;

/// Input must be the independently approved non-catalog configuration for this
/// generation. Never feed a previously merged projection back as a baseline.
pub struct IndependentGrants {
    pub company: String,
    pub approved: Projection,
}
impl IndependentGrants {
    pub fn compose(&self, catalog: &CatalogProjection, now: i64) -> Result<Projection, Error> {
        if self.company != catalog.company()
            || self.approved.generation != catalog.generation()
            || catalog.expires_at() <= now
            || !self.approved.valid(now)
        {
            return Err(Error::Projection);
        }
        let mut result = self.approved.clone();
        result.expires_at = result.expires_at.min(catalog.expires_at());
        let mut accounts: BTreeSet<_> = result.accounts.iter().map(|r| r.account.clone()).collect();
        let mut members: BTreeSet<_> = result.members.iter().map(Principal::fingerprint).collect();
        for row in catalog.access() {
            let principal = Principal {
                subject: row.subject.clone(),
                client_id: row.client_id.clone(),
            };
            let account = AccountKey {
                provider: row.provider.clone(),
                account_ref: row.account_ref.clone(),
            };
            if accounts.insert(account.clone()) {
                // The store registers new keys as unknown and preserves existing status.
                result.accounts.push(Registration {
                    account: account.clone(),
                    display_name: None,
                });
            }
            if members.insert(principal.fingerprint()) {
                result.members.push(principal.clone());
            }
            result.grants.push(Grant {
                principal,
                account,
                use_account: row.use_account,
                manage: false,
                workload: None,
            });
        }
        // Reject overlaps with independently managed assignments, including any
        // attempt to use a workload principal as a human, before returning a result.
        if !result.valid(now) {
            return Err(Error::Projection);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WorkloadScope;
    use opensoft_open_profiler_catalog::{Assignment, Catalog, Grants, Publication, Source};
    use sha2::{Digest, Sha256};

    fn projection(enabled: bool) -> CatalogProjection {
        let bytes=br#"{"version":1,"company":"red","profiles":[{"profile_id":"p","provider":"claude","account_ref":"shared","name":"p","display_name":"Shared","expected_identity":"one","destination":"managed/p","binding_ref":"binding"}]}"#;
        let issuer = "https://issuer.example.invalid".to_owned();
        let source = Source {
            company: "red".into(),
            issuer: issuer.clone(),
            required_team: None,
            broker_ref: "broker".into(),
            repository: "red/repo".into(),
        };
        let catalog = Catalog::read(source, [7; 32], |_| Ok(bytes.to_vec())).unwrap();
        let visibility = Grants {
            company: "red".into(),
            principal: opensoft_open_profiler_catalog::Principal {
                issuer,
                subject: "user".into(),
                client_id: "desktop".into(),
                github_id: 22,
            },
            catalog_digest: Sha256::digest(bytes).into(),
            generation: 4,
            expires_at: 180,
            teams: Default::default(),
            profile_ids: ["p".into()].into(),
        };
        let mut input = Publication {
            company: "red".into(),
            generation: 4,
            expires_at: 200,
            assignments: vec![],
        };
        if enabled {
            input.assignments.push(Assignment {
                visibility,
                use_profiles: ["p".into()].into(),
            });
        }
        catalog.project(3, input, 100).unwrap()
    }

    #[test]
    fn complete_replacement_preserves_factory_scope_and_denies_conflicting_principals() {
        let principal = Principal {
            subject: "factory".into(),
            client_id: "worker".into(),
        };
        let account = AccountKey {
            provider: "claude".into(),
            account_ref: "shared".into(),
        };
        let approved = Projection {
            generation: 4,
            expires_at: 220,
            accounts: vec![Registration {
                account: account.clone(),
                display_name: Some("Existing".into()),
            }],
            members: vec![principal.clone()],
            grants: vec![Grant {
                principal,
                account,
                use_account: true,
                manage: false,
                workload: Some(WorkloadScope {
                    environment: "qa".into(),
                    factory_instance: "example".into(),
                    role: "worker".into(),
                    host: None,
                    persona: None,
                }),
            }],
        };
        let mut base = IndependentGrants {
            company: "red".into(),
            approved,
        };
        let on = projection(true);
        let composed = base.compose(&on, 100).unwrap();
        assert_eq!(composed.accounts, base.approved.accounts);
        assert_eq!(composed.grants.len(), 2);
        assert_eq!(composed.grants[0], base.approved.grants[0]);
        assert_eq!(composed.expires_at, 180);
        let revoked = base.compose(&projection(false), 100).unwrap();
        assert_eq!(revoked.grants, base.approved.grants);
        assert_eq!(revoked.members, base.approved.members);
        assert!(base.compose(&on, 180).is_err());
        base.company = "blue".into();
        assert!(base.compose(&on, 100).is_err());
        base.company = "red".into();
        base.approved.generation += 1;
        assert!(base.compose(&on, 100).is_err());
        base.approved.generation -= 1;
        base.approved.members[0] = composed.members[1].clone();
        base.approved.grants[0].principal = composed.members[1].clone();
        assert!(base.compose(&on, 100).is_err());
    }
}
