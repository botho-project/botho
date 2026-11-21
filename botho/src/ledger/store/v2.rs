//! Production V2 ledger schema (`botho.ledger.2`, #1286 P2).
//!
//! A fresh [`Ledger`] is marked `botho.ledger.2` and carries a
//! `derivation_contexts` table (outpoint -> [`StoredContext`]) written in the
//! same LMDB transaction as each output. Unmarked non-empty (V1) stores and
//! every other marker are refused at open (D0: no migration, no dual rule
//! set). Since protocol 7.0.0 (#1640, P3) the [`ProductionView`] adapter is
//! what the live block path validates against (`Ledger::add_block`) and what
//! the V2 producer ([`Ledger::seal_block`]) derives payouts from, through the
//! shared [`lottery_v2`](crate::ledger::lottery_v2) rules.
use super::{
    validation::{self, ReadPolicy, ValidationReads},
    *,
};
use crate::ledger::lottery_v2::{fixed, DerivationReads, StoredContext};
use heed::RoTxn;

mod supply;

/// Native node-wallet discovery/recovery through these contexts (#1286 P7).
pub(in crate::ledger) mod wallet;

/// Authenticated detached native-wallet witness (#1499, #1286 P10). Inactive.
pub(in crate::ledger) mod detached;

/// Metadata key holding the storage-schema marker. Shared with the private
/// experimental stores, whose (different) markers are therefore refused here
/// by exact comparison.
pub(in crate::ledger) const SCHEMA_KEY: &[u8] = b"storage_schema";
/// The production V2 schema marker.
pub(in crate::ledger) const LEDGER_SCHEMA_V2: &[u8] = b"botho.ledger.2";
/// Table name of the per-output derivation contexts.
pub(in crate::ledger) const CONTEXTS_TABLE: &str = "derivation_contexts";

/// Every table a V1 ledger could have written. A store in which any of these
/// holds a row, but which carries no marker, is an unmarked V1 store.
const V1_TABLES: [&str; 8] = [
    "blocks",
    "meta",
    "utxos",
    "address_index",
    "key_images",
    "tx_index",
    "cluster_wealth",
    "bridge_import_clusters",
];

fn db_op(operation: &'static str) -> impl FnOnce(heed::Error) -> LedgerError {
    move |e| LedgerError::Database(format!("{operation}: {e}"))
}

/// How an opened environment must be treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ledger) enum StoreSchema {
    /// No table holds a row: initialize as `botho.ledger.2` in this txn.
    Fresh,
    /// Exactly marked `botho.ledger.2`.
    V2,
}

/// Operator-facing refusal for an unmarked, non-empty (pre-7.0.0) store.
pub(in crate::ledger) fn v1_store_refusal(path: &Path) -> LedgerError {
    LedgerError::UnsupportedSchema(format!(
        "the ledger at {} is an unmarked V1 ledger store (written before the \
         botho.ledger.2 schema). This binary refuses V1 ledgers: there is no \
         migration (protocol 7.0.0 starts fresh chains from genesis, #1286). \
         Stop the node, wipe/reset the ledger by deleting that directory, and \
         restart to resync from genesis",
        path.display()
    ))
}

/// Operator-facing refusal for a `botho.ledger.2` store past genesis that
/// carries no median-time-past window: it was written by a pre-8.0.0 binary
/// (#1848).
pub(in crate::ledger) fn pre_protocol_8_refusal(path: &Path) -> LedgerError {
    LedgerError::UnsupportedSchema(format!(
        "the ledger at {} was written before protocol 8.0.0: it has blocks but no \
         median-time-past window (#1848). There is no migration (protocol 8.0.0 \
         starts fresh chains from genesis). Stop the node, wipe/reset the ledger \
         by deleting that directory, and restart to resync from genesis",
        path.display()
    ))
}

