//! A signed local SCP checkpoint is durable beside the key and in the ledger
//! before its outgoing statement can leave the process.
use super::*;
use bth_consensus_scp::slot_state::SlotCheckpoint;
use std::{ffi::OsString, fs::OpenOptions, io::Write};

const MAGIC: &[u8] = b"Botho CT1 local SCP checkpoint v2\0";
use crate::consensus::ct::MAX_CHECKPOINT as LIMIT;

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    committee: Hash,
    height: u64,
    parent: Hash,
    statement: Statement,
}
#[derive(Serialize, Deserialize)]
struct Saved {
    previous: Option<Hash>,
    record: Record,
    slot: SlotCheckpoint<Hash>,
}

enum Version {
    Legacy(Record),
    Current(Box<Saved>),
}
impl Version {
    fn record(&self) -> &Record {
        match self {
            Self::Legacy(r) => r,
            Self::Current(s) => &s.record,
        }
    }
    fn previous(&self) -> Option<Hash> {
        match self {
            Self::Legacy(_) => None,
            Self::Current(s) => s.previous,
        }
    }
    fn decode(raw: &[u8], public: &identity::PublicKey) -> Result<Self> {
        ensure!(raw.len() <= LIMIT, "signer checkpoint exceeds size limit");
        if !raw.starts_with(MAGIC) {
            return Ok(Self::Legacy(decode(raw, MAX_STATEMENT + 512)?));
        }
        let (sig, body) = raw[MAGIC.len()..]
            .split_at_checked(64)
            .context("truncated signer checkpoint")?;
        ensure!(
            public.verify(&[MAGIC, body].concat(), sig),
            "invalid local checkpoint signature"
        );
        Ok(Self::Current(Box::new(decode(body, LIMIT)?)))
    }
}
fn sibling(key: &Path, suffix: &str) -> PathBuf {
    let mut p = OsString::from(key);
    p.push(suffix);
    PathBuf::from(p)
}
fn digest(bytes: &[u8]) -> Hash {
    sha2::Sha256::digest(bytes).into()
}
fn atomic_save(path: &Path, raw: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(raw)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
pub(super) struct Journal<'a> {
    path: PathBuf,
    _lock: fs::File,
    ledger: &'a ConfidentialLedger,
    key: Hash,
    latest: Option<Version>,
    head: Option<Hash>,
    repair_file: Option<Vec<u8>>,
    repair_ledger: Option<Vec<u8>>,
}

impl<'a> Journal<'a> {
    pub fn open(
        path: &Path,
        k: &identity::Keypair,
        ledger: &'a ConfidentialLedger,
    ) -> Result<Self> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(sibling(path, ".ct1.lock"))?;
        lock.try_lock()
            .context("validator signing key is already in use")?;
        let public = k.public();
        let key = public.clone().try_into_ed25519()?.to_bytes();
        let path = sibling(path, ".ct1-vote");
        let file = match fs::File::open(&path) {
            Ok(file) => {
                let mut buf = Vec::new();
                file.take(LIMIT as u64 + 1).read_to_end(&mut buf)?;
                Some(buf)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let db = ledger.signer_checkpoint(&key)?;
        ensure!(
            db.as_deref().is_none_or(|b| b.starts_with(MAGIC)),
            "invalid ledger signer checkpoint format"
        );
        let head = db.as_deref().map(digest);
        let disk = file
            .as_deref()
            .map(|b| Version::decode(b, &public))
            .transpose()?;
        let mut repair_file = None;
        let mut repair_ledger = None;
        let latest = if file == db {
            disk
        } else {
            let stored = db
                .as_deref()
                .map(|b| Version::decode(b, &public))
                .transpose()?;
            match (disk, stored) {
                (Some(Version::Legacy(r)), None) => Some(Version::Legacy(r)),
                (Some(v), _) if v.previous() == head => {
                    repair_ledger = file;
                    Some(v)
                }
                (disk, Some(v))
                    if disk.is_none() || v.previous() == file.as_deref().map(digest) =>
                {
                    repair_file = db;
                    Some(v)
                }
                _ => bail!("signer file and ledger checkpoints have no verified direct succession"),
            }
        };
        Ok(Self {
            path,
            _lock: lock,
            ledger,
            key,
            latest,
            head,
            repair_file,
            repair_ledger,
        })
    }

    /// Reconcile a missing copy or a crash between the two durable writes.
    /// Call after checking the recovered statement and enrolled ledger tip.
    pub fn finish_recovery(&mut self, committee: Hash) -> Result<()> {
        if let Some(raw) = self.repair_file.take() {
            atomic_save(&self.path, &raw)?
        }
        if let Some(raw) = self.repair_ledger.take() {
            self.ledger
                .store_signer_checkpoint(&self.key, committee, self.head, &raw)?;
            self.head = Some(digest(&raw));
        }
        Ok(())
    }
    pub fn slot(&self) -> Option<SlotCheckpoint<Hash>> {
        match self.latest.as_ref()? {
            Version::Current(s) => Some(s.slot.clone()),
            Version::Legacy(_) => None,
        }
    }
    pub fn recover(
        &self,
        c: &Committee,
        height: u64,
        parent: Hash,
        key: Hash,
        ledger: &ConfidentialLedger,
    ) -> Result<Option<Statement>> {
        let Some(r) = self.latest.as_ref().map(Version::record) else {
            return Ok(None);
        };
        ensure!(
            r.committee == c.digest && r.statement.key == key && r.height <= height,
            "signer journal differs from committee, key or ledger height"
        );
        let msg = r.statement.verify(c, r.height, r.parent)?;
        ensure!(r.height > c.anchor_height, "journal predates committee");
        if r.height < height {
            let block = ledger.block(r.height)?;
            ensure!(
                block.header.prev_block_hash == r.parent
                    && externalized(&msg).is_none_or(|h| h == block.hash()),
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
        slot: SlotCheckpoint<Hash>,
        key: &identity::Keypair,
    ) -> Result<()> {
        let saved = Saved {
            previous: self.head,
            record: Record {
                committee: c.digest,
                height,
                parent,
                statement,
            },
            slot,
        };
        let body = bincode::serialize(&saved)?;
        let signature = key.sign(&[MAGIC, &body].concat())?;
        let raw = [MAGIC, &signature, &body].concat();
        ensure!(raw.len() <= LIMIT, "local checkpoint exceeds size limit");
        atomic_save(&self.path, &raw)?;
        self.ledger
            .store_signer_checkpoint(&self.key, c.digest, self.head, &raw)?;
        self.head = Some(digest(&raw));
        self.latest = Some(Version::Current(Box::new(saved)));
        Ok(())
    }
}
