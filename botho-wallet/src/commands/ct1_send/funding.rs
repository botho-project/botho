use super::*;
use crate::transaction::{recover_base_key, scan_accounts};
pub(super) use bth_ct1_archive::wallet_funding::{
    chain_network, network_magic, FundingContext as Context, Record,
};
use bth_ct_opening_reference::{recover_spend, Opening, Output};

pub(super) fn recover_owned(
    record: &SettledRecord,
    kem: Option<Vec<u8>>,
    network: u32,
    genesis: [u8; 32],
    keys: &WalletKeys,
    scanner: &WalletScanner<'_>,
) -> Result<Option<(Opening, bth_crypto_keys::RistrettoPrivate)>> {
    Ok(match record {
        SettledRecord::Reward(r) => {
            let output = bth_transaction_clsag::TxOutput {
                amount: r.amount,
                public_key: r.public_key,
                target_key: r.target_key,
                kem_ciphertext: kem,
                cluster_tags: bth_transaction_types::ClusterTagVector::empty(),
                e_memo: None,
            };
            scanner
                .check_ownership(
                    &output.target_key,
                    &output.public_key,
                    output.kem_ciphertext.as_deref(),
                    0,
                )
                .and_then(|index| recover_base_key(&output, keys, index, 0))
                .map(|k| {
                    (
                        Opening {
                            amount: r.amount,
                            blinding: [0; 32],
                            memo: None,
                        },
                        k,
                    )
                })
        }
        SettledRecord::Payment { index, bytes, .. } => {
            let domain = bth_ct_opening_reference::Context {
                network,
                genesis,
                index: *index,
                bridge_domains: &[],
            };
            let output = Output::decode(bytes, &domain)
                .map_err(|e| anyhow!("invalid confidential output: {e:?}"))?;
            let member = output.ring_member();
            let Some(subaddress) = scanner.check_ownership(
                member.target_key.as_bytes(),
                member.public_key.as_bytes(),
                Some(output.kem_ciphertext()),
                *index,
            ) else {
                return Ok(None);
            };
            let mut found = None;
            for account in scan_accounts(keys) {
                match recover_spend(
                    &domain,
                    &output,
                    account.view_private_key(),
                    &account.subaddress_spend_private(subaddress),
                    keys.kem_keypair(),
                ) {
                    Ok(opening) => {
                        found = Some(opening);
                        break;
                    }
                    Err(bth_ct_opening_reference::Error::InvalidOpening) => {}
                    Err(e) => bail!("confidential opening: {e:?}"),
                }
            }
            found
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bth_account_keys::CHANGE_SUBADDRESS_INDEX;
    use bth_crypto_keys::RistrettoPublic;
    use bth_ct_opening_reference::seal;

    #[test]
    fn restored_customer_range_recovers_payment_signing_keys() -> Result<()> {
        let wallet = tempfile::tempdir()?;
        let path = wallet.path().join("restored.dat");
        std::fs::write(
            wallet.path().join("restored.dat.subaddresses.json"),
            r#"{"subaddress_min":10005,"subaddress_max":10009}"#,
        )?;
        let keys = WalletKeys::generate()?;
        let indices = crate::storage::ct1_subaddresses(&path, &[17, 17, 10005])?;
        assert_eq!(indices, [17, 10005, 10006, 10007, 10008, 10009]);
        let scanner = WalletScanner::new(&keys).with_indices(indices.iter().copied())?;
        let domain = bth_ct_opening_reference::Context {
            network: 42,
            genesis: [4; 32],
            index: 3,
            bridge_domains: &[],
        };
        let pq_address = keys.public_address();
        for account in scan_accounts(&keys) {
            for subaddress in [0, CHANGE_SUBADDRESS_INDEX, 10005, 10009, 17, 10010] {
                let recipient = account.subaddress(subaddress).with_pq_keys(
                    pq_address.kem_public_key().to_vec(),
                    pq_address.dsa_public_key().to_vec(),
                );
                let (output, sent) =
                    seal(&domain, &recipient, 1_000_000_000_001, None, &[]).unwrap();
                let record = SettledRecord::Payment {
                    txid: [5; 32],
                    index: domain.index,
                    created: 78,
                    bytes: output.encode(),
                };
                let owned = recover_owned(
                    &record,
                    None,
                    domain.network,
                    domain.genesis,
                    &keys,
                    &scanner,
                )?;
                if subaddress == 10010 {
                    assert!(owned.is_none());
                } else {
                    let (opening, signing_key) = owned.expect("included subaddress");
                    assert!(opening == sent);
                    assert_eq!(
                        RistrettoPublic::from(&signing_key).to_bytes(),
                        *output.ring_member().target_key.as_bytes()
                    );
                }
            }
        }
        Ok(())
    }
}
