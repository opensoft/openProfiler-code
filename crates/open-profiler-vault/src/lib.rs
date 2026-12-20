//! Server-side authorization for hosted, company-managed credential bindings.
//! Separate from the local CLI broker. No desktop credential files are accepted.
#![forbid(unsafe_code)]

use serde::Deserialize;
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub provider: String,
    pub account_ref: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Activation,
    DesktopSwitch,
    DesktopUndo,
    Job,
    Turn,
    AccountReselect,
}

/// The only client-controlled fields. The path supplies company and binding ID.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseRequest {
    pub operation_id: Uuid,
    pub operation_kind: OperationKind,
    pub expected_account: Account,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("verification required")]
    Reauthenticate,
    #[error("invalid provider identity")]
    Identity,
    #[error("provider unavailable")]
    Provider,
    #[error("version conflict")]
    Conflict,
    #[error("invalid request or configuration")]
    Invalid,
    #[error("access denied")]
    Denied,
    #[error("authority unavailable")]
    Unavailable,
}

mod binding;
mod policy;
mod status;

pub use binding::{Binding, Permission, Principal, Scope};
pub use policy::{Admission, Authority, Broker, Pending, Verdict};
pub use status::{Decision, StatusReply};

mod delivery;
pub use delivery::{Delivery, GatewaySecret, TrustedGateway, VersionedVault};

mod azure;
pub use azure::AzureVault;

mod publish;
pub use publish::{Generation, Publication};

mod journal;
pub use journal::Journal;
pub use publish::{Committed, PublishRequest, Publisher};

mod audit;
pub use audit::{Action, Attempt};

mod store;
pub use audit::Event;
pub use store::{Mode, Target};

pub mod http;
