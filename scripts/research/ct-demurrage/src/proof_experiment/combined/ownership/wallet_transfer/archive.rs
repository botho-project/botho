//! Read-only verification of the first-epoch CT1 rehearsal archive format.
use super::{block::Delta, Context, Output, Parent, HEIGHT};

/// An ordinary output authenticated by the funding anchor or a verified block.
pub struct ArchiveOutput<'a> {
    pub txid: [u8; 32],
    pub index: u32,
    pub height: u64,
    pub context: Context<'static>,
    pub output: &'a Output,
}

/// State reconstructed from the funding checkpoint through the last verified
/// block.
pub struct VerifiedArchive {
    parent: Parent,
}

impl VerifiedArchive {
    pub const MAX_BLOCK_BYTES: usize = super::block::MAX_BLOCK;

    /// The externally supplied funding root identifies the trusted initial
    /// issuance.
    pub fn open(snapshot: &[u8], funding_root: [u8; 32]) -> Result<Self, String> {
        let parent = Parent::from_snapshot(snapshot, HEIGHT)?;
        if parent.id != funding_root {
            return Err("CT1 funding root mismatch".into());
        }
        Ok(Self { parent })
    }

    /// Verify economic proofs, ownership, spend uniqueness and parent linkage
    /// before applying.
    pub fn append(&mut self, bytes: &[u8]) -> Result<(), String> {
        Delta::verify(&self.parent, bytes)?.apply(&mut self.parent);
        Ok(())
    }

    pub fn next_height(&self) -> u64 {
        self.parent.height
    }

    pub fn tip(&self) -> [u8; 32] {
        self.parent.id
    }

    pub fn is_spent(&self, image: &[u8; 32]) -> bool {
        self.parent.spent.contains(image)
    }

    pub fn outputs(&self) -> impl Iterator<Item = ArchiveOutput<'_>> {
        self.parent
            .coins
            .iter()
            .map(|(&(txid, index), record)| ArchiveOutput {
                txid,
                index,
                height: record.created,
                context: self.parent.terms.context(index as usize),
                output: &record.output,
            })
    }
}

pub use super::{
    coinbase::{coinbase_references, verify_coinbase_transfer, CoinbaseRecord},
    parent::{funding_height, LedgerAnchor, ORIGIN_EPOCH_BLOCKS},
};

/// Public results of verifying a transfer against its funding records.
pub struct VerifiedTransfer {
    pub funding_digest: [u8; 32],
    pub output_keys: Vec<[u8; 32]>,
    pub fee: u64,
    pub key_images: Vec<[u8; 32]>,
    pub outputs: usize,
    pub encrypted_outputs: Vec<Vec<u8>>,
    pub multipliers: usize,
    pub constraints: usize,
}

/// Verify the detached proof and ring signatures at the supplied accepted
/// parent. The caller authenticates the parent and checks key images against
/// its ledger.
pub fn verify_at_ledger(
    anchor: LedgerAnchor,
    funding: &[u8],
    root: [u8; 32],
    tx: &[u8],
) -> Result<VerifiedTransfer, String> {
    let parent = Parent::at_ledger(funding, root, anchor)?;
    verified_transfer(&parent, root, tx)
}

pub(super) fn verified_transfer(
    parent: &Parent<impl super::RingOutput>,
    root: [u8; 32],
    tx: &[u8],
) -> Result<VerifiedTransfer, String> {
    let (body, metrics) = super::checked_body(parent, tx)?;
    Ok(VerifiedTransfer {
        funding_digest: root,
        encrypted_outputs: body.outputs.iter().map(Output::encode).collect(),
        multipliers: metrics.multipliers,
        constraints: metrics.constraints,
        output_keys: body
            .outputs
            .iter()
            .map(|o| *o.ring_member().target_key.as_bytes())
            .collect(),
        fee: body.fee,
        key_images: body.inputs.iter().map(|i| i.image).collect(),
        outputs: body.outputs.len(),
    })
}

pub use super::settled::{
    check_funding_records, committed_key_images, is_settled_transfer, payment_epoch,
    settled_references, verify_settled_transfer, SettledRecord, MAX_FUNDING_RECORDS,
    MIN_FUNDING_RECORDS,
};

#[cfg(any(test, feature = "wallet-prover"))]
pub use super::payer::{
    prepare_wallet_payment, sign_wallet_payment, wallet_input_charge, wallet_quote,
    PreparedWalletPayment, WalletInput, WalletPayment,
};

/// Content identifier used for submitted and settled CT1 transactions.
pub fn transaction_id(wire: &[u8]) -> [u8; 32] {
    super::hash(&[b"Botho settled CT1 transaction v1\0", wire])
}
