//! Durable local outbox for payments created by the node wallet.
use crate::transaction::Transaction;
use anyhow::{Context, Result};
use bincode::Options;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

pub(crate) const FILE_NAME: &str = "pending_txs.bin";

fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub(crate) enum LockMode {
    Wait,
    Try,
}

// Keep the lock on a stable sibling. Atomic replacement changes the queue
// inode.
fn lock(path: &Path, mode: LockMode) -> Result<File> {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_added_extension("lock"))
        .context("Failed to open the pending transaction lock")?;
    match mode {
        LockMode::Wait => file.lock().context("Failed to lock pending transactions")?,
        LockMode::Try => file
            .try_lock()
            .context("Pending queue cleanup deferred until restart")?,
    }
    Ok(file)
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(directory(path))?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Read a complete snapshot, including queues written by older releases.
pub fn load_pending_txs(path: &Path) -> Result<Vec<Transaction>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).context("Failed to read pending transactions"),
    };
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(bytes.len() as u64)
        .reject_trailing_bytes()
        .deserialize(&bytes)
        .context("Failed to deserialize pending transactions")
}

// Caller holds the sibling lock. Sync the replacement before publishing its
// name.
fn store(path: &Path, transactions: &[Transaction]) -> Result<()> {
    if transactions.is_empty() {
        match fs::remove_file(path) {
            Ok(()) => (),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err).context("Failed to remove pending transactions"),
        }
    } else {
        let mut temp = tempfile::NamedTempFile::new_in(directory(path))?;
        temp.write_all(&bincode::serialize(transactions)?)?;
        temp.as_file().sync_all()?;
        temp.persist(path)
            .context("Failed to replace pending transactions")?;
    }
    sync_directory(path)
}

pub(super) fn reserved_inputs(pending: &[Transaction]) -> HashSet<[u8; 32]> {
    pending.iter().flat_map(Transaction::key_images).collect()
}

pub(super) fn save_pending_tx(path: &Path, tx: &Transaction) -> Result<()> {
    let _lock = lock(path, LockMode::Wait)?;
    let mut pending = load_pending_txs(path)?;
    let hash = tx.hash();
    anyhow::ensure!(
        !pending.iter().any(|entry| entry.hash() == hash),
        "Transaction already in pending queue"
    );
    // Another process can queue a withdrawal while this wallet is signing.
    let reserved = reserved_inputs(&pending);
    anyhow::ensure!(
        tx.key_images()
            .iter()
            .all(|image| !reserved.contains(image)),
        "An input was reserved by another queued withdrawal. Retry with the updated balance."
    );
    pending.push(tx.clone());
    store(path, &pending)
}

/// Remove only the named hashes from the latest queue.
pub(crate) fn remove_hashes(
    path: &Path,
    hashes: &HashSet<[u8; 32]>,
    mode: LockMode,
) -> Result<usize> {
    if hashes.is_empty() {
        return Ok(0);
    }
    let _lock = lock(path, mode)?;
    let mut pending = load_pending_txs(path)?;
    let before = pending.len();
    pending.retain(|tx| !hashes.contains(&tx.hash()));
    if pending.len() != before {
        store(path, &pending)?;
    }
    Ok(before - pending.len())
}

/// Explicitly clear the local queue.
pub fn clear_pending_txs(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let _lock = lock(path, LockMode::Wait)?;
    store(path, &[])
}

#[derive(clap::Subcommand)]
pub enum Action {
    /// List locally queued transaction hashes, one per line
    List,
    /// Stop retrying one local transaction. A broadcast copy can still confirm.
    Forget { tx_hash: String },
}

