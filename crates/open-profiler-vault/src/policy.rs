use crate::binding::{identity, key};
use crate::{
    Account, Binding, Decision, Error, OperationKind, Permission, Principal, Scope, UseRequest,
};
use std::{future::Future, time::Duration};
use tokio::time::{timeout_at, Instant};
use uuid::Uuid;

/// Exact request passed to the trusted 002 adapter, including the original authenticated principal.
#[derive(Clone, PartialEq, Eq)]
pub struct Admission {
    pub principal: Principal,
    pub company: String,
    pub account: Account,
    pub operation_id: Uuid,
    pub operation_kind: OperationKind,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Allow,
    Paused,
    Unknown,
}

/// Implemented by the service, never by the consumer. Resolve each call from current
/// authoritative data. A missing binding and an inaccessible binding are equivalent.
/// The 002 adapter must check the echoed account, operation and active status and
/// return the decision for the original actor. No service-account substitution or cache.
pub trait Authority: Sync {
    fn resolve(
        &self,
        caller: &Principal,
        company: &str,
        binding: &str,
    ) -> impl Future<Output = Result<Option<Scope>, Error>> + Send;
    fn admit(&self, operation: &Admission) -> impl Future<Output = Result<Decision, Error>> + Send;
}

pub struct Broker<A> {
    authority: A,
    pub(crate) company: String,
    issuer: String,
    pub(crate) audience: String,
}

/// Never transferable on the wire. Consumed even when the release is refused.
#[must_use]
pub struct Pending<'a, A> {
    broker: &'a Broker<A>,
    pub(crate) binding: Binding,
    pub(crate) operation: Admission,
    revision: i64,
}

impl<A: Authority> Broker<A> {
    pub fn new(authority: A, company: &str, issuer: &str, audience: &str) -> Result<Self, Error> {
        if !key(company)
            || !issuer.starts_with("https://")
            || issuer == "https://"
            || !identity(issuer)
            || !identity(audience)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            authority,
            company: company.into(),
            issuer: issuer.into(),
            audience: audience.into(),
        })
    }

    async fn resolve(
        &self,
        caller: &Principal,
        company: &str,
        id: &str,
        permission: Permission,
    ) -> Result<Binding, Error> {
        if company != self.company
            || !key(id)
            || caller.issuer != self.issuer
            || caller.audience != self.audience
            || !identity(&caller.subject)
            || !identity(&caller.client_id)
        {
            return Err(Error::Denied);
        }
        let Some(scope) = self.authority.resolve(caller, company, id).await? else {
            return Err(Error::Denied);
        };
        if &scope.principal != caller
            || scope.binding.company != company
            || scope.binding.id != id
            || !scope.permissions.contains(&permission)
        {
            return Err(Error::Denied);
        }
        Ok(scope.binding)
    }

    /// Check one independent permission. This result carries no delivery authority.
    pub async fn check_grant(
        &self,
        caller: &Principal,
        company: &str,
        id: &str,
        permission: Permission,
    ) -> Result<(), Error> {
        bounded(self.resolve(caller, company, id, permission))
            .await
            .map(drop)
    }

    async fn authorize(
        &self,
        operation: &Admission,
        id: &str,
        prior: Option<&Binding>,
        floor: i64,
    ) -> Result<(Binding, i64), Error> {
        bounded(async {
            let binding = self
                .resolve(
                    &operation.principal,
                    &operation.company,
                    id,
                    Permission::Use,
                )
                .await?;
            if operation.account != binding.account
                || prior.is_some_and(|previous| previous != &binding)
            {
                return Err(Error::Denied);
            }
            let decision = self.authority.admit(operation).await?;
            let revision = decision.verify(operation, floor)?;
            Ok((binding, revision))
        })
        .await
    }

    /// Check before preparing the gateway operation. The pending value is not a cached allow.
    pub async fn begin_use(
        &self,
        caller: &Principal,
        company: &str,
        id: &str,
        request: UseRequest,
    ) -> Result<Pending<'_, A>, Error> {
        if request.operation_id.is_nil() {
            return Err(Error::Invalid);
        }
        let operation = Admission {
            principal: caller.clone(),
            company: company.into(),
            account: request.expected_account,
            operation_id: request.operation_id,
            operation_kind: request.operation_kind,
        };
        let (binding, revision) = self.authorize(&operation, id, None, 0).await?;
        Ok(Pending {
            broker: self,
            binding,
            operation,
            revision,
        })
    }
}

impl<A: Authority> Pending<'_, A> {
    pub(crate) async fn refresh(&mut self) -> Result<(), Error> {
        let (_, revision) = self
            .broker
            .authorize(
                &self.operation,
                self.binding.id(),
                Some(&self.binding),
                self.revision,
            )
            .await?;
        self.revision = revision;
        Ok(())
    }
    /// Re-resolve after any wait. The synchronous handoff runs only after both checks.
    /// Consumers cannot serialize or clone this value or access the protected locator.
    pub async fn release(
        mut self,
        handoff: impl FnOnce(&Binding, &Admission) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.refresh().await?;
        handoff(&self.binding, &self.operation)
    }
}

// Bound the combined grant lookup and 002 decision, including a late return
// from a non-yielding implementation. A timeout never falls back to a cached result.
async fn bounded<T>(work: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = timeout_at(deadline, work)
        .await
        .map_err(|_| Error::Unavailable)??;
    if Instant::now() >= deadline {
        return Err(Error::Unavailable);
    }
    Ok(result)
}
