//! Look up a transaction on the network selected by the wallet.

use std::path::Path;

use anyhow::{bail, ensure, Context, Result};

use super::decrypt_wallet_with_rate_limiting;
use crate::rpc_pool::{RpcPool, TransactionStatus};

pub async fn run(wallet_path: &Path, tx_hash: &str) -> Result<()> {
    let mut hash = [0u8; 32];
    hex::decode_to_slice(tx_hash, &mut hash)
        .context("Expected the full 64-character hexadecimal transaction hash")?;
    let (wallet, _mnemonic, password) = decrypt_wallet_with_rate_limiting(wallet_path)?;
    let discovery = wallet.get_discovery_state(&password)?.unwrap_or_default();
    let mut rpc = RpcPool::for_network(discovery, wallet.address_network()?);
    rpc.connect().await?;
    let status = rpc.get_transaction_status(&hex::encode(hash)).await?;
    println!("{}", describe(tx_hash, &status)?);
    Ok(())
}

fn describe(tx_hash: &str, reply: &TransactionStatus) -> Result<String> {
    ensure!(
        tx_hash.eq_ignore_ascii_case(&reply.tx_hash),
        "The node returned a status for a different transaction"
    );
    match (reply.status.as_str(), reply.confirmed, reply.confirmations) {
        ("confirmed", true, n @ 1..) => Ok(format!("Confirmed in the ledger. Confirmations: {n}")),
        ("pending", false, 0) => Ok("Pending in the responding node's transaction queue.".into()),
        ("unknown", false, 0) => Ok(
            "Unknown to the responding node. Check with the recipient before sending again.".into(),
        ),
        _ => bail!("The node returned an inconsistent transaction status"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_must_match_the_requested_hash_and_confirmation_count() {
        let hash = "ab".repeat(32);
        let mut reply = TransactionStatus {
            tx_hash: hash.to_uppercase(),
            status: "pending".into(),
            confirmed: false,
            confirmations: 0,
        };
        assert!(describe(&hash, &reply).unwrap().starts_with("Pending"));
        reply.status = "unknown".into();
        assert!(describe(&hash, &reply).unwrap().starts_with("Unknown"));
        reply.status = "confirmed".into();
        assert!(describe(&hash, &reply).is_err());
        reply.confirmed = true;
        assert!(describe(&hash, &reply).is_err());
        reply.confirmations = 3;
        assert!(describe(&hash, &reply)
            .unwrap()
            .contains("Confirmations: 3"));
        assert!(describe(&"cd".repeat(32), &reply).is_err());
        reply.status = "pending".into();
        assert!(describe(&hash, &reply).is_err());
    }
}
