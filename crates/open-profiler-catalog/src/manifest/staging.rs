//! Staging is only entered under the registry lock on an authorized apply.
//! Never sweep a shared config directory or remove anonymous legacy temp names.
use super::{read, Error};
use std::{fs, io::Write, path::Path};
use tempfile::{Builder, NamedTempFile};

pub(super) fn stage(dir: &Path, bytes: &[u8], digest: &[u8; 32]) -> Result<NamedTempFile, Error> {
    // Recover only this exact planned write. A different plan has a different
    // path, and even a matching path must contain a prefix of the reviewed bytes.
    let name = format!(".openprofiler-managed-v1.{}.pending", hex::encode(digest));
    let path = dir.join(&name);
    if let Some(partial) = read(&path)? {
        if !bytes.starts_with(&partial) {
            return Err(Error::Local);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = path.symlink_metadata().map_err(|_| Error::Local)?;
            if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
                return Err(Error::Local);
            }
        }
        fs::remove_file(&path).map_err(|_| Error::Local)?;
    }
    let mut builder = Builder::new();
    builder.prefix(&name).rand_bytes(0);
    #[cfg(target_os = "linux")]
    if let Some(tmp) = anonymous(dir, &builder, bytes)? {
        return Ok(tmp);
    }
    named(dir, &builder, bytes)
}

fn named(dir: &Path, builder: &Builder<'_, '_>, bytes: &[u8]) -> Result<NamedTempFile, Error> {
    // Exclusive creation. A handled error drops the guard. After a hard stop
    // the next matching, confirmed import can reclaim this specific prefix.
    let mut tmp = builder.tempfile_in(dir).map_err(|_| Error::Local)?;
    tmp.write_all(bytes).map_err(|_| Error::Local)?;
    tmp.as_file().sync_all().map_err(|_| Error::Local)?;
    Ok(tmp)
}

#[cfg(target_os = "linux")]
fn anonymous(
    dir: &Path,
    builder: &Builder<'_, '_>,
    bytes: &[u8],
) -> Result<Option<NamedTempFile>, Error> {
    use rustix::{
        fs::{linkat, open, AtFlags, Mode, OFlags, CWD},
        io::Errno,
    };
    use std::{fs::File, os::fd::AsRawFd};

    // No directory entry while writing, even if SIGXFSZ or SIGKILL prevents Drop.
    let flags = OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mut file = match open(dir, flags, Mode::RUSR | Mode::WUSR) {
        Ok(fd) => File::from(fd),
        Err(Errno::OPNOTSUPP | Errno::ISDIR | Errno::NOENT) => return Ok(None),
        Err(_) => return Err(Error::Local),
    };
    file.write_all(bytes).map_err(|_| Error::Local)?;
    file.sync_all().map_err(|_| Error::Local)?;
    // Link the completed inode without replacing any file. The existing
    // persist/persist_noclobber step still checks and commits the registry.
    let source = format!("/proc/self/fd/{}", file.as_raw_fd());
    let tmp = builder.make_in(dir, |path| {
        let handle = file.try_clone()?;
        linkat(CWD, source.as_str(), CWD, path, AtFlags::SYMLINK_FOLLOW)?;
        Ok(handle)
    });
    match tmp {
        Ok(tmp) => Ok(Some(tmp)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None), // no procfs
        Err(_) => Err(Error::Local),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    const DATA: &[u8] = br#"{"version":1,"records":[]}"#;
    fn pending(dir: &Path) -> (std::path::PathBuf, [u8; 32]) {
        let digest = Sha256::digest(DATA).into();
        (
            dir.join(format!(
                ".openprofiler-managed-v1.{}.pending",
                hex::encode(digest)
            )),
            digest,
        )
    }

    #[test]
    fn retry_replaces_only_its_own_interrupted_write() {
        let dir = tempfile::tempdir().unwrap();
        let (path, hash) = pending(dir.path());
        let unrelated = dir.path().join(".openprofiler-managed-v1.other.pending");
        fs::write(&unrelated, b"other").unwrap();
        // Keep the named fallback on disk as if the process never ran Drop.
        let mut builder = Builder::new();
        builder.prefix(path.file_name().unwrap()).rand_bytes(0);
        let partial = named(dir.path(), &builder, &DATA[..12]).unwrap();
        partial.keep().unwrap();
        let tmp = stage(dir.path(), DATA, &hash).unwrap();
        assert_eq!(fs::read(tmp.path()).unwrap(), DATA);
        drop(tmp);
        assert!(!path.exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"other");
    }

    #[test]
    fn unrelated_contents_at_the_staging_path_are_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let (path, hash) = pending(dir.path());
        fs::write(&path, b"other").unwrap();
        assert!(matches!(stage(dir.path(), DATA, &hash), Err(Error::Local)));
        assert_eq!(fs::read(path).unwrap(), b"other");
    }

    #[cfg(unix)]
    #[test]
    fn staging_does_not_reclaim_hardlinks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (path, hash) = pending(dir.path());
        let other = dir.path().join("other");
        fs::write(&other, DATA).unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&other, &path).unwrap();
        assert!(matches!(stage(dir.path(), DATA, &hash), Err(Error::Local)));
        assert_eq!(fs::read(path).unwrap(), DATA);
    }

    #[cfg(unix)]
    #[test]
    fn staging_does_not_follow_or_remove_links() {
        let dir = tempfile::tempdir().unwrap();
        let (path, hash) = pending(dir.path());
        let original = dir.path().join("personal");
        fs::write(&original, DATA).unwrap();
        std::os::unix::fs::symlink(&original, &path).unwrap();
        assert!(matches!(stage(dir.path(), DATA, &hash), Err(Error::Local)));
        assert!(path.is_symlink());
        assert_eq!(fs::read(original).unwrap(), DATA);
    }
}