/// Inspect or retire individual entries without rewriting unrelated payments.
pub fn run(config_path: &Path, action: Action) -> Result<()> {
    let path = directory(config_path).join(FILE_NAME);
    match action {
        Action::List => {
            for tx in load_pending_txs(&path)? {
                println!("{}", hex::encode(tx.hash()));
            }
        }
        Action::Forget { tx_hash } => {
            let mut hash = [0; 32];
            hex::decode_to_slice(tx_hash, &mut hash)
                .context("Expected a full 64-character transaction hash")?;
            let count = remove_hashes(&path, &HashSet::from([hash]), LockMode::Wait)?;
            println!("Removed {count} local queue entries. Previously broadcast payments can still confirm.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transaction::TxInputs;

    fn transaction(fee: u64) -> Transaction {
        Transaction {
            inputs: TxInputs::new(Vec::new()),
            outputs: Vec::new(),
            fee,
            created_at_height: 1,
            settlement: None,
        }
    }

    #[test]
    fn preserves_unreadable_queue_on_append_or_acknowledgement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let tx = transaction(1);
        let valid = bincode::serialize(&vec![tx.clone()]).unwrap();
        for bad in [valid[..valid.len() - 1].to_vec(), [valid, vec![0]].concat()] {
            fs::write(&path, &bad).unwrap();
            assert!(save_pending_tx(&path, &transaction(2)).is_err());
            assert!(remove_hashes(&path, &HashSet::from([tx.hash()]), LockMode::Wait).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
    }

    #[test]
    fn acknowledges_only_confirmed_entries_in_a_legacy_queue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let (first, second) = (transaction(1), transaction(2));
        fs::write(
            &path,
            bincode::serialize(&vec![first.clone(), second.clone()]).unwrap(),
        )
        .unwrap();
        assert!(save_pending_tx(&path, &second).is_err());
        remove_hashes(&path, &HashSet::from([first.hash()]), LockMode::Wait).unwrap();
        assert_eq!(load_pending_txs(&path).unwrap()[0].hash(), second.hash());
        remove_hashes(&path, &HashSet::from([first.hash()]), LockMode::Wait).unwrap();
        assert_eq!(load_pending_txs(&path).unwrap().len(), 1);
        remove_hashes(&path, &HashSet::from([second.hash()]), LockMode::Wait).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn node_cleanup_can_defer_while_a_wallet_writer_has_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let tx = transaction(1);
        save_pending_tx(&path, &tx).unwrap();
        let confirmed = HashSet::from([tx.hash()]);
        let writer = lock(&path, LockMode::Wait).unwrap();
        assert!(remove_hashes(&path, &confirmed, LockMode::Try).is_err());
        assert_eq!(load_pending_txs(&path).unwrap().len(), 1);
        drop(writer);
        assert_eq!(remove_hashes(&path, &confirmed, LockMode::Try).unwrap(), 1);
    }

    #[test]
    fn distinct_transactions_cannot_reserve_the_same_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut first = transaction(1);
        first.inputs = TxInputs::new(vec![crate::transaction::ClsagRingInput {
            ring: Vec::new(),
            key_image: [7; 32],
            commitment_key_image: [0; 32],
            clsag_signature: Vec::new(),
            pseudo_output_amount: 0,
        }]);
        let mut second = first.clone();
        second.fee += 1;
        save_pending_tx(&path, &first).unwrap();
        assert!(save_pending_tx(&path, &second)
            .unwrap_err()
            .to_string()
            .contains("reserved"));
        assert_eq!(load_pending_txs(&path).unwrap()[0].hash(), first.hash());
    }

    #[test]
    fn simultaneous_appends_and_acknowledgement_keep_all_unconfirmed_payments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        save_pending_tx(&path, &transaction(0)).unwrap();
        let writers = 12;
        let barrier = std::sync::Barrier::new(writers + 1);
        std::thread::scope(|scope| {
            for n in 1..=writers {
                let (path, barrier) = (&path, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    save_pending_tx(path, &transaction(n as u64)).unwrap();
                });
            }
            barrier.wait();
            remove_hashes(
                &path,
                &HashSet::from([transaction(0).hash()]),
                LockMode::Wait,
            )
            .unwrap();
        });
        let mut fees: Vec<_> = load_pending_txs(&path)
            .unwrap()
            .into_iter()
            .map(|tx| tx.fee)
            .collect();
        fees.sort_unstable();
        assert_eq!(fees, (1..=writers as u64).collect::<Vec<_>>());
    }
}