/// Classify the store inside the opening write transaction, BEFORE any table
/// creation or initialization write. Returning an error aborts that
/// transaction, so a refused store is left byte-for-byte untouched.
pub(in crate::ledger) fn classify(
    env: &Env,
    txn: &RwTxn<'_>,
    path: &Path,
) -> Result<StoreSchema, LedgerError> {
    let meta: Option<Database<Bytes, Bytes>> = env
        .open_database(txn, Some("meta"))
        .map_err(db_op("schema open metadata"))?;
    if let Some(meta) = meta {
        if let Some(marker) = meta
            .get(txn, SCHEMA_KEY)
            .map_err(db_op("schema read marker"))?
        {
            if marker != LEDGER_SCHEMA_V2 {
                return Err(LedgerError::UnsupportedSchema(format!(
                    "the ledger at {} carries storage marker {:?} (hex {}), not {:?}; \
                     refusing to open it as a production ledger",
                    path.display(),
                    String::from_utf8_lossy(marker),
                    hex::encode(marker),
                    String::from_utf8_lossy(LEDGER_SCHEMA_V2),
                )));
            }
            let contexts: Option<Database<Bytes, Bytes>> = env
                .open_database(txn, Some(CONTEXTS_TABLE))
                .map_err(db_op("schema open contexts"))?;
            if contexts.is_none() {
                return Err(LedgerError::InconsistentRecord(
                    "botho.ledger.2 store is missing its derivation_contexts table".into(),
                ));
            }
            // Protocol 8.0.0 (#1848): every block write since 8.0.0 persists
            // the median-time-past window, so a store past genesis without
            // it was written by a 7.x binary. Its blocks were accepted under
            // the old timestamp rules and its window cannot be trusted to
            // exist; refuse it like an unmarked V1 store (the 8.0.0 reset is
            // fresh-chain only). A genesis-only store has an empty window.
            let height = meta
                .get(txn, META_HEIGHT)
                .map_err(db_op("schema read height"))?
                .map(|b| fixed(b).map(u64::from_le_bytes))
                .transpose()?
                .unwrap_or(0);
            if height > 0
                && meta
                    .get(txn, META_RECENT_TIMESTAMPS)
                    .map_err(db_op("schema read timestamp window"))?
                    .is_none()
            {
                return Err(pre_protocol_8_refusal(path));
            }
            return Ok(StoreSchema::V2);
        }
    }
    for name in V1_TABLES.iter().copied().chain([CONTEXTS_TABLE]) {
        let table: Option<Database<Bytes, Bytes>> = env
            .open_database(txn, Some(name))
            .map_err(db_op("schema open table"))?;
        if let Some(table) = table {
            if !table
                .is_empty(txn)
                .map_err(db_op("schema table emptiness"))?
            {
                return Err(v1_store_refusal(path));
            }
        }
    }
    Ok(StoreSchema::Fresh)
}

/// Whether `height` lies strictly between genesis and the V2 snapshot this
/// ledger was restored from (blocks the restored ledger does not hold).
fn below_snapshot_base(ledger: &Ledger, txn: &RoTxn<'_>, height: u64) -> Result<bool, LedgerError> {
    Ok(ledger
        .snapshot_base_in(txn)?
        .is_some_and(|base| height > 0 && height < base))
}

/// Strict context read inside `txn`: a missing context is
/// [`LedgerError::MissingContext`], never a default. The context must agree
/// with its persisted output (identity, creation height, index shape).
pub(in crate::ledger) fn read_context(
    ledger: &Ledger,
    txn: &RoTxn<'_>,
    id: &UtxoId,
) -> Result<(Utxo, StoredContext), LedgerError> {
    read_context_with(ledger, txn, id, &mut |height| {
        stored_block_hash(ledger, txn, height)
    })
}

/// The hash of the block stored at `height` in `txn`, `None` if no block is
/// stored there (#1670 §2).
///
/// Decodes only the [`BlockHeader`] (the block's identity: `Block::hash` is
/// `header.hash()`), never the transactions, payouts or ciphertexts behind
/// it. `Block` is bincode-encoded with fixint integers and the header as its
/// first field, so the header is a fixed-width prefix of the stored row and
/// decoding it from that prefix yields exactly the header a full decode
/// would. Fails closed: a row too short for a header, or one whose header
/// does not decode, is an error, never `None`. (Corruption strictly inside
/// the body does not change the identity checked here; every reader that
/// consumes the body still decodes it strictly.)
pub(in crate::ledger) fn stored_block_hash(
    ledger: &Ledger,
    txn: &RoTxn<'_>,
    height: u64,
) -> Result<Option<[u8; 32]>, LedgerError> {
    use bincode::Options;
    let Some(bytes) = ledger
        .blocks_db
        .get(txn, &height)
        .map_err(db_op("read payout creating block"))?
    else {
        return Ok(None);
    };
    let header: crate::block::BlockHeader = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .allow_trailing_bytes()
        .deserialize(bytes)
        .map_err(|e| LedgerError::StorageEncoding(format!("creating block header: {e}")))?;
    if header.height != height {
        return Err(LedgerError::InconsistentRecord(
            "creating block key/height".into(),
        ));
    }
    Ok(Some(header.hash()))
}

