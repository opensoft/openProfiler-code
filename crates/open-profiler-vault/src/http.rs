//! Protected operations used by the authenticated service. No delivery returns a key.
use crate::{
    Admission, Attempt, Authority, Binding, Broker, Error, Journal, Principal, UseRequest,
    VersionedVault,
};
use std::{future::Future, time::Duration};

/// Installed by the service. Dispatch immediately to the approved endpoint.
/// Response bodies and authorization material never cross this interface.
pub trait Gateway: Sync {
    fn execute(
        &self,
        binding: &Binding,
        operation: &Admission,
        key: &str,
    ) -> impl Future<Output = Result<(), Error>> + Send;
}
impl<A: Authority> Broker<A> {
    pub async fn execute(
        &self,
        actor: &Principal,
        binding: &str,
        request: UseRequest,
        journal: &Journal,
        vault: &impl VersionedVault,
        gateway: &impl Gateway,
    ) -> Result<String, Error> {
        let attempt = Attempt::new(
            Some(actor),
            &self.company,
            binding,
            request.operation_id,
            crate::Action::Use,
        );
        let mut pending = self
            .begin_use(actor, &self.company, binding, request)
            .await?;
        let version = pending.binding.version().to_owned();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        tokio::time::timeout_at(deadline, async {
            journal.claim_use(&attempt, &version).await?;
            pending.refresh().await?;
            let secret = vault.read(&pending.binding).await?;
            pending.refresh().await?;
            secret.valid_now()?;
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::Denied);
            }
            gateway
                .execute(&pending.binding, &pending.operation, &secret.value)
                .await?;
            Ok(version)
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
}
