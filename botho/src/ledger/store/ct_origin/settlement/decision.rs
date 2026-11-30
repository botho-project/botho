//! A wallet checks the exact child of its reviewed parent. The entire
//! confidential batch is needed to establish absence because the current format
//! commits to a flat hash. Transport pages have no authority independently of
//! that hash.
use super::*;
use crate::{
    block::BlockHeader,
    consensus::ct::{Committee, MAX_CERT},
};
use serde::{Deserialize, Serialize};

pub const DECISION_PAGE_BYTES: usize = 32 * 1024;
const MAX_BATCH_BYTES: usize = 2 * MAX_BLOCK;

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
pub enum DecisionProof {
    Pending,
    Finalized(DecisionBlock),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionBlock {
    header: BlockHeader,
    certificate: String,
    native_root: Hash,
    batch_bytes: usize,
}

pub struct WalletCommittee(Committee);

impl WalletCommittee {
    pub fn load(path: &Path, network: Network) -> Result<Self> {
        Ok(Self(Committee::load(path, network)?))
    }

    /// Older receipts retain the network-bound committee digest without a
    /// network name.
    pub fn for_receipt(path: &Path, expected: Hash) -> Result<Self> {
        for network in [Network::Mainnet, Network::Testnet] {
            let committee = Self::load(path, network)?;
            if committee.digest() == expected {
                return Ok(committee);
            }
        }
        anyhow::bail!("receipt differs from pinned committee")
    }

    pub fn digest(&self) -> Hash {
        self.0.digest
    }

    pub fn verify(
        &self,
        proof: DecisionBlock,
        parent: Hash,
        parent_height: u64,
    ) -> Result<VerifiedDecisionBlock> {
        let height = parent_height
            .checked_add(1)
            .context("decision height overflow")?;
        ensure!(
            parent_height >= self.0.anchor_height
                && (parent_height != self.0.anchor_height || parent == self.0.anchor),
            "reviewed parent outside pinned committee"
        );
        ensure!(
            proof.header.version == VERSION
                && proof.header.height == height
                && proof.header.prev_block_hash == parent,
            "wrong decision header for reviewed parent"
        );
        ensure!(
            (4..=MAX_BATCH_BYTES).contains(&proof.batch_bytes)
                && proof.certificate.len() <= 2 * MAX_CERT,
            "decision proof exceeds bounds"
        );
        let certificate =
            self.0
                .verify_certificate(&hex::decode(proof.certificate)?, height, parent)?;
        ensure!(
            certificate.block() == proof.header.hash(),
            "certificate differs from decision header"
        );
        Ok(VerifiedDecisionBlock {
            header: proof.header,
            native_root: proof.native_root,
            batch_bytes: proof.batch_bytes,
        })
    }
}

pub struct VerifiedDecisionBlock {
    header: BlockHeader,
    native_root: Hash,
    batch_bytes: usize,
}

impl VerifiedDecisionBlock {
    pub fn height(&self) -> u64 {
        self.header.height
    }
    pub fn hash(&self) -> Hash {
        self.header.hash()
    }
    pub fn batch_bytes(&self) -> usize {
        self.batch_bytes
    }

    pub fn contains(&self, batch: &[u8], id: Hash) -> Result<bool> {
        ensure!(
            batch.len() == self.batch_bytes
                && combined_root(self.native_root, Sha256::digest(batch).into())
                    == self.header.tx_root,
            "transfer batch differs from certified body"
        );
        wire::batch_contains(batch, id)
    }
}

impl ConfidentialLedger {
    pub(crate) fn wallet_decision_proof(
        &self,
        parent: Hash,
        parent_height: u64,
    ) -> Result<DecisionProof> {
        let ledger = &self.inner;
        let txn = ledger.env.read_txn()?;
        ensure!(
            ledger.meta_db.get(&txn, v2::SCHEMA_KEY)? == Some(CERTIFIED_SCHEMA),
            "certified wallet ledger required"
        );
        let height = parent_height
            .checked_add(1)
            .context("decision height overflow")?;
        let tip = ledger.chain_state_in(&txn)?;
        if height > tip.height {
            ensure!(
                tip.height == parent_height && tip.tip_hash == parent,
                "reviewed parent differs from current tip"
            );
            return Ok(DecisionProof::Pending);
        }
        let block = block_at(ledger.blocks_db, &txn, height)?;
        ensure!(
            block.header.version == VERSION && block.header.prev_block_hash == parent,
            "no confidential child for reviewed parent"
        );
        let certificate = ledger
            .meta_db
            .get(&txn, &cert_key(height))?
            .context("missing decision certificate")?;
        ensure!(
            certificate.len() <= MAX_CERT,
            "decision certificate exceeds bound"
        );
        let native_root = authenticate_body(&txn, ledger.contexts_db, ledger.meta_db, &block)?
            .context("decision lacks native root")?;
        let batch_bytes = ledger
            .meta_db
            .get(&txn, &batch_key(height))?
            .context("missing certified batch")?
            .len();
        Ok(DecisionProof::Finalized(DecisionBlock {
            header: block.header,
            certificate: hex::encode(certificate),
            native_root,
            batch_bytes,
        }))
    }

    pub(crate) fn wallet_decision_page(&self, height: u64, offset: usize) -> Result<String> {
        let l = &self.inner;
        let txn = l.env.read_txn()?;
        let batch = l
            .meta_db
            .get(&txn, &batch_key(height))?
            .context("missing certified batch")?;
        ensure!(
            batch.len() <= MAX_BATCH_BYTES
                && offset < batch.len()
                && offset % DECISION_PAGE_BYTES == 0,
            "invalid decision page"
        );
        Ok(hex::encode(
            &batch[offset..(offset + DECISION_PAGE_BYTES).min(batch.len())],
        ))
    }
}