#[cfg(test)]
thread_local! {
    /// UNIT-TEST ONLY: number of strict candidate scans started on this
    /// thread (#1670 §1 tests assert a rejected fork block never scans).
    pub(in crate::ledger) static STRICT_SCANS: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
    /// UNIT-TEST ONLY: creating-block hash lookups made by strict scans on
    /// this thread (#1670 §2 tests assert at most one per block per scan).
    pub(in crate::ledger) static SCAN_BLOCK_LOOKUPS: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

/// [`read_context`] with the lottery creating-block lookup supplied by the
/// caller: `creating_hash(height)` must return the hash of the block stored
/// at `height` in the SAME `txn`, `None` if no block is stored there, or an
/// error. Lets a caller that already decoded that block in `txn` skip
/// re-decoding it per payout. A `None` is judged HERE, for every caller: it
/// is accepted only strictly below a V2 snapshot base (#1646), otherwise it
/// is [`LedgerError::InconsistentRecord`].
pub(super) fn read_context_with(
    ledger: &Ledger,
    txn: &RoTxn<'_>,
    id: &UtxoId,
    creating_hash: &mut dyn FnMut(u64) -> Result<Option<[u8; 32]>, LedgerError>,
) -> Result<(Utxo, StoredContext), LedgerError> {
    let key = id.to_bytes();
    let context = read_stored_context(ledger, txn, &key)?;
    let utxo: Utxo = crate::ledger::experimental::decode(
        ledger
            .utxo_db
            .get(txn, &key)
            .map_err(db_op("read context output"))?
            .ok_or_else(|| {
                LedgerError::InconsistentRecord("derivation context without output".into())
            })?,
    )?;
    check_context(ledger, txn, id, &utxo, &context, creating_hash)?;
    Ok((utxo, context))
}

fn read_stored_context(
    ledger: &Ledger,
    txn: &RoTxn<'_>,
    key: &[u8],
) -> Result<StoredContext, LedgerError> {
    StoredContext::decode(
        ledger
            .contexts_db
            .get(txn, key)
            .map_err(db_op("read derivation context"))?
            .ok_or_else(|| LedgerError::MissingContext(hex::encode(key)))?,
    )
}

/// The strict context check of one candidate row the scan already read and
/// strictly decoded from `txn` (`validation::candidate_record` checks the row
/// key equals `utxo.id`): the SAME checks as [`read_context_with`] against
/// that output, without re-reading and re-decoding it.
fn check_scanned_context(
    ledger: &Ledger,
    txn: &RoTxn<'_>,
    utxo: &Utxo,
    creating_hash: &mut dyn FnMut(u64) -> Result<Option<[u8; 32]>, LedgerError>,
) -> Result<(), LedgerError> {
    let context = read_stored_context(ledger, txn, &utxo.id.to_bytes())?;
    check_context(ledger, txn, &utxo.id, utxo, &context, creating_hash)
}

/// Agreement of a persisted output with its derivation context (identity,
/// creation height, index shape and, for a payout, its creating block).
fn check_context(
    ledger: &Ledger,
    txn: &RoTxn<'_>,
    id: &UtxoId,
    utxo: &Utxo,
    context: &StoredContext,
    creating_hash: &mut dyn FnMut(u64) -> Result<Option<[u8; 32]>, LedgerError>,
) -> Result<(), LedgerError> {
    if utxo.id != *id || utxo.created_at != context.height() {
        return Err(LedgerError::InconsistentRecord(
            "output identity/height disagrees with its derivation context".into(),
        ));
    }
    match context {
        StoredContext::Direct { base_index, .. } if *base_index != id.output_index => {
            return Err(LedgerError::InconsistentRecord(
                "direct context base index".into(),
            ))
        }
        StoredContext::Lottery { ordinal, .. } => {
            // Payout outpoints are (creating block hash, 1 + ordinal).
            if ordinal.checked_add(1) != Some(id.output_index) {
                return Err(LedgerError::InconsistentRecord(
                    "lottery context ordinal/index".into(),
                ));
            }
            match creating_hash(context.height())? {
                Some(hash) if hash == id.tx_hash => {}
                Some(_) => {
                    return Err(LedgerError::InconsistentRecord(
                        "lottery context creating block".into(),
                    ))
                }
                // A ledger restored from a V2 snapshot (#1646) holds no
                // blocks strictly between genesis and the snapshot tip; a
                // payout created there was checked against the snapshot's
                // verified commitment at load instead. Anything else missing
                // its creating block is inconsistent.
                None if below_snapshot_base(ledger, txn, context.height())? => {}
                None => {
                    return Err(LedgerError::InconsistentRecord(
                        "missing payout creating block".into(),
                    ))
                }
            }
        }
        StoredContext::Direct { .. } => {}
    }
    Ok(())
}

// `get_derivation_context` is consumed by tests until P4 (RPC) reads it.
#[allow(dead_code)]
impl Ledger {
    /// The persisted derivation context of `id` (strict; #1286 P2).
    ///
    /// A missing context is [`LedgerError::MissingContext`] and corruption is
    /// an error; neither is ever replaced by a default (Direct/zero tweak).
    pub(in crate::ledger) fn get_derivation_context(
        &self,
        id: &UtxoId,
    ) -> Result<StoredContext, LedgerError> {
        let txn = self.env.read_txn().map_err(db_op("context read txn"))?;
        read_context(self, &txn, id).map(|(_, c)| c)
    }

    /// Pin one read transaction as the pre-state for the shared V2 rules.
    pub(in crate::ledger) fn production_view<'a, 'env>(
        &'a self,
        txn: &'a RoTxn<'env>,
    ) -> ProductionView<'a, 'env> {
        ProductionView { ledger: self, txn }
    }

    /// TEST/DRT ONLY: identify whether a candidate passes the pre-writer V2
    /// stage. This read-only result grants no authority to commit a block.
    #[cfg(feature = "test-fixtures")]
    pub(in crate::ledger) fn fixture_validate_v2_structure(
        &self,
        block: &Block,
    ) -> Result<(), LedgerError> {
        let txn = self.env.read_txn().map_err(db_op("oracle precheck txn"))?;
        let state = self.chain_state_in(&txn)?;
        crate::ledger::lottery_v2::validate_block(&self.production_view(&txn), block, &state)
            .map(|_| ())
    }

    /// The V2 block-body producer (protocol 7.0.0, #1286 P3, #1640).
    ///
    /// Takes a block whose header, minting tx and ordinary transactions are
    /// final, draws the lottery over ONE pinned pre-state, derives every
    /// payout record through the shared rules (`lottery_v2::derive`: a fresh,
    /// independently keyed target per award; the winner's one-time target is
    /// never copied), writes the payouts and the lottery summary, and sets
    /// `header.tx_root` to the V2 body root. The block hash therefore commits
    /// to the payouts; the PoW preimage does not include `tx_root`
    /// (`BlockHeader::pow_hash`), so sealing never invalidates the PoW.
    ///
    /// Deterministic: every node that seals the same externalized block over
    /// the same pre-state produces byte-identical output. The result grants
    /// no authority to write; [`Ledger::add_block`] validates it from
    /// scratch. Errors (wrong parent/height, a strict-read failure) are
    /// returned, never papered over with a lottery-free fallback.
    pub fn seal_block(&self, block: Block) -> Result<Block, LedgerError> {
        let txn = self.env.read_txn().map_err(db_op("seal read txn"))?;
        let view = self.production_view(&txn);
        let (height, tip) = (view.height()?, view.tip_hash()?);
        // Same wording as `add_block`'s pre-checks, so operator evidence
        // (consensus-failure markers, logs) reads the same whether the
        // producer or the validator refused the block.
        let expected = height.checked_add(1);
        let mismatch = if expected != Some(block.height()) {
            Some(format!(
                "Expected height {}, got {}",
                height.saturating_add(1),
                block.height()
            ))
        } else if block.header.prev_block_hash != tip {
            Some("Previous block hash mismatch".to_string())
        } else {
            None
        };
        if let Some(mismatch) = mismatch {
            return Err(LedgerError::InvalidBlock(format!(
                "{mismatch} (V2 producer pre-state: block {} on parent {}, tip {} at height {})",
                block.height(),
                hex::encode(&block.header.prev_block_hash[..8]),
                hex::encode(&tip[..8]),
                height
            )));
        }
        let (block, _records) = crate::ledger::lottery_v2::derive(&view, block)?;
        Ok(block)
    }

    /// Check one transfer against every per-transaction block rule for the
    /// block built on `parent` (#1920): height `parent_height + 1`, whose
    /// `prev_block_hash` is `parent_hash`.
    ///
    /// That is the block `add_block` would accept on that parent (it requires
    /// `height == tip + 1` and `prev_block_hash == tip`), and the height
    /// [`BlockBuilder::finalize_for_apply`] filters at. The height is taken
    /// from the parent, never from an SCP slot index, which can run ahead of
    /// the ledger height (#421 drift).
    ///
    /// All reads come from one pinned read transaction, the same
    /// [`ProductionView`] block application validates against, so the verdict
    /// is exactly the one `add_block` would reach for that transaction in that
    /// block. If the tip is not `parent` (behind it, past it, or on another
    /// branch), that pre-state is not available here and the result is
    /// [`TransferBlockCheck::NotAtParent`], never a verdict.
    ///
    /// Ledger read failures propagate as `Err` (fail closed, M7); they are
    /// never reported as `Valid`.
    ///
    /// [`BlockBuilder::finalize_for_apply`]: crate::consensus::BlockBuilder::finalize_for_apply
    pub fn check_transfer_for_block(
        &self,
        tx: &crate::transaction::Transaction,
        parent_height: u64,
        parent_hash: [u8; 32],
    ) -> Result<TransferBlockCheck, LedgerError> {
        let txn = self
            .env
            .read_txn()
            .map_err(db_op("transfer check read txn"))?;
        let view = self.production_view(&txn);
        let (tip_height, tip_hash) = (view.height()?, view.tip_hash()?);
        if tip_height != parent_height || tip_hash != parent_hash {
            return Ok(TransferBlockCheck::NotAtParent {
                tip_height,
                tip_hash,
            });
        }
        let Some(block_height) = parent_height.checked_add(1) else {
            return Ok(TransferBlockCheck::Invalid("block height overflows".into()));
        };
        match view.verify_transfer_for_block(tx, block_height) {
            Ok(()) => Ok(TransferBlockCheck::Valid),
            Err(LedgerError::InvalidBlock(reason)) => Ok(TransferBlockCheck::Invalid(reason)),
            Err(other) => Err(other),
        }
    }

    /// The committed block at `height`, as its hash and the hash of its
    /// minting tx (#1920), or `None` above the tip. The consensus service
    /// uses it to learn which block an externalized decision produced.
    pub fn block_identity_at(&self, height: u64) -> Result<Option<BlockIdentity>, LedgerError> {
        let tip = self.get_chain_state()?.height;
        if height > tip {
            return Ok(None);
        }
        let block = self.get_block(height)?;
        Ok(Some(BlockIdentity {
            height,
            hash: block.hash(),
            minting_tx_hash: block.minting_tx.hash(),
        }))
    }

    /// Drop every transfer that would make `block` invalid on the current tip
    /// (#1920), returning the remaining block and the dropped transfers.
    ///
    /// The block builder runs this on an externalized block just before
    /// sealing it, under the apply mutex, so the tip is the block's parent and
    /// no commit can land in between. Every node applying the same
    /// externalized block on the same parent drops the same transfers, so
    /// they all build the same block. A transfer is dropped when it fails
    /// [`ValidationReads::verify_transfer_for_block`] at `block.height()`
    /// (for example, a fee below the consensus fee floor at that height), when
    /// it repeats a key image of an earlier kept transfer, or when its fee
    /// would overflow the block's fee sum (`checked_block_fees`). The order
    /// of the kept transfers is unchanged.
    ///
    /// If the tip is not the block's parent, the block is returned unchanged:
    /// it cannot be applied here anyway, and [`Self::seal_block`] reports the
    /// mismatch. Ledger read failures propagate as `Err`.
    pub fn retain_block_valid_transfers(
        &self,
        mut block: Block,
    ) -> Result<(Block, Vec<DroppedTransfer>), LedgerError> {
        let txn = self
            .env
            .read_txn()
            .map_err(db_op("transfer retain read txn"))?;
        let view = self.production_view(&txn);
        let (height, tip) = (view.height()?, view.tip_hash()?);
        if height.checked_add(1) != Some(block.height()) || block.header.prev_block_hash != tip {
            return Ok((block, Vec::new()));
        }
        let block_height = block.height();
        let mut kept = Vec::with_capacity(block.transactions.len());
        let mut dropped = Vec::new();
        let mut seen_key_images = std::collections::BTreeSet::new();
        let mut fee_sum: u64 = 0;
        for tx in std::mem::take(&mut block.transactions) {
            let reason = match view.verify_transfer_for_block(&tx, block_height) {
                Ok(()) => None,
                Err(LedgerError::InvalidBlock(reason)) => Some(reason),
                Err(other) => return Err(other),
            };
            let reason = reason.or_else(|| {
                tx.inputs
                    .clsag()
                    .iter()
                    .any(|input| seen_key_images.contains(&input.key_image))
                    .then(|| "repeats a key image of an earlier transfer in the block".into())
            });
            let reason = reason.or_else(|| match fee_sum.checked_add(tx.fee) {
                Some(_) => None,
                None => Some("fee overflows the block fee sum".into()),
            });
            match reason {
                Some(reason) => dropped.push(DroppedTransfer {
                    tx_hash: tx.hash(),
                    reason,
                }),
                None => {
                    fee_sum = fee_sum.saturating_add(tx.fee);
                    seen_key_images.extend(tx.inputs.clsag().iter().map(|input| input.key_image));
                    kept.push(tx);
                }
            }
        }
        block.transactions = kept;
        Ok((block, dropped))
    }

    /// Crate-internal spend-recovery read (#1640): the persisted output and
    /// its committed derivation context as the crypto-layer `Context`
    /// (`base_index` = ORIGINAL derivation index, `tweak` = cumulative V2
    /// payout tweak, zero for a direct output), read strictly in one txn.
    /// Only the test/fixture accessor `Ledger::fixture_derivation_context`
    /// uses it now: the node wallet's spend path (`WalletRead for Ledger`)
    /// recovers through `v2::wallet::recover_wallet_input` (#1286 P7), the
    /// same `recover_owned` rule wallet discovery uses, so there is one
    /// recovery path. The public, RPC-facing accessor is P4's (#1641)
    /// `get_output_derivation_context`.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub(crate) fn spend_recovery_context(
        &self,
        id: &UtxoId,
    ) -> Result<(Utxo, bth_transaction_clsag::lottery_v2::Context), LedgerError> {
        let txn = self.env.read_txn().map_err(db_op("context read txn"))?;
        read_context(self, &txn, id).map(|(utxo, c)| (utxo, c.derivation()))
    }
}

