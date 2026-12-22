//! Renewable desktop company credentials never cross the native command boundary.
use super::{client, decode, endpoint, CompanyState, Config, Session, StatusCode};
use serde::Deserialize;
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

const EXPIRED: &str = "Company session expired. Sign in again";
const CHANGED: &str = "The company session changed";
const UNAVAILABLE: &str = "Company sign-in is temporarily unavailable. Try again.";

#[derive(Deserialize)]
pub(super) struct TokenReply {
    access_token: String,
    token_type: String,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
}

// An Arc identifies a specific issuance even during refresh-token rotation.
// Neither this nor TokenReply implements Debug or Serialize.
pub(super) struct Grant {
    pub(super) access: String,
    refresh: Option<String>,
    started: Instant,
    wall: SystemTime,
    renew_after: Option<Duration>,
}

impl TokenReply {
    pub(super) fn grant(self, previous: Option<&str>) -> Result<Grant, String> {
        let valid = |s: &str| {
            !s.is_empty() && s.len() <= 16 * 1024 && s.bytes().all(|b| b.is_ascii_graphic())
        };
        if !self.token_type.eq_ignore_ascii_case("bearer")
            || !valid(&self.access_token)
            || self.refresh_token.as_deref().is_some_and(|s| !valid(s))
            || self.expires_in == Some(0)
        {
            return Err("Invalid company login response".into());
        }
        Ok(Grant {
            access: self.access_token,
            refresh: self.refresh_token.or_else(|| previous.map(str::to_owned)),
            started: Instant::now(),
            wall: SystemTime::now(),
            renew_after: self
                .expires_in
                .map(|ttl| Duration::from_secs(ttl - (ttl / 4).min(30))),
        })
    }
}

impl Grant {
    fn due(&self) -> bool {
        self.renew_after.is_some_and(|age| {
            self.started.elapsed() >= age || self.wall.elapsed().is_ok_and(|d| d >= age)
        })
    }
}

impl Session {
    pub(super) fn invalidate(&mut self) {
        self.generation += 1;
        self.catalog = None;
        self.token = None;
        self.sign_in_url = None;
    }
}

enum RenewalError {
    Rejected,
    Offline,
}

fn renew(config: &Config, refresh: &str) -> Result<TokenReply, RenewalError> {
    let response = client()
        .map_err(|_| RenewalError::Offline)?
        .post(endpoint(&config.token_endpoint).map_err(|_| RenewalError::Rejected)?)
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", config.client_id.as_str()),
            ("refresh_token", refresh),
        ])
        .send()
        .map_err(|_| RenewalError::Offline)?;
    match response.status() {
        StatusCode::OK => decode(response).map_err(|_| RenewalError::Rejected),
        StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            Err(RenewalError::Rejected)
        }
        _ => Err(RenewalError::Offline),
    }
}

impl CompanyState {
    pub(super) fn snapshot(&self, company_id: &str) -> Result<(u64, Arc<Grant>), String> {
        let session = self.session.lock().map_err(|_| UNAVAILABLE)?;
        if self
            .configs()?
            .get(session.company)
            .is_none_or(|c| c.company_id != company_id)
        {
            return Err("Select the company that owns the account and sign in".into());
        }
        Ok((session.generation, session.token.clone().ok_or(EXPIRED)?))
    }

    pub(super) fn bearer(&self, company_id: &str) -> Result<(u64, Arc<Grant>), String> {
        self.with_renewal(company_id, renew)
    }

    fn with_renewal(
        &self,
        company_id: &str,
        exchange: impl FnOnce(&Config, &str) -> Result<TokenReply, RenewalError>,
    ) -> Result<(u64, Arc<Grant>), String> {
        let (generation, original) = self.snapshot(company_id)?;
        if !original.due() {
            return Ok((generation, original));
        }

        // Serialize refreshes, but never block sign-out or a company switch on I/O.
        let _guard = self.renewal.lock().map_err(|_| UNAVAILABLE)?;
        let (current, grant) = self.snapshot(company_id)?;
        if current != generation {
            return Err(CHANGED.into());
        }
        if !Arc::ptr_eq(&grant, &original) {
            return Ok((current, grant));
        }
        let config = self
            .configs()?
            .iter()
            .find(|c| c.company_id == company_id)
            .ok_or(CHANGED)?;
        let result = grant
            .refresh
            .as_deref()
            .ok_or(RenewalError::Rejected)
            .and_then(|token| exchange(config, token))
            .and_then(|r| {
                r.grant(grant.refresh.as_deref())
                    .map_err(|_| RenewalError::Rejected)
            });
        let mut s = self.session.lock().map_err(|_| UNAVAILABLE)?;
        if s.generation != generation || s.token.as_ref().is_none_or(|t| !Arc::ptr_eq(t, &grant)) {
            return Err(CHANGED.into());
        }
        match result {
            Ok(next) => {
                let next = Arc::new(next);
                s.token = Some(next.clone());
                Ok((generation, next))
            }
            Err(RenewalError::Rejected) => {
                s.invalidate();
                Err(EXPIRED.into())
            }
            Err(RenewalError::Offline) => Err(UNAVAILABLE.into()),
        }
    }

