//! Single-process gateway handoff. A restart invalidates every outstanding handle.
use crate::{Admission, Authority, Binding, Broker, Error, Pending, Principal, UseRequest};
use std::{
    future::Future,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::{timeout_at, Instant};
use uuid::Uuid;
use zeroize::Zeroizing;

/// The only sink for provider material is the server-installed gateway.
/// There is deliberately no Debug, serialization, clone or public read accessor.
pub struct GatewaySecret {
    pub(crate) value: Zeroizing<String>,
    pub(crate) expires: Option<u64>,
}
impl GatewaySecret {
    pub fn new(value: String, expires: Option<u64>) -> Result<Self, Error> {
        let secret = Self {
            value: Zeroizing::new(value),
            expires,
        };
        if secret.value.is_empty()
            || secret.value.len() > 25 * 1024
            || !secret.value.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Error::Unavailable);
        }
        secret.valid_now()?;
        Ok(secret)
    }
    pub(crate) fn valid_now(&self) -> Result<(), Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Unavailable)?
            .as_secs();
        if self.expires.is_some_and(|end| now >= end) {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

pub trait VersionedVault: Sync {
    fn read(&self, binding: &Binding) -> impl Future<Output = Result<GatewaySecret, Error>> + Send;
}

/// Install a trusted implementation at service startup. Start the admitted operation
/// synchronously. Never pass this key back to the caller or queue it for future use.
pub trait TrustedGateway: Sync {
    fn execute(&self, binding: &Binding, operation: &Admission, key: &str) -> Result<(), Error>;
}

struct Slot<'a, A> {
    id: Uuid,
    expires: Instant,
    operation_id: Uuid,
    binding: String,
    pending: Option<Pending<'a, A>>,
}

/// One instance per company and gateway audience. The in-memory replay window
/// only covers the handle lifetime. The durable publication journal is separate.
pub struct Delivery<'a, A, V, G> {
    broker: &'a Broker<A>,
    vault: V,
    gateway: G,
    audience: String,
    slots: Mutex<Vec<Slot<'a, A>>>,
}
impl<'a, A: Authority, V: VersionedVault, G: TrustedGateway> Delivery<'a, A, V, G> {
    pub fn new(broker: &'a Broker<A>, vault: V, gateway: G, audience: &str) -> Result<Self, Error> {
        if !crate::binding::identity(audience) || audience == broker.audience {
            return Err(Error::Invalid);
        }
        Ok(Self {
            broker,
            vault,
            gateway,
            audience: audience.into(),
            slots: Mutex::new(Vec::new()),
        })
    }
    /// Issue only after a fresh grant and account check. No provider bytes are prefetched.
    pub async fn issue(
        &self,
        actor: &Principal,
        company: &str,
        binding: &str,
        request: UseRequest,
    ) -> Result<Uuid, Error> {
        let op = request.operation_id;
        let pending = self
            .broker
            .begin_use(actor, company, binding, request)
            .await?;
        let mut slots = self.slots.lock().map_err(|_| Error::Unavailable)?;
        let now = Instant::now();
        slots.retain(|s| s.expires > now);
        if slots.len() >= 1024 {
            return Err(Error::Unavailable);
        }
        if slots
            .iter()
            .any(|s| s.binding == binding && s.operation_id == op)
        {
            return Err(Error::Denied);
        }
        let id = Uuid::new_v4();
        slots.push(Slot {
            id,
            operation_id: op,
            binding: binding.into(),
            expires: now + Duration::from_secs(30),
            pending: Some(pending),
        });
        Ok(id)
    }

    /// The gateway audience and original operation must come from trusted middleware.
    /// Claim atomically before I/O. Every attempt consumes its handle, including cancellation.
    pub async fn redeem(
        &self,
        id: Uuid,
        audience: &str,
        binding: &str,
        op: &Admission,
    ) -> Result<(), Error> {
        let (mut pending, expires) = {
            let mut slots = self.slots.lock().map_err(|_| Error::Unavailable)?;
            let slot = slots.iter_mut().find(|s| s.id == id).ok_or(Error::Denied)?;
            (slot.pending.take().ok_or(Error::Denied)?, slot.expires)
        };
        if Instant::now() >= expires
            || self.audience != audience
            || pending.binding.id() != binding
            || pending.operation != *op
        {
            return Err(Error::Denied);
        }
        timeout_at(expires, async {
            pending.refresh().await?;
            if Instant::now() >= expires {
                return Err(Error::Denied);
            }
            let secret = self.vault.read(&pending.binding).await?;
            pending
                .release(|target, admission| {
                    if Instant::now() >= expires {
                        return Err(Error::Denied);
                    }
                    secret.valid_now()?;
                    self.gateway
                        .execute(target, admission, secret.value.as_str())
                })
                .await
        })
        .await
        .map_err(|_| Error::Denied)?
    }
}