#[cfg(test)]
impl Ledger {
    /// UNIT-TEST ONLY: apply `block`'s storage effects through the shared
    /// production writer with NO consensus validation (supplied pool and
    /// emission). Pins writer byte effects for fixtures whose block predates
    /// the V2 rules (e.g. the V1 writer golden), which `add_block` now
    /// rightly rejects. Also seeds the RPC lottery-row goldens (#1641) with
    /// fixed records, whose tweak must be byte-stable across runs (a sealed
    /// V2 block's tweak depends on its timestamp).
    pub(crate) fn apply_writer_effects_for_test(
        &self,
        block: &Block,
        records: &[bth_transaction_clsag::lottery_v2::Record],
        new_lottery_pool: u128,
        emission: Option<EmissionStateUpdate>,
    ) -> Result<(), LedgerError> {
        let state = self.get_chain_state()?;
        let bytes =
            bincode::serialize(block).map_err(|e| LedgerError::Serialization(e.to_string()))?;
        let mut txn = self.env.write_txn().map_err(db_op("test write txn"))?;
        self.write_tables().block_effects(
            &mut txn,
            block,
            &state,
            new_lottery_pool,
            emission,
            &bytes,
            super::writer::Representation::Production {
                contexts: self.contexts_db,
                records,
            },
            &mut |_| Ok(()),
            &mut || Ok(()),
        )?;
        txn.commit().map_err(db_op("test commit"))
    }
}

