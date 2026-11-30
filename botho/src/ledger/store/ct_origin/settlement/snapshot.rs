//! V1 public-state snapshot for a non-voting confidential replica.
//!
//! The commitment covers the version, network, committee, height, tip, payload
//! length and nine ordered tables. Certificates follow the committed prefix:
//! different quorum subsets can finalize identical public state. Each one is
//! authenticated against its block on both export and restore.
use super::*;
use crate::{
    consensus::ct::{Committee, MAX_CERT},
    ledger::store::snapshot_v2::META_SNAPSHOT_BASE,
};
use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
};

const MAGIC: &[u8; 8] = b"BTHCTSN\x01";
const HEADER_LEN: usize = 8 + 4 + 32 + 8 + 32 + 8;
const TABLES: [&str; 9] = [
    "blocks",
    "utxos",
    "address_index",
    "key_images",
    "tx_index",
    "cluster_wealth",
    "bridge_import_clusters",
    v2::CONTEXTS_TABLE,
    "meta",
];

#[derive(Serialize)]
pub struct SnapshotReceipt {
    pub height: u64,
    pub tip: String,
    pub state_root: String,
    pub committee: String,
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn read_array<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn header(network: Network, committee: &Committee, height: u64, tip: Hash, size: u64) -> Vec<u8> {
    [
        MAGIC.as_slice(),
        &network.magic_bytes(),
        &committee.digest,
        &height.to_le_bytes(),
        &tip,
        &size.to_le_bytes(),
    ]
    .concat()
}

// Only published ledger state belongs in a transferable snapshot. Source-local
// votes, proposals and pools stay behind. An unfamiliar metadata key requires
// an explicit format decision before any snapshot can be exported.
fn public_meta(key: &[u8]) -> Result<bool> {
    if matches!(key, v2::SCHEMA_KEY | COMMITTEE)
        || [
            b"ct1/scp/cert/".as_slice(),
            b"ct1/scp/signer/",
            PENDING,
            b"ct1/scp/pool/",
            b"ct1/scp/native/",
        ]
        .iter()
        .any(|prefix| key.starts_with(prefix))
    {
        return Ok(false);
    }
    ensure!(
        matches!(
            key,
            META_HEIGHT
                | META_TIP_HASH
                | META_TOTAL_MINED
                | META_FEES_BURNED
                | META_DIFFICULTY
                | META_TOTAL_TX
                | META_EPOCH_TX
                | META_EPOCH_EMISSION
                | META_EPOCH_BURNS
                | META_CURRENT_REWARD
                | META_LOTTERY_POOL
                | META_RECENT_TIMESTAMPS
                | META_SNAPSHOT_BASE
                | b"ct1/fork-height"
                | b"ct1/fork-hash"
        ) || [
            (b"ct1/block/".as_slice(), 8),
            (b"ct1/target/".as_slice(), 32),
            (b"ct1/tx/".as_slice(), 32)
        ]
        .iter()
        .any(|(prefix, n)| key
            .strip_prefix(*prefix)
            .is_some_and(|tail| tail.len() == *n)),
        "unrecognized public snapshot metadata"
    );
    Ok(true)
}

fn receipt(height: u64, tip: Hash, root: Hash, committee: &Committee) -> SnapshotReceipt {
    SnapshotReceipt {
        height,
        tip: hex::encode(tip),
        state_root: hex::encode(root),
        committee: hex::encode(committee.digest),
    }
}

fn hash_prefix(file: &mut (impl Read + Seek), length: u64) -> Result<Hash> {
    file.rewind()?;
    let mut hash = Sha256::new();
    ensure!(
        io::copy(&mut file.take(length), &mut hash)? == length,
        "truncated public snapshot"
    );
    Ok(hash.finalize().into())
}

struct HashingReader<'a, R> {
    reader: &'a mut R,
    hash: &'a mut Sha256,
}

