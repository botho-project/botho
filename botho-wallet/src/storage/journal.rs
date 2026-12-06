//! Exclusive publication of a private, durable wallet journal entry.
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    fs::File,
    io::{ErrorKind, Read},
    path::{Component, Path, PathBuf},
};

pub struct PrivateJournal {
    dir: PathBuf,
    _lock: File,
}

impl PrivateJournal {
    /// Lock a per-account directory. Its parent must already exist.
    pub fn open(dir: &Path, create: bool) -> Result<Self> {
        if create {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
            // A concurrent creator might have exited before syncing the parent.
            #[cfg(unix)]
            File::open(dir.parent().context("missing receipt directory parent")?)?.sync_all()?;
        }
        let metadata =
            fs::symlink_metadata(dir).context("opening confidential payment journal directory")?;
        ensure!(
            metadata.is_dir(),
            "invalid confidential payment journal directory"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid takes no arguments and only returns the process identity.
            ensure!(
                metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0,
                "confidential payment journal must be private to its owner"
            );
        }
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let lock = options
            .open(dir.join("lock"))
            .context("opening confidential payment journal lock")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: lock owns this open descriptor until the Journal is dropped.
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(std::io::Error::last_os_error())
                    .context("another process may be using this confidential payment journal");
            }
        }
        Ok(Self {
            dir: dir.to_owned(),
            _lock: lock,
        })
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        let path = Path::new(name);
        ensure!(
            matches!(path.components().next(), Some(Component::Normal(n)) if n == path.as_os_str())
                && name != "lock",
            "invalid journal entry name"
        );
        Ok(self.dir.join(path))
    }

    pub fn read(&self, name: &str, limit: usize) -> Result<Option<Vec<u8>>> {
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = match options.open(self.path(name)?) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut bytes = Vec::new();
        file.take((limit as u64).saturating_add(1))
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= limit, "payment receipt too large");
        Ok(Some(bytes))
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        // Publish directly into the locked directory, preserving the atomic
        // replacement and fsync ordering used for wallet files.
        super::wallet_file::write_private(&self.path(name)?, true, |file| {
            use std::io::Write;
            Ok(file.write_all(bytes)?)
        })
        .context("saving confidential payment receipt")
    }
}
