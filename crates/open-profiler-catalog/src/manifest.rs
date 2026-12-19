//! Personal manifests are inputs only. This file owns a separate, versioned
//! index of managed profiles and never creates or inspects a credential.
use super::{identity, Error, Profile};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

const FILE: &str = "openprofiler-managed-v1.json";
const MAX: u64 = 8 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct LocalStore {
    config: PathBuf,
    claude: PathBuf,
    codex: PathBuf,
    managed_root: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Marker {
    pub company: String,
    pub profile: Profile,
    // Never silently recycle a former managed login as a local shortcut.
    pub retired: BTreeSet<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Registry {
    version: u8,
    pub records: Vec<Marker>,
}
#[derive(Deserialize)]
struct Manifest {
    version: u32,
    #[serde(default)]
    profiles: Vec<Existing>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Existing {
    name: String,
    #[serde(default)]
    aliases: Vec<String>,
    profile_path: Option<String>,
}

pub(crate) struct Snapshot {
    pub registry: Registry,
    personal: Vec<(&'static str, Existing)>,
    pub fingerprint: [u8; 32],
    pub original: Option<[u8; 32]>,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Action {
    Add,
    Update,
    Unchanged,
    Conflict,
}

pub(crate) fn names(p: &Profile) -> impl Iterator<Item = &str> {
    std::iter::once(p.name.as_str()).chain(p.aliases.iter().map(String::as_str))
}

fn overlaps(a: &str, b: &str) -> bool {
    let a = a.replace('\\', "/").to_ascii_lowercase();
    let b = b.replace('\\', "/").to_ascii_lowercase();
    a == b || a.starts_with(&(b.clone() + "/")) || b.starts_with(&(a + "/"))
}

impl Marker {
    pub fn claims(&self, name: &str) -> bool {
        names(&self.profile)
            .chain(self.retired.iter().map(String::as_str))
            .any(|s| s.eq_ignore_ascii_case(name))
    }
}

impl Snapshot {
    pub fn action(&self, company: &str, p: &Profile, exists: bool) -> Action {
        for (provider, item) in &self.personal {
            if *provider != p.provider {
                continue;
            }
            let destination = item.profile_path.as_deref().unwrap_or(&item.name);
            let path = destination.replace('\\', "/");
            let normalized = path
                .split('/')
                .filter(|part| !part.is_empty() && *part != ".")
                .collect::<Vec<_>>()
                .join("/");
            if normalized.is_empty()
                || path.split('/').any(|part| part == "..")
                || overlaps(&normalized, &p.destination)
                || names(p).any(|n| {
                    item.name.eq_ignore_ascii_case(n)
                        || item.aliases.iter().any(|a| a.eq_ignore_ascii_case(n))
                })
            {
                return Action::Conflict;
            }
        }
        let mut change = if exists {
            Action::Conflict
        } else {
            Action::Add
        };
        for record in &self.registry.records {
            let old = &record.profile;
            if record.company == company && old.profile_id == p.profile_id {
                if old.provider != p.provider
                    || old.account_ref != p.account_ref
                    || old.binding_ref != p.binding_ref
                    || old.expected_identity != p.expected_identity
                    || old.destination != p.destination
                {
                    return Action::Conflict;
                }
                change = if old == p {
                    Action::Unchanged
                } else {
                    Action::Update
                };
            } else if old.provider == p.provider
                && (overlaps(&old.destination, &p.destination)
                    || names(p).any(|n| record.claims(n)))
            {
                return Action::Conflict;
            }
        }
        change
    }
}

impl Registry {
    pub fn install(&mut self, company: &str, p: &Profile) {
        if let Some(record) = self
            .records
            .iter_mut()
            .find(|m| m.company == company && m.profile.profile_id == p.profile_id)
        {
            record
                .retired
                .extend(names(&record.profile).map(str::to_owned));
            record.profile = p.clone();
        } else {
            self.records.push(Marker {
                company: company.into(),
                profile: p.clone(),
                retired: BTreeSet::new(),
            });
        }
    }
}

fn unsafe_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

/// Check every component, including absent leaves and dangling symlinks.
fn inspect(path: &Path) -> Result<Option<fs::Metadata>, Error> {
    if !path.is_absolute() {
        return Err(Error::Local);
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                current.push(component);
                continue;
            }
            Component::Normal(_) => current.push(component),
            _ => return Err(Error::Local),
        }
        match current.symlink_metadata() {
            Ok(m) if unsafe_link(&m) => return Err(Error::Local),
            Ok(m) if current == path => return Ok(Some(m)),
            Ok(m) if m.is_dir() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(Error::Local),
        }
    }
    Err(Error::Local)
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    let Some(m) = inspect(path)? else {
        return Ok(None);
    };
    if !m.is_file() || m.len() > MAX {
        return Err(Error::Local);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    let f = options.open(path).map_err(|_| Error::Local)?;
    let actual = f.metadata().map_err(|_| Error::Local)?;
    if !actual.is_file() || unsafe_link(&actual) {
        return Err(Error::Local);
    }
    let mut bytes = Vec::new();
    f.take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Local)?;
    if bytes.len() as u64 > MAX {
        return Err(Error::Local);
    }
    Ok(Some(bytes))
}

impl LocalStore {
    /// Supply trusted absolute config and provider profile roots (the directories
    /// containing profile homes), plus a reserved relative company directory.
    pub fn new(config: &Path, claude: &Path, codex: &Path, managed_root: &str) -> Self {
        Self {
            config: config.into(),
            claude: claude.into(),
            codex: codex.into(),
            managed_root: managed_root.into(),
        }
    }
    /// Compare a complete authorized inventory without exposing withdrawn metadata.
    /// A removed row stays reserved locally and never becomes a personal login.
    pub fn has_unavailable(&self, company: &str, visible: &[Profile]) -> Result<bool, Error> {
        let ids: BTreeSet<_> = visible.iter().map(|p| &p.profile_id).collect();
        Ok(self
            .registry()?
            .0
            .records
            .iter()
            .any(|record| record.company == company && !ids.contains(&record.profile.profile_id)))
    }
    pub(crate) fn reserved(&self, path: &str) -> bool {
        overlaps(&self.managed_root, path)
    }
    fn check_root(&self) -> Result<(), Error> {
        if !identity::component(&self.managed_root)
            || inspect(&self.config)?.is_some_and(|m| !m.is_dir())
            || !self
                .config
                .parent()
                .is_some_and(|parent| matches!(inspect(parent), Ok(Some(m)) if m.is_dir()))
        {
            return Err(Error::Local);
        }
        Ok(())
    }
    pub(crate) fn occupied(&self, p: &Profile) -> Result<bool, Error> {
        if !p
            .destination
            .starts_with(&(self.managed_root.clone() + "/"))
        {
            return Err(Error::Local);
        }
        self.check_path(&p.provider, &p.destination)
    }
    pub(crate) fn check_path(&self, provider: &str, path: &str) -> Result<bool, Error> {
        let base = match provider {
            "claude" => &self.claude,
            "codex" => &self.codex,
            _ => return Err(Error::Local),
        };
        let item = inspect(&base.join(path))?;
        if item.as_ref().is_some_and(|m| !m.is_dir()) {
            return Err(Error::Local);
        }
        Ok(item.is_some())
    }

    pub(crate) fn registry(&self) -> Result<(Registry, Option<[u8; 32]>), Error> {
        self.check_root()?;
        let Some(bytes) = read(&self.config.join(FILE))? else {
            return Ok((
                Registry {
                    version: 1,
                    records: vec![],
                },
                None,
            ));
        };
        let r: Registry = serde_json::from_slice(&bytes).map_err(|_| Error::Local)?;
        let mut ids = BTreeSet::new();
        if r.version != 1
            || r.records.len() > 8000
            || r.records.iter().any(|m| {
                !identity::key(&m.company)
                    || !ids.insert((&m.company, &m.profile.profile_id))
                    || !m
                        .profile
                        .destination
                        .starts_with(&(self.managed_root.clone() + "/"))
                    || m.retired.iter().any(|a| !identity::component(a))
            })
        {
            return Err(Error::Local);
        }
        for m in &r.records {
            identity::validate(std::slice::from_ref(&m.profile)).map_err(|_| Error::Local)?;
        }
        Ok((r, Some(Sha256::digest(bytes).into())))
    }

    pub(crate) fn snapshot(&self, profiles: &[Profile]) -> Result<Snapshot, Error> {
        let (registry, original) = self.registry()?;
        let mut personal = Vec::new();
        let mut h = Sha256::new();
        for (provider, file) in [
            ("claude", "claude-profiles.json"),
            ("codex", "openai-profiles.json"),
        ] {
            for dir in ["openbenches", "workbenches"] {
                let Some(bytes) = read(&self.config.join(dir).join(file))? else {
                    h.update([0]);
                    continue;
                };
                h.update([1]);
                h.update(Sha256::digest(&bytes));
                let m: Manifest = serde_json::from_slice(&bytes).map_err(|_| Error::Local)?;
                if m.version != 1 {
                    return Err(Error::Local);
                }
                personal.extend(m.profiles.into_iter().map(|p| (provider, p)));
            }
        }
        discover(&self.claude, "claude", &registry, &mut personal)?;
        discover(&self.codex, "codex", &registry, &mut personal)?;
        for p in profiles {
            h.update([u8::from(self.occupied(p)?)]);
        }
        Ok(Snapshot {
            registry,
            original,
            personal,
            fingerprint: h.finalize().into(),
        })
    }

    pub(crate) fn lock(&self) -> Result<File, Error> {
        self.check_root()?;
        // A first preview on a fresh workstation must remain read-only.
        // Create just the reviewed config leaf when the user confirms.
        if inspect(&self.config)?.is_none() {
            #[cfg(unix)]
            let created = {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new().mode(0o700).create(&self.config)
            };
            #[cfg(not(unix))]
            let created = fs::create_dir(&self.config);
            created.map_err(|_| Error::Local)?;
            self.check_root()?;
        }
        #[cfg(unix)]
        {
            use rustix::fs::{flock, FlockOperation};
            let f = File::open(&self.config).map_err(|_| Error::Local)?;
            flock(&f, FlockOperation::NonBlockingLockExclusive).map_err(|_| Error::Local)?;
            Ok(f)
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let path = self.config.join(".openprofiler-managed.lock");
            inspect(&path)?;
            // Use an exclusive, delete-on-close lock. Never open a pre-existing path.
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .share_mode(0)
                .custom_flags(0x04000000 | 0x00200000)
                .open(path)
                .map_err(|_| Error::Local)
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err(Error::Local)
        }
    }

    pub(crate) fn write(
        &self,
        registry: &Registry,
        expected: Option<[u8; 32]>,
    ) -> Result<[u8; 32], Error> {
        let bytes = serde_json::to_vec(registry).map_err(|_| Error::Local)?;
        if bytes.len() as u64 > MAX || registry.records.len() > 8000 {
            return Err(Error::Local);
        }
        let mut tmp = NamedTempFile::new_in(&self.config).map_err(|_| Error::Local)?;
        tmp.write_all(&bytes).map_err(|_| Error::Local)?;
        tmp.as_file().sync_all().map_err(|_| Error::Local)?;
        if self.registry()?.1 != expected {
            return Err(Error::ReviewChanged);
        }
        let target = self.config.join(FILE);
        if expected.is_none() {
            tmp.persist_noclobber(target)
        } else {
            tmp.persist(target)
        }
        .map_err(|_| Error::Local)?;
        #[cfg(unix)]
        File::open(&self.config)
            .and_then(|f| f.sync_all())
            .map_err(|_| Error::Local)?;
        Ok(Sha256::digest(bytes).into())
    }
}

// Match core's depth and profile boundaries. Never descend into a login home.
// Credential filenames are directory entries only. Do not open those files.
fn discover(
    base: &Path,
    provider: &'static str,
    registry: &Registry,
    personal: &mut Vec<(&'static str, Existing)>,
) -> Result<(), Error> {
    let Some(root) = inspect(base)? else {
        return Ok(());
    };
    if !root.is_dir() {
        return Err(Error::Local);
    }
    let mut todo = vec![(base.to_path_buf(), 0)];
    let mut remaining = 32000usize;
    while let Some((dir, depth)) = todo.pop() {
        let mut children = Vec::new();
        let mut login = false;
        let mut metadata = false;
        for entry in fs::read_dir(&dir).map_err(|_| Error::Local)? {
            remaining = remaining.checked_sub(1).ok_or(Error::Local)?;
            let entry = entry.map_err(|_| Error::Local)?;
            let name = entry.file_name();
            if name == ".profile.json" {
                metadata = true;
            }
            if name == "auth.json" || name == ".credentials.json" {
                login = true;
            }
            if depth < 7 && entry.file_type().map_err(|_| Error::Local)?.is_dir() {
                children.push(entry.path());
            }
        }
        if depth == 0 || !(metadata || login) {
            for path in children {
                let info = path.symlink_metadata().map_err(|_| Error::Local)?;
                if !unsafe_link(&info) {
                    todo.push((path, depth + 1));
                }
            }
            continue;
        }
        let relative = dir
            .strip_prefix(base)
            .map_err(|_| Error::Local)?
            .to_str()
            .ok_or(Error::Local)?
            .replace('\\', "/");
        if !metadata
            && registry
                .records
                .iter()
                .any(|m| m.profile.provider == provider && m.profile.destination == relative)
        {
            continue;
        }
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::Local)?
            .to_owned();
        if metadata {
            let bytes = read(&dir.join(".profile.json"))?.ok_or(Error::Local)?;
            let mut entry: Existing = serde_json::from_slice(&bytes).map_err(|_| Error::Local)?;
            entry.profile_path.get_or_insert(relative.clone());
            personal.push((provider, entry));
        }
        personal.push((
            provider,
            Existing {
                name,
                aliases: Vec::new(),
                profile_path: Some(relative),
            },
        ));
    }
    Ok(())
}
