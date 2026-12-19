//! Gateway-only custody. 004 has no approved native provider stores.
//! Avoid accepting a path or touching the filesystem, even to stage a temporary key.
use crate::{Account, Binding, Error};
use serde::Deserialize;
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub secret_name: String,
    pub version: String,
}
impl Target {
    pub fn bind(
        &self,
        company: &str,
        name: &str,
        account: &Account,
        vault: &str,
    ) -> Result<Binding, Error> {
        Binding::gateway(
            company,
            name,
            account.clone(),
            vault,
            &self.secret_name,
            &self.version,
        )
    }
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    GatewayApiKey,
}