/// Lottery-rules generation of this binary's ledger (#1286): every
/// `botho.ledger.2` store accepts only V2 (independently keyed) payouts, so
/// the RPC reports this as `lotteryRules` (P4, #1641).
pub const LOTTERY_RULES_VERSION: u32 = 2;

/// Public, read-only copy of an output's persisted derivation context
/// (#1286 P4). A value snapshot of the crate-internal [`StoredContext`]:
/// holding one grants no write path, and it is only ever produced by the
/// strict [`Ledger::get_output_derivation_context`] and
/// [`Ledger::get_block_with_payout_contexts`] reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DerivationContext {
    /// Coinbase / transaction output: zero tweak, base index = output index.
    Direct { height: u64, base_index: u32 },
    /// V2 lottery payout `(creating block hash, 1 + ordinal)`. The one-time
    /// key is `P = P_base + tweak·G`, where `P_base` was derived at
    /// `base_index` (the original derivation index j, NOT the payout index).
    Lottery {
        height: u64,
        ordinal: u32,
        base_index: u32,
        /// Canonical 32-byte scalar `T`.
        tweak: [u8; 32],
    },
}

impl From<&StoredContext> for DerivationContext {
    fn from(context: &StoredContext) -> Self {
        match context {
            StoredContext::Direct { height, base_index } => Self::Direct {
                height: *height,
                base_index: *base_index,
            },
            StoredContext::Lottery {
                height,
                ordinal,
                context,
            } => Self::Lottery {
                height: *height,
                ordinal: *ordinal,
                base_index: context.base_index,
                tweak: context.tweak,
            },
        }
    }
}