impl<R: Read> Read for HashingReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.reader.read(buf)?;
        self.hash.update(&buf[..count]);
        Ok(count)
    }
}

impl ConfidentialLedger {
    /// Export one committed revision, including every archived body and wallet
    /// index.
    pub fn export_snapshot(&self, output: &Path, config: &Path) -> Result<SnapshotReceipt> {
        let l = &self.inner;
        let c = Committee::load(config, l.network)?;
        let r = l.env.read_txn()?;
        ensure!(
            matches!(
                l.meta_db.get(&r, v2::SCHEMA_KEY)?,
                Some(OLD_CERTIFIED_SCHEMA | CERTIFIED_SCHEMA)
            ),
            "certified snapshot source required"
        );
        ensure!(
            l.meta_db.get(&r, COMMITTEE)? == Some(c.digest.as_slice()),
            "snapshot committee mismatch"
        );
        let state = l.chain_state_in(&r)?;
        ensure!(
            state.height >= c.anchor_height
                && block_at(l.blocks_db, &r, c.anchor_height)?.hash() == c.anchor,
            "snapshot committee anchor mismatch"
        );
        let dir = parent_dir(output);
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        let f = temp.as_file_mut();
        let mut out = BufWriter::new(&mut *f);
        out.write_all(&[0; HEADER_LEN])?;
        let catalog = l
            .env
            .open_database::<Bytes, Bytes>(&r, None)?
            .context("missing snapshot catalog")?;
        ensure!(
            catalog.len(&r)? == TABLES.len() as u64,
            "unrecognized ledger tables"
        );
        for table in TABLES {
            let db = if table == "blocks" {
                l.blocks_db.remap_types::<Bytes, Bytes>()
            } else {
                l.env
                    .open_database::<Bytes, Bytes>(&r, Some(table))?
                    .context("missing snapshot table")?
            };
            for row in db.iter(&r)? {
                let (key, val) = row?;
                if table == "meta" && !public_meta(key)? {
                    continue;
                }
                out.write_all(&u16::try_from(key.len())?.to_le_bytes())?;
                out.write_all(key)?;
                out.write_all(&u64::try_from(val.len())?.to_le_bytes())?;
                out.write_all(val)?;
            }
            out.write_all(&0u16.to_le_bytes())?;
        }
        out.flush()?;
        drop(out);
        let prefix = f.stream_position()?;
        f.rewind()?;
        f.write_all(&header(
            l.network,
            &c,
            state.height,
            state.tip_hash,
            prefix - HEADER_LEN as u64,
        ))?;
        let root = hash_prefix(f, prefix)?;
        let mut out = BufWriter::new(f);
        let mut parent = c.anchor;
        for h in (c.anchor_height..state.height).map(|prev| prev + 1) {
            let block = block_at(l.blocks_db, &r, h)?;
            let raw = l
                .meta_db
                .get(&r, &cert_key(h))?
                .context("missing snapshot certificate")?;
            parent = Self::check_snapshot_block(l, &r, &c, &block, h, parent, raw)?;
            out.write_all(&u32::try_from(raw.len())?.to_le_bytes())?;
            out.write_all(raw)?;
        }
        ensure!(
            parent == state.tip_hash,
            "snapshot tip differs from certified chain"
        );
        out.flush()?;
        drop(out);
        temp.as_file().sync_all()?;
        temp.persist_noclobber(output)?;
        File::open(dir)?.sync_all()?;
        Ok(receipt(state.height, state.tip_hash, root, &c))
    }

    fn check_snapshot_block(
        l: &Ledger,
        txn: &RoTxn<'_>,
        c: &Committee,
        block: &Block,
        height: u64,
        parent: Hash,
        raw: &[u8],
    ) -> Result<Hash> {
        let hash = block.hash();
        ensure!(
            block.height() == height
                && block.header.prev_block_hash == parent
                && c.verify_certificate(raw, height, parent)?.block() == hash,
            "snapshot certificate differs from chain"
        );
        authenticate_body(txn, l.contexts_db, l.meta_db, block)?;
        Ok(hash)
    }

