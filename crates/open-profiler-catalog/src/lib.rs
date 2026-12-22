//! Private catalog discovery for trusted service adapters.
//!
//! The caller supplies the authenticated principal, clock, server configuration,
//! and a fresh authoritative grant lookup per operation. Never deserialize those
//! inputs from a request body. Visibility does not authorize launch or delivery.
#![forbid(unsafe_code)]

pub mod setup;
pub mod subscription;
pub mod usage;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("review cancelled")]
    Cancelled,
    #[error("review changed or expired")]
    ReviewChanged,
    #[error("unsafe or unreadable local metadata")]
    Local,
    #[error("conflicting or expired grant projection")]
    Projection,

    #[error("catalog unavailable")]
    Unavailable,
    #[error("invalid catalog")]
    InvalidCatalog,
    #[error("company identity or membership required")]
    Forbidden,
    #[error("profile not found")]
    NotFound,
    #[error("invalid page request")]
    InvalidPage,
}

/// Trusted configuration. Broker and repository are references, never credentials.
#[derive(Clone, Eq, PartialEq)]
pub struct Source {
    pub company: String,
    pub repository: String,
    pub issuer: String,
    pub broker_ref: String,
    pub required_team: Option<u64>,
}

/// Verified by the identity adapter, including the selected numeric link.
#[derive(Clone, PartialEq, Eq)]
pub struct Principal {
    pub issuer: String,
    pub subject: String,
    pub client_id: String,
    pub github_id: u64,
}

/// One current server-side decision, limited to profile visibility.
#[derive(Clone)]
pub struct Grants {
    pub company: String,
    pub principal: Principal,
    /// Raw content digest from the policy publisher, never from the requesting client.
    pub catalog_digest: [u8; 32],
    pub generation: u64,
    pub expires_at: i64,
    pub teams: BTreeSet<u64>,
    pub profile_ids: BTreeSet<String>,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub profile_id: String,
    pub provider: String,
    pub account_ref: String,
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub expected_identity: String,
    pub destination: String,
    pub binding_ref: String,
}

pub struct Query<'a> {
    pub provider: Option<&'a str>,
    pub after: Option<&'a str>,
    pub limit: usize,
}
impl Default for Query<'_> {
    fn default() -> Self {
        Self {
            provider: None,
            after: None,
            limit: 50,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Page<'a> {
    pub company: &'a str,
    pub revision: &'a str,
    pub profiles: Vec<&'a Profile>,
    pub next_cursor: Option<String>,
}

pub mod http;
mod identity;
mod policy;
mod source;

/// An immutable server-side snapshot. Only filtered results are serializable.
pub struct Catalog {
    source: Source,
    digest: [u8; 32],
    revision: String,
    profiles: BTreeMap<String, Profile>,
    cursor_key: [u8; 32],
}

mod manifest;
pub use manifest::{Action, LocalStore};
mod review;
pub use review::*;

mod projection;
pub use projection::*;

mod reconcile;
pub use reconcile::{Disposition, ProtectedView};

mod hosted;
pub use hosted::{HostedReview, HostedSelection};