impl Ledger {
    /// The persisted output `id` and its derivation context, read in ONE
    /// transaction (public read-only accessor, #1286 P4).
    ///
    /// Strict exactly like `get_derivation_context`: a missing context is
    /// [`LedgerError::MissingContext`] (never defaulted), and an
    /// output/context disagreement or corruption is an error.
    pub fn get_output_derivation_context(
        &self,
        id: &UtxoId,
    ) -> Result<(Utxo, DerivationContext), LedgerError> {
        let txn = self.env.read_txn().map_err(db_op("context read txn"))?;
        read_context(self, &txn, id).map(|(utxo, c)| (utxo, DerivationContext::from(&c)))
    }

    /// The block at `height` and, for each of its lottery payouts in order
    /// (outpoint `(block hash, 1 + i)`), the payout UTXO and its derivation
    /// context, all read in ONE transaction (#1286 P4, the
    /// `chain_getOutputs` path).
    ///
    /// Strict: the block is decoded once and every payout read applies the
    /// full `get_derivation_context` checks, with the creating-block check
    /// made against that decoded block. A payout without a context is
    /// [`LedgerError::MissingContext`] (on `botho.ledger.2` that can only be
    /// corruption). A missing block is [`LedgerError::BelowSnapshotBase`]
    /// strictly between genesis and the snapshot base of a ledger restored
    /// from a V2 snapshot (#1646: the block was never held), otherwise
    /// [`LedgerError::BlockNotFound`] (past the tip).
    pub fn get_block_with_payout_contexts(
        &self,
        height: u64,
    ) -> Result<(Block, Vec<(Utxo, DerivationContext)>), LedgerError> {
        let txn = self.env.read_txn().map_err(db_op("payout read txn"))?;
        let Some(bytes) = self
            .blocks_db
            .get(&txn, &height)
            .map_err(db_op("read block"))?
        else {
            return Err(self.missing_block_error(&txn, height)?);
        };
        let block: Block = crate::ledger::experimental::decode(bytes)?;
        let hash = block.hash();
        let payouts = (0..block.lottery_outputs.len())
            .map(|i| {
                let id = UtxoId::new(hash, (i as u32) + 1);
                read_context_with(self, &txn, &id, &mut |h| {
                    if h == height {
                        Ok(Some(hash))
                    } else {
                        Err(LedgerError::InconsistentRecord(
                            "lottery context creating block".into(),
                        ))
                    }
                })
                .map(|(utxo, c)| (utxo, DerivationContext::from(&c)))
            })
            .collect::<Result<_, _>>()?;
        Ok((block, payouts))
    }

