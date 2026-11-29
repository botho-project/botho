//! Persist our most recent vote before it can leave this process. A restarted
//! signer replays that exact statement and waits for a certificate for the
//! interrupted slot.
use super::*;
use std::{ffi::OsString, fs::OpenOptions, io::Write};
#[derive(Serialize, Deserialize)]
pub(super) struct Record {
    committee: Hash,
    height: u64,
    parent: Hash,
    statement: Statement,
}
pub(super) struct Journal {
    path: PathBuf,
    _lock: fs::File,
    pub latest: Option<Record>,
}
fn sibling(key: &Path, suffix: &str) -> PathBuf {
    let mut path = OsString::from(key);
    path.push(suffix);
    PathBuf::from(path)
}
impl Journal {
    pub fn open(key: &Path) -> Result<Self> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(sibling(key, ".ct1.lock"))?;
        lock.try_lock()
            .context("validator signing key is already in use")?;
        let path = sibling(key, ".ct1-vote");
        let latest = match fs::read(&path) {
            Ok(b) => Some(decode(&b, MAX_STATEMENT + 512)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            path,
            _lock: lock,
            latest,
        })
    }
    pub fn recover(
        &self,
        c: &Committee,
        height: u64,
        parent: Hash,
        key: Hash,
        ledger: &ConfidentialLedger,
    ) -> Result<Option<Statement>> {
        let Some(r) = &self.latest else {
            return Ok(None);
        };
        ensure!(
            r.committee == c.digest && r.statement.key == key && r.height <= height,
            "signer journal differs from committee, key or ledger height"
        );
        let statement = r.statement.verify(c, r.height, r.parent)?;
        ensure!(r.height > c.anchor_height, "journal predates committee");
        if r.height < height {
            let block = ledger.block(r.height)?;
            ensure!(
                block.header.prev_block_hash == r.parent
                    && externalized(&statement).is_none_or(|h| h == block.hash()),
                "persisted vote conflicts with local certified history"
            );
            return Ok(None);
        }
        ensure!(
            r.parent == parent,
            "signer journal names a different parent"
        );
        Ok(Some(r.statement.clone()))
    }
    pub fn record(
        &mut self,
        c: &Committee,
        height: u64,
        parent: Hash,
        statement: Statement,
    ) -> Result<()> {
        let record = Record {
            committee: c.digest,
            height,
            parent,
            statement,
        };
        let parent_dir = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut tmp = tempfile::NamedTempFile::new_in(parent_dir)?;
        tmp.write_all(&bincode::serialize(&record)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path)?;
        fs::File::open(parent_dir)?.sync_all()?;
        self.latest = Some(record);
        Ok(())
    }
}
