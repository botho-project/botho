//! Physical backups of an existing node ledger, using the node's LMDB build.
use super::store::v2::{classify, StoreSchema, CONTEXTS_TABLE, V1_TABLES};
use crate::block::Block;
use anyhow::{ensure, Context, Result};
use bth_transaction_types::constants::Network;
use heed::{types::Bytes, CompactionOption, Database, Env, EnvFlags, EnvOpenOptions};
use std::path::Path;

fn open(path: &Path) -> Result<Env> {
    ensure!(
        path.join("data.mdb").is_file(),
        "missing data.mdb in {}",
        path.display()
    );
    // SAFETY: use ordinary interprocess LMDB locks and never modify mapped
    // pages or change the environment's map size. The node can keep writing.
    unsafe {
        EnvOpenOptions::new()
            .max_dbs((V1_TABLES.len() + 1) as u32)
            .flags(EnvFlags::READ_ONLY)
            .open(path)
    }
    .with_context(|| format!("open ledger read-only at {}", path.display()))
}

fn check(env: &Env, path: &Path, network: Network) -> Result<(u64, [u8; 32])> {
    let txn = env.read_txn()?;
    ensure!(
        classify(env, &txn, path)? == StoreSchema::V2,
        "uninitialized ledger"
    );
    let table = |name: &str| -> Result<Database<Bytes, Bytes>> {
        env.open_database(&txn, Some(name))?
            .with_context(|| format!("missing ledger table {name}"))
    };
    for name in V1_TABLES.iter().copied().chain([CONTEXTS_TABLE]) {
        table(name)?.stat(&txn)?;
    }
    let meta = table("meta")?;
    let blocks = table("blocks")?;
    let height = u64::from_le_bytes(
        meta.get(&txn, b"height")?
            .context("missing height")?
            .try_into()?,
    );
    let tip_hash: [u8; 32] = meta
        .get(&txn, b"tip_hash")?
        .context("missing tip hash")?
        .try_into()?;
    let block_at = |key: u64| -> Result<Block> {
        let bytes = blocks
            .get(&txn, &key.to_le_bytes())?
            .with_context(|| format!("missing block {key}"))?;
        Ok(bincode::deserialize(bytes)?)
    };
    ensure!(
        block_at(0)?.hash() == Block::genesis_for_network(network).hash(),
        "wrong network genesis"
    );
    let tip = block_at(height)?;
    ensure!(
        tip.header.height == height && tip.hash() == tip_hash,
        "tip disagrees with ledger metadata"
    );
    Ok((height, tip_hash))
}

/// Read the committed chain identity without initializing or repairing any
/// records.
pub fn verify(path: &Path, network: Network) -> Result<(u64, [u8; 32])> {
    check(&open(path)?, path, network)
}

/// Copy a consistent committed state. Publish the destination only after the
/// copy succeeds. LMDB regenerates its lock file on the restore host.
pub fn copy(source: &Path, output: &Path, network: Network) -> Result<()> {
    let env = open(source)?;
    check(&env, source, network)?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    env.copy_to_file(file.as_file_mut(), CompactionOption::Enabled)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(output)
        .with_context(|| format!("publish {}", output.display()))?;
    Ok(())
}