    /// TEST/FIXTURE ONLY: delete the derivation context of `id`, simulating
    /// a corrupted `botho.ledger.2` store. Gated like
    /// [`Ledger::seed_fixture_snapshot_unvalidated`].
    #[cfg(any(test, feature = "test-fixtures"))]
    #[doc(hidden)]
    pub fn fixture_delete_derivation_context(&self, id: &UtxoId) -> Result<bool, LedgerError> {
        let mut txn = self.env.write_txn().map_err(db_op("fixture write txn"))?;
        let deleted = self
            .contexts_db
            .delete(&mut txn, &id.to_bytes())
            .map_err(db_op("fixture delete context"))?;
        txn.commit().map_err(db_op("fixture commit"))?;
        Ok(deleted)
    }
}

/// Production adapter for the shared V2 rule module: every read comes from
/// one pinned transaction, and every read is strict.
pub(in crate::ledger) struct ProductionView<'a, 'env> {
    ledger: &'a Ledger,
    txn: &'a RoTxn<'env>,
}

impl ProductionView<'_, '_> {
    fn tip_hash(&self) -> Result<[u8; 32], LedgerError> {
        fixed(
            self.ledger
                .meta_db
                .get(self.txn, META_TIP_HASH)
                .map_err(db_op("view tip"))?
                .ok_or_else(|| LedgerError::InconsistentRecord("missing tip hash".into()))?,
        )
    }
    fn height(&self) -> Result<u64, LedgerError> {
        let bytes = self
            .ledger
            .meta_db
            .get(self.txn, META_HEIGHT)
            .map_err(db_op("view height"))?
            .ok_or_else(|| LedgerError::InconsistentRecord("missing height".into()))?;
        Ok(u64::from_le_bytes(fixed(bytes)?))
    }
}

impl DerivationReads for ProductionView<'_, '_> {
    fn genesis_hash(&self) -> Result<[u8; 32], LedgerError> {
        let bytes = self
            .ledger
            .blocks_db
            .get(self.txn, &0)
            .map_err(db_op("view genesis"))?
            .ok_or_else(|| LedgerError::InconsistentRecord("missing genesis block".into()))?;
        let genesis: Block = crate::ledger::experimental::decode(bytes)?;
        if genesis.height() != 0 {
            return Err(LedgerError::InconsistentRecord("genesis key/height".into()));
        }
        Ok(genesis.hash())
    }
    fn lottery_pool(&self) -> Result<u128, LedgerError> {
        match self
            .ledger
            .meta_db
            .get(self.txn, META_LOTTERY_POOL)
            .map_err(db_op("view lottery pool"))?
        {
            Some(bytes) => Ok(u128::from_le_bytes(fixed(bytes)?)),
            // Genesis initialization does not write the pool; every applied
            // block does. Absence is only legitimate before the first block.
            None if self.height()? == 0 => Ok(0),
            None => Err(LedgerError::InconsistentRecord(
                "missing lottery pool after genesis".into(),
            )),
        }
    }
    fn output_context(&self, id: &UtxoId) -> Result<(Utxo, StoredContext), LedgerError> {
        read_context(self.ledger, self.txn, id)
    }
    fn tip_header(&self) -> Result<crate::block::BlockHeader, LedgerError> {
        let height = self.height()?;
        let bytes = self
            .ledger
            .blocks_db
            .get(self.txn, &height)
            .map_err(db_op("view tip block"))?
            .ok_or_else(|| LedgerError::InconsistentRecord("missing tip block".into()))?;
        let tip: Block = crate::ledger::experimental::decode(bytes)?;
        if tip.height() != height || tip.hash() != self.tip_hash()? {
            return Err(LedgerError::InconsistentRecord(
                "tip block disagrees with tip metadata".into(),
            ));
        }
        Ok(tip.header)
    }
    fn lottery_candidates(
        &self,
        block: &Block,
        seed: &[u8; 32],
        config: &LotteryDrawConfig,
    ) -> Result<Vec<LotteryCandidate>, LedgerError> {
        #[cfg(test)]
        STRICT_SCANS.with(|n| n.set(n.get() + 1));
        // Every scanned row still gets the full strict context check (the
        // eligible set and its fail-closed behaviour are unchanged, #1670
        // §2). Within this ONE scan over ONE pinned txn, each creating
        // block's hash is read at most once (payout rows of one block share
        // it) and from its header only, never by decoding the whole block.
        let mut creating: std::collections::HashMap<u64, Option<[u8; 32]>> =
            std::collections::HashMap::new();
        let mut creating_hash = |height: u64| -> Result<Option<[u8; 32]>, LedgerError> {
            if let Some(hash) = creating.get(&height) {
                return Ok(*hash);
            }
            #[cfg(test)]
            SCAN_BLOCK_LOOKUPS.with(|n| n.set(n.get() + 1));
            let hash = stored_block_hash(self.ledger, self.txn, height)?;
            creating.insert(height, hash);
            Ok(hash)
        };
        validation::lottery_candidates(
            &self.ledger.write_tables(),
            self.txn,
            block.height(),
            seed,
            config,
            ReadPolicy::Strict,
            &mut |u| check_scanned_context(self.ledger, self.txn, u, &mut creating_hash),
        )
    }
}

