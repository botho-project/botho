//! Physical backups of an existing node ledger, using the node's LMDB build.
use super::{
    v2::{classify, StoreSchema, CONTEXTS_TABLE, V1_TABLES},
    Ledger,
};
use crate::{block::Block, ledger::lottery_v2::DerivationReads};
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
        let db: Database<Bytes, Bytes> = env
            .open_database(&txn, Some(name))?
            .with_context(|| format!("missing ledger table {name}"))?;
        db.stat(&txn)?;
        Ok(db)
    };
    // Open only existing databases. The normal node constructor can initialize
    // a new store, which would change the evidence being inspected.
    let ledger = Ledger {
        env: env.clone(),
        network,
        blocks_db: table("blocks")?.remap_types(),
        meta_db: table("meta")?,
        utxo_db: table("utxos")?,
        address_index_db: table("address_index")?,
        key_images_db: table("key_images")?,
        tx_index_db: table("tx_index")?,
        cluster_wealth_db: table("cluster_wealth")?,
        bridge_import_clusters_db: table("bridge_import_clusters")?,
        contexts_db: table(CONTEXTS_TABLE)?,
        map_full: Default::default(),
        #[cfg(feature = "ct1")]
        closed_issuance: Default::default(),
    };
    let genesis = ledger.production_view(&txn).genesis_hash()?;
    ensure!(
        genesis == Block::genesis_for_network(network).hash(),
        "wrong network genesis"
    );
    // Use the same monetary, emission controller and tip checks as node
    // recovery, all at the revision whose genesis was verified above.
    let state = ledger.chain_state_in(&txn)?;
    ensure!(
        state.height != 0 || state.tip_hash == genesis,
        "genesis tip disagrees with ledger metadata"
    );
    Ok((state.height, state.tip_hash))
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
    let staging = tempfile::tempdir_in(parent)?;
    let mut file = tempfile::Builder::new()
        .prefix("data.mdb")
        .rand_bytes(0)
        .tempfile_in(staging.path())?;
    env.copy_to_file(file.as_file_mut(), CompactionOption::Enabled)?;
    file.as_file().sync_all()?;
    // The live writer can advance between our source check and LMDB's
    // copy transaction. Verify the actual captured revision before publication.
    verify(staging.path(), network)?;
    file.persist_noclobber(output)
        .with_context(|| format!("publish {}", output.display()))?;
    Ok(())
}
