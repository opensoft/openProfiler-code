use super::{identity, Catalog, Error, Profile, Source};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u8,
    company: String,
    profiles: Vec<Profile>,
}

impl Source {
    pub fn valid(&self) -> bool {
        let Some((owner, repo)) = self.repository.split_once('/') else {
            return false;
        };
        identity::key(owner)
            && identity::key(repo)
            && identity::key(&self.company)
            && identity::key(&self.broker_ref)
            && self.required_team != Some(0)
            && self
                .issuer
                .strip_prefix("https://")
                .is_some_and(|host| !host.is_empty() && !host.starts_with('/'))
            && !self.issuer.contains(['@', '?', '#'])
            && !self.issuer.chars().any(char::is_whitespace)
    }
}

impl Catalog {
    /// Load the configured private source through the host's trusted reader.
    /// The adapter owns transport authentication and must bound its download.
    /// A reader failure or malformed update must retire the prior snapshot.
    pub fn read(
        source: Source,
        cursor_key: [u8; 32],
        read: impl FnOnce(&Source) -> Result<Vec<u8>, Error>,
    ) -> Result<Self, Error> {
        if !source.valid() || cursor_key == [0; 32] {
            return Err(Error::InvalidCatalog);
        }
        let bytes = read(&source).map_err(|_| Error::Unavailable)?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err(Error::InvalidCatalog);
        }
        let doc: Document = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidCatalog)?;
        if doc.version != 1 || doc.company != source.company || doc.profiles.len() > 8000 {
            return Err(Error::InvalidCatalog);
        }
        identity::validate(&doc.profiles)?;
        let profiles = doc
            .profiles
            .into_iter()
            .map(|p| (p.profile_id.clone(), p))
            .collect();
        // Keep the digest private. Clients receive a revision that cannot be
        // used to test guesses about hidden records offline.
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        let mut mac = Hmac::<Sha256>::new_from_slice(&cursor_key).expect("32-byte HMAC key");
        mac.update(b"openprofiler/revision/v1");
        mac.update(&digest);
        Ok(Self {
            source,
            profiles,
            cursor_key,
            digest,
            revision: hex::encode(mac.finalize().into_bytes()),
        })
    }
}
