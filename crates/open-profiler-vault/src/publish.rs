use crate::{binding::key, Binding, Error, Journal, Principal};
use serde::Deserialize;
use std::future::Future;
use uuid::Uuid;

pub struct Publication {
    pub(crate) expected: i64,
    pub(crate) fence: Uuid,
}
impl Publication {
    pub fn new(expected: i64) -> Result<Self, Error> {
        if !(0..i64::MAX).contains(&expected) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            expected,
            fence: Uuid::new_v4(),
        })
    }
}
pub struct Generation {
    number: i64,
    pending: Option<Uuid>,
}
impl Generation {
    pub fn new(number: i64, pending: Option<Uuid>) -> Self {
        Self { number, pending }
    }
    pub fn number(&self) -> i64 {
        self.number
    }
    pub fn pending(&self) -> Option<Uuid> {
        self.pending
    }
    pub fn claim(&mut self, p: &Publication) -> Result<(), Error> {
        if self.pending.is_some() || self.number != p.expected {
            return Err(Error::Conflict);
        }
        self.pending = Some(p.fence);
        Ok(())
    }
    pub fn accept(&mut self, p: &Publication) -> Result<(), Error> {
        if self.pending != Some(p.fence) || self.number != p.expected {
            return Err(Error::Conflict);
        }
        self.number = self.number.checked_add(1).ok_or(Error::Conflict)?;
        self.pending = None;
        Ok(())
    }
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct PublishRequest {
    pub operation_id: Uuid,
    pub expected_generation: i64,
    pub source_ref: String,
}

/// Only server-installed adapters can resolve a pinned source or write a version.
/// Discovery must not create a new version, even after an ambiguous timeout.
pub trait Publisher: Sync {
    type Prepared: Send;
    fn prepare(
        &self,
        target: &Binding,
        source: &Binding,
    ) -> impl Future<Output = Result<Self::Prepared, Error>> + Send;
    fn put(
        &self,
        target: &Binding,
        prepared: Self::Prepared,
        fence: Uuid,
    ) -> impl Future<Output = Result<String, Error>> + Send;
    fn discover(
        &self,
        target: &Binding,
        fence: Uuid,
    ) -> impl Future<Output = Result<String, Error>> + Send;
}

#[derive(Clone, serde::Serialize, PartialEq, Eq, Debug)]
pub struct Committed {
    pub generation: i64,
    pub version: String,
}

impl Journal {
    /// Call from the protected publisher path after grant and source resolution.
    /// Repeating an operation never dispatches another write.
    pub async fn publish(
        &self,
        store: &impl Publisher,
        actor: &Principal,
        target: &Binding,
        source: &Binding,
        request: &PublishRequest,
    ) -> Result<Committed, Error> {
        if request.operation_id.is_nil()
            || !key(&request.source_ref)
            || source.company != target.company
            || source.account != target.account
            || source.vault_alias != target.vault_alias
            || source.secret_name.eq_ignore_ascii_case(&target.secret_name)
        {
            return Err(Error::Invalid);
        }
        let fp = crate::journal::fingerprint(actor, source, request);
        // Check repeats before any remote reads. Recheck under the SQL row lock after preparation.
        if let Some(record) = self.lookup(target, request.operation_id, Some(&fp)).await? {
            return match record {
                crate::journal::Record::Done(c) => Ok(c),
                crate::journal::Record::Intent(_) => Err(Error::Conflict),
            };
        }
        if self.current(target).await?.1 != request.expected_generation {
            return Err(Error::Conflict);
        }
        // A denied or expired source cannot quarantine an otherwise usable binding.
        let prepared = store.prepare(target, source).await?;
        let claim = self.reserve(target, &fp, request).await?;
        let ticket = match claim {
            crate::journal::Reservation::Existing(c) => return Ok(c),
            crate::journal::Reservation::Pending => return Err(Error::Conflict),
            crate::journal::Reservation::New(ticket) => ticket,
        };
        let version = store.put(target, prepared, ticket.fence).await?;
        self.finish(target, request.operation_id, &ticket, &version)
            .await
    }
    pub async fn reconcile(
        &self,
        store: &impl Publisher,
        target: &Binding,
        operation: Uuid,
    ) -> Result<Committed, Error> {
        let ticket = match self
            .lookup(target, operation, None)
            .await?
            .ok_or(Error::Conflict)?
        {
            crate::journal::Record::Done(c) => return Ok(c),
            crate::journal::Record::Intent(t) => t,
        };
        let version = store.discover(target, ticket.fence).await?;
        self.finish(target, operation, &ticket, &version).await
    }
}
