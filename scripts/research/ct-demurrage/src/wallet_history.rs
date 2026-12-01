//! Verified receipts from owned confidential outputs in a replayed CT1 archive.
use crate::{ArchiveOutput, VerifiedArchive};
use bth_account_keys::{
    AccountKey, ViewAccountKey, CHANGE_SUBADDRESS_INDEX, DEFAULT_SUBADDRESS_INDEX,
};
use bth_crypto_pq::MlKem768KeyPair;
use bth_crypto_ring_signature::KeyImage;
use bth_ct_opening_reference::{recover_spend, ViewScanner};
use serde::Serialize;

#[derive(Serialize)]
struct Receipt {
    height: u64,
    txid: String,
    output_index: u32,
    subaddress: String,
    amount_picocredits: String,
    spent: bool,
}

#[derive(Serialize)]
pub struct WalletHistory {
    height: u64,
    tip: String,
    unspent_picocredits: String,
    receipts: Vec<Receipt>,
}

impl VerifiedArchive {
    /// Scan current and historical account derivations against the same
    /// committed spend set.
    pub fn wallet_history(
        &self,
        accounts: &[&AccountKey],
        kem: &MlKem768KeyPair,
        additional_indices: &[u64],
    ) -> Result<WalletHistory, String> {
        let views: Vec<_> = accounts.iter().copied().map(ViewAccountKey::from).collect();
        let mut indices = additional_indices.to_vec();
        indices.extend([DEFAULT_SUBADDRESS_INDEX, CHANGE_SUBADDRESS_INDEX]);
        indices.sort_unstable();
        indices.dedup();
        let scanners: Vec<_> = views
            .iter()
            .map(|v| ViewScanner::new(v, kem, &indices))
            .collect();
        let mut receipts = Vec::new();
        let mut balance = 0u128;
        for ArchiveOutput {
            txid,
            index,
            height,
            context,
            output,
        } in self.outputs()
        {
            for (account, scanner) in accounts.iter().zip(&scanners) {
                let Some((subaddress, opening)) = scanner
                    .scan(&context, output)
                    .map_err(|e| format!("CT1 scan: {e:?}"))?
                else {
                    continue;
                };
                let (confirmed, key) = recover_spend(
                    &context,
                    output,
                    account.view_private_key(),
                    &account.subaddress_spend_private(subaddress),
                    kem,
                )
                .map_err(|e| format!("CT1 spend-key recovery: {e:?}"))?;
                if opening != confirmed {
                    return Err("CT1 view and spend openings disagree".into());
                }
                let spent = self.is_spent(KeyImage::from(&key).as_bytes());
                if !spent {
                    balance += u128::from(opening.amount);
                }
                receipts.push(Receipt {
                    height,
                    txid: hex::encode(txid),
                    output_index: index,
                    subaddress: subaddress.to_string(),
                    amount_picocredits: opening.amount.to_string(),
                    spent,
                });
                break;
            }
        }
        receipts.sort_by(|a, b| {
            (a.height, &a.txid, a.output_index).cmp(&(b.height, &b.txid, b.output_index))
        });
        Ok(WalletHistory {
            height: self.next_height() - 1,
            tip: hex::encode(self.tip()),
            unspent_picocredits: balance.to_string(),
            receipts,
        })
    }
}
