use crate::{Account, Error};

/// Supplied by trusted authentication middleware. Never deserialize this from a use request.
#[derive(Clone, PartialEq, Eq)]
pub struct Principal {
    pub issuer: String,
    pub audience: String,
    pub subject: String,
    pub client_id: String,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    View,
    Use,
    Publish,
    Maintain,
}

/// Fresh server-side resolution for one verified caller. No status-management grant maps here.
pub struct Scope {
    pub principal: Principal,
    pub binding: Binding,
    pub permissions: Vec<Permission>,
}

/// The server resolves aliases to this canonical binding. The only supported mode is gateway execution.
#[derive(Clone, PartialEq, Eq)]
pub struct Binding {
    pub(crate) company: String,
    pub(crate) id: String,
    pub(crate) account: Account,
    pub(crate) vault_alias: String,
    pub(crate) secret_name: String,
    pub(crate) version: String,
}
pub(crate) fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) fn identity(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}

impl Binding {
    /// Construct only from the server's allowlisted configuration. The alias is a lookup
    /// key into a company-local store registry, never an endpoint supplied by the caller.
    pub fn gateway(
        company: &str,
        id: &str,
        account: Account,
        vault_alias: &str,
        secret_name: &str,
        version: &str,
    ) -> Result<Self, Error> {
        if version.len() != 32
            || !version.bytes().all(|b| b.is_ascii_hexdigit())
            || !key(company)
            || !key(id)
            || !key(&account.provider)
            || account.provider.len() > 32
            || !key(&account.account_ref)
            || !key(vault_alias)
            || secret_name.is_empty()
            || secret_name.len() > 127
            || !secret_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            company: company.into(),
            id: id.into(),
            account,
            vault_alias: vault_alias.into(),
            secret_name: secret_name.into(),
            version: version.to_ascii_lowercase(),
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn company(&self) -> &str {
        &self.company
    }
    pub fn account(&self) -> &Account {
        &self.account
    }
}