impl ValidationReads for ProductionView<'_, '_> {
    fn get_utxo_by_target_key(&self, key: &[u8; 32]) -> Result<Option<Utxo>, LedgerError> {
        let Some(bytes) = self
            .ledger
            .address_index_db
            .get(self.txn, key)
            .map_err(db_op("view target index"))?
        else {
            return Ok(None);
        };
        if bytes.is_empty() || bytes.len() % 36 != 0 {
            return Err(LedgerError::StorageEncoding("target index width".into()));
        }
        let id = UtxoId::from_bytes(&bytes[..36])
            .ok_or_else(|| LedgerError::StorageEncoding("target index".into()))?;
        let (utxo, _) = read_context(self.ledger, self.txn, &id)?;
        if &utxo.output.target_key != key {
            return Err(LedgerError::InconsistentRecord("target index key".into()));
        }
        Ok(Some(utxo))
    }
    fn get_cluster_wealth(&self, id: u64) -> Result<u128, LedgerError> {
        self.ledger
            .cluster_wealth_db
            .get(self.txn, &id.to_le_bytes())
            .map_err(db_op("view cluster wealth"))?
            .map(decode_cluster_wealth)
            .transpose()
            .map(|v| v.unwrap_or(0))
    }
    fn is_bridge_import_cluster(&self, id: u64) -> Result<bool, LedgerError> {
        match self
            .ledger
            .bridge_import_clusters_db
            .get(self.txn, &id.to_le_bytes())
            .map_err(db_op("view import cluster"))?
        {
            None => Ok(false),
            Some([]) => Ok(true),
            Some(_) => Err(LedgerError::StorageEncoding("import value".into())),
        }
    }
    fn is_key_image_spent(&self, key: &[u8; 32]) -> Result<Option<u64>, LedgerError> {
        self.ledger
            .key_images_db
            .get(self.txn, key)
            .map_err(db_op("view key image"))?
            .map(|b| fixed(b).map(u64::from_le_bytes))
            .transpose()
    }
}

/// Verdict of [`Ledger::check_transfer_for_block`] (#1920).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferBlockCheck {
    /// Block application of a block at the requested height on the current
    /// tip accepts the transfer.
    Valid,
    /// Block application would reject a block containing the transfer.
    Invalid(String),
    /// The tip is not the requested block's parent, so no verdict: the
    /// pre-state the block would be applied to is not available.
    NotAtParent {
        /// The current tip height.
        tip_height: u64,
        /// The current tip hash.
        tip_hash: [u8; 32],
    },
}

/// A committed block's identity (#1920): see [`Ledger::block_identity_at`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockIdentity {
    /// The block height.
    pub height: u64,
    /// The block hash.
    pub hash: [u8; 32],
    /// The hash of the block's minting tx (its SCP consensus value hash).
    pub minting_tx_hash: [u8; 32],
}

/// A transfer [`Ledger::retain_block_valid_transfers`] dropped (#1920).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedTransfer {
    /// The transfer's hash.
    pub tx_hash: [u8; 32],
    /// Why block application would have rejected it.
    pub reason: String,
}