    pub(super) fn verify_session(
        &self,
        generation: u64,
        sent: &Arc<Grant>,
        status: StatusCode,
    ) -> Result<(), String> {
        let mut s = self.session.lock().map_err(|_| UNAVAILABLE)?;
        if s.generation != generation {
            return Err(CHANGED.into());
        }
        if status == StatusCode::UNAUTHORIZED {
            if s.token.as_ref().is_none_or(|t| !Arc::ptr_eq(t, sent)) {
                return Err("Company credentials renewed. Refresh and retry.".into());
            }
            s.invalidate();
            return Err(EXPIRED.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn reply(refresh: Option<&str>) -> TokenReply {
        TokenReply {
            access_token: "new-access".into(),
            token_type: "Bearer".into(),
            expires_in: Some(300),
            refresh_token: refresh.map(str::to_owned),
        }
    }

    fn fixture() -> CompanyState {
        let cfg = |company: &str| Config {
            company_id: company.into(),
            client_id: "desktop".into(),
            authorization_endpoint: "https://login.example/authorize".into(),
            token_endpoint: "https://login.example/token".into(),
            service_origin: "https://status.example".into(),
            catalog_client_id: None,
            profiles: vec![],
            managed_roots: vec![],
        };
        let mut grant = reply(Some("old-refresh")).grant(None).unwrap();
        grant.access = "old-access".into();
        grant.renew_after = Some(Duration::ZERO);
        CompanyState {
            settings: Ok(vec![cfg("one"), cfg("two")]),
            renewal: Default::default(),
            session: std::sync::Mutex::new(Session {
                generation: 7,
                token: Some(Arc::new(grant)),
                ..Default::default()
            }),
            activation: Default::default(),
        }
    }

    #[test]
    fn parallel_requests_rotate_once_and_ignore_a_late_unauthorized_response() {
        let state = fixture();
        let (_, old) = state.snapshot("one").unwrap();
        let calls = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let (generation, token) = state
                        .with_renewal("one", |cfg, token| {
                            assert_eq!(cfg.client_id, "desktop");
                            assert_eq!(token, "old-refresh");
                            calls.fetch_add(1, Ordering::SeqCst);
                            Ok(reply(Some("rotated")))
                        })
                        .unwrap();
                    assert_eq!(generation, 7);
                    assert_eq!(token.access, "new-access");
                    assert_eq!(token.refresh.as_deref(), Some("rotated"));
                });
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(state
            .verify_session(7, &old, StatusCode::UNAUTHORIZED)
            .is_err());
        let (_, current) = state.bearer("one").unwrap();
        assert_eq!(current.access, "new-access");
        assert!(state
            .verify_session(7, &current, StatusCode::UNAUTHORIZED)
            .is_err());
        assert!(state.session.lock().unwrap().token.is_none());
    }

    #[test]
    fn delayed_refresh_cannot_resurrect_a_session() {
        for switch in [true, false] {
            let state = fixture();
            let result = state.with_renewal("one", |_, _| {
                if switch {
                    state.select("two").unwrap();
                } else {
                    state.session.lock().unwrap().invalidate();
                }
                Ok(reply(Some("rotated")))
            });
            assert_eq!(result.err().as_deref(), Some(CHANGED));
            let s = state.session.lock().unwrap();
            assert_eq!(s.generation, 8);
            assert!(s.token.is_none());
        }
    }

    #[test]
    fn network_failure_blocks_work_and_rejection_requires_sign_in() {
        let state = fixture();
        let offline = state.with_renewal("one", |_, _| Err(RenewalError::Offline));
        assert_eq!(offline.err().as_deref(), Some(UNAVAILABLE));
        assert_eq!(state.snapshot("one").unwrap().0, 7);
        let denied = state.with_renewal("one", |_, _| Err(RenewalError::Rejected));
        assert_eq!(denied.err().as_deref(), Some(EXPIRED));
        let s = state.session.lock().unwrap();
        assert!(s.token.is_none());
        assert_eq!(s.generation, 8);
    }

    #[test]
    fn omitted_replacement_preserves_refresh_and_invalid_response_fails_closed() {
        let state = fixture();
        let (_, grant) = state.with_renewal("one", |_, _| Ok(reply(None))).unwrap();
        assert_eq!(grant.refresh.as_deref(), Some("old-refresh"));
        assert_eq!(grant.renew_after, Some(Duration::from_secs(270)));
        let state = fixture();
        let bad = state.with_renewal("one", |_, _| Ok(reply(Some(""))));
        assert_eq!(bad.err().as_deref(), Some(EXPIRED));
        assert!(state.session.lock().unwrap().token.is_none());
        let mut missing = reply(None);
        missing.expires_in = Some(0);
        assert!(missing.grant(None).is_err());
    }

    #[test]
    fn expiring_access_only_session_never_submits_an_empty_refresh() {
        let state = fixture();
        let mut access_only = reply(None).grant(None).unwrap();
        access_only.renew_after = Some(Duration::ZERO);
        state.session.lock().unwrap().token = Some(Arc::new(access_only));
        let result = state.with_renewal("one", |_, _| panic!("must not exchange"));
        assert_eq!(result.err().as_deref(), Some(EXPIRED));
        assert!(state.session.lock().unwrap().token.is_none());
    }
}