    /// Verify an operator-pinned snapshot and install its database in a new
    /// or empty replica directory. Existing databases are never overwritten.
    pub fn restore_snapshot(
        destination: &Path,
        network: Network,
        input: &Path,
        config: &Path,
        tip: Hash,
        root: Hash,
    ) -> Result<SnapshotReceipt> {
        let c = Committee::load(config, network)?;
        if destination.exists() {
            ensure!(
                destination.is_dir() && fs::read_dir(destination)?.next().is_none(),
                "replica directory is occupied"
            );
        }
        let dir = parent_dir(destination);
        let stage = tempfile::tempdir_in(dir)?;
        let input = File::open(input)?;
        let file_len = input.metadata()?.len();
        let mut input = BufReader::new(input);
        let raw: [u8; HEADER_LEN] = read_array(&mut input)?;
        let height = u64::from_le_bytes(raw[44..52].try_into()?);
        let size = u64::from_le_bytes(raw[84..92].try_into()?);
        ensure!(
            raw.as_slice() == header(network, &c, height, tip, size) && height >= c.anchor_height,
            "snapshot header differs from trusted checkpoint"
        );
        ensure!(
            size <= file_len.saturating_sub(HEADER_LEN as u64),
            "invalid public snapshot size"
        );

        // Check the commitment before creating any tables, and again while
        // streaming rows into private staging in case the open file changes.
        ensure!(
            hash_prefix(&mut input, HEADER_LEN as u64 + size)? == root,
            "snapshot state commitment mismatch"
        );
        input.seek(SeekFrom::Start(HEADER_LEN as u64))?;
        let mut digest = Sha256::new();
        digest.update(raw);
        let rows = HashingReader {
            reader: &mut input,
            hash: &mut digest,
        }
        .take(size);
        Self::restore_tables(stage.path(), rows, &c)?;
        ensure!(
            Hash::from(digest.finalize()) == root,
            "snapshot changed during import"
        );
        {
            let replica = Self::open(stage.path(), network)?;
            let l = &replica.inner;
            let mut w = l.env.write_txn()?;
            let state = l.chain_state_in(&w)?;
            ensure!(
                state.height == height
                    && state.tip_hash == tip
                    && block_at(l.blocks_db, &w, c.anchor_height)?.hash() == c.anchor,
                "restored ledger differs from checkpoint"
            );
            let mut parent = c.anchor;
            for h in (c.anchor_height..height).map(|prev| prev + 1) {
                let len = u32::from_le_bytes(read_array(&mut input)?) as usize;
                ensure!(len <= MAX_CERT, "oversized snapshot certificate");
                let mut cert = vec![0; len];
                input.read_exact(&mut cert)?;
                let block = block_at(l.blocks_db, &w, h)?;
                parent = Self::check_snapshot_block(l, &w, &c, &block, h, parent, &cert)?;
                l.meta_db.put(&mut w, &cert_key(h), &cert)?;
            }
            ensure!(
                parent == tip && input.read(&mut [0])? == 0,
                "snapshot history or length mismatch"
            );
            w.commit()?;
            l.env.force_sync()?;
        }
        if let Err(e) = fs::create_dir(destination) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e.into());
            }
            ensure!(
                fs::read_dir(destination)?.next().is_none(),
                "replica directory is occupied"
            );
        }
        fs::hard_link(stage.path().join("data.mdb"), destination.join("data.mdb"))?;
        File::open(destination)?.sync_all()?;
        File::open(dir)?.sync_all()?;
        Ok(receipt(height, tip, root, &c))
    }

    fn restore_tables(path: &Path, mut rows: io::Take<impl Read>, c: &Committee) -> Result<()> {
        // The private staging directory belongs exclusively to this restore.
        let env = unsafe {
            EnvOpenOptions::new()
                .max_dbs(9)
                .map_size(OPEN_MAP_SIZE)
                .open(path)?
        };
        let mut w = env.write_txn()?;
        for table in TABLES {
            let db = env.create_database::<Bytes, Bytes>(&mut w, Some(table))?;
            let mut previous = Vec::new();
            loop {
                let n = u16::from_le_bytes(read_array(&mut rows)?) as usize;
                if n == 0 {
                    break;
                }
                ensure!(n <= env.max_key_size(), "oversized snapshot key");
                let mut key = vec![0; n];
                rows.read_exact(&mut key)?;
                ensure!(
                    key > previous && (table != "meta" || public_meta(&key)?),
                    "invalid or unordered snapshot row"
                );
                let length = u64::from_le_bytes(read_array(&mut rows)?);
                ensure!(length <= rows.limit(), "truncated snapshot value");
                db.put_reserved(&mut w, &key, length.try_into()?, |out| {
                    if io::copy(&mut rows.by_ref().take(length), out)? != length {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    Ok(())
                })?;
                previous = key;
            }
            if table == "meta" {
                db.put(&mut w, v2::SCHEMA_KEY, CERTIFIED_SCHEMA)?;
                db.put(&mut w, COMMITTEE, &c.digest)?;
            }
        }
        ensure!(rows.limit() == 0, "trailing public snapshot rows");
        w.commit()?;
        env.prepare_for_closing().wait();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_pinned_public_state_at_committee_anchor() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let network = Network::Testnet;
        let native = dir.join("native");
        let original = Ledger::open_for_network(&native, network).unwrap();
        let tip = original.get_chain_state().unwrap().tip_hash;
        drop(original);
        let replica = ConfidentialLedger::fork(&native, &dir.join("source"), network, tip).unwrap();
        let peer = libp2p::identity::Keypair::generate_ed25519()
            .public()
            .to_peer_id();
        let config = dir.join("committee.json");
        fs::write(
            &config,
            serde_json::json!({
                "anchor_height": 0, "anchor_hash": hex::encode(tip), "threshold": 1,
                "members": [format!("/ip4/127.0.0.1/tcp/1/p2p/{peer}")]
            })
            .to_string(),
        )
        .unwrap();
        let c = Committee::load(&config, network).unwrap();
        replica.enroll(c.digest, 0, tip, None).unwrap();
        let snapshot = dir.join("public.snapshot");
        let state = replica.export_snapshot(&snapshot, &config).unwrap();
        let root: Hash = hex::decode(state.state_root).unwrap().try_into().unwrap();
        let dest = dir.join("restored");
        assert!(ConfidentialLedger::restore_snapshot(
            &dest, network, &snapshot, &config, tip, [0; 32]
        )
        .is_err());
        assert!(!dest.exists());
        ConfidentialLedger::restore_snapshot(&dest, network, &snapshot, &config, tip, root)
            .unwrap();
        assert!(ConfidentialLedger::restore_snapshot(
            &dest, network, &snapshot, &config, tip, root
        )
        .is_err());
        let restored = ConfidentialLedger::open(&dest, network).unwrap();
        let exported = dir.join("roundtrip.snapshot");
        restored.export_snapshot(&exported, &config).unwrap();
        assert_eq!(fs::read(exported).unwrap(), fs::read(snapshot).unwrap());
    }

    #[test]
    fn snapshot_metadata_requires_explicit_public_or_local_classification() {
        assert!(!public_meta(b"ct1/scp/signer/local").unwrap());
        assert!(!public_meta(b"ct1/scp/pool/parent").unwrap());
        assert!(public_meta(b"ct1/future-balance").is_err());
        assert!(public_meta(b"ct1/tx/").is_err());
        assert!(public_meta(&tx_key(&[1; 32])).unwrap());
    }
}
