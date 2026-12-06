use super::*;
use crate::transaction::{recover_base_key, scan_accounts};
use anyhow::Context as _;
use bth_ct1_archive::{CoinbaseRecord, WalletInput};
use bth_ct_opening_reference::{recover_spend, Opening, Output};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Context {
    pub(super) committee: String,
    network_magic: u32,
    genesis: String,
    parent: String,
    height: u64,
    origin_epoch: u64,
    gross_issuance: String,
    records: Vec<Record>,
}
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum Record {
    Reward {
        id: String,
        index: u32,
        created_at: u64,
        amount: String,
        public_key: String,
        target_key: String,
        kem_ciphertext: Option<String>,
    },
    Payment {
        id: String,
        index: u32,
        created_at: u64,
        output: String,
    },
}
impl Record {
    pub(super) fn location(&self) -> (Outpoint, u64) {
        match self {
            Self::Reward {
                id,
                index,
                created_at,
                ..
            }
            | Self::Payment {
                id,
                index,
                created_at,
                ..
            } => (
                Outpoint {
                    id: id.clone(),
                    index: *index,
                },
                *created_at,
            ),
        }
    }
    pub(super) fn unpack(self, expected: &Outpoint) -> Result<(SettledRecord, Option<Vec<u8>>)> {
        match self {
            Self::Reward {
                id,
                index,
                created_at,
                amount,
                public_key,
                target_key,
                kem_ciphertext,
            } => {
                ensure!(
                    id == expected.id && index == 0 && index == expected.index,
                    "unexpected mining outpoint"
                );
                let ct = kem_ciphertext.map(hex::decode).transpose()?;
                ensure!(
                    ct.as_ref().is_none_or(|v| v.len() == 1088),
                    "malformed mining reward ciphertext"
                );
                Ok((
                    SettledRecord::Reward(CoinbaseRecord {
                        block: decode(&id)?,
                        height: created_at,
                        amount: amount.parse()?,
                        public_key: decode(&public_key)?,
                        target_key: decode(&target_key)?,
                    }),
                    ct,
                ))
            }
            Self::Payment {
                id,
                index,
                created_at,
                output,
            } => {
                ensure!(
                    id == expected.id && index == expected.index,
                    "unexpected confidential outpoint"
                );
                Ok((
                    SettledRecord::Payment {
                        txid: decode(&id)?,
                        index,
                        created: created_at,
                        bytes: hex::decode(output)?,
                    },
                    None,
                ))
            }
        }
    }
}

impl Context {
    pub(super) fn recover(
        self,
        expected: [u8; 32],
        network: bth_address_codec::Network,
        plan: &Plan,
        keys: &WalletKeys,
        scanner: &WalletScanner<'_>,
    ) -> Result<(LedgerAnchor, Vec<SettledRecord>, Vec<WalletInput>)> {
        let magic = network_magic(network);
        ensure!(
            self.genesis == network.genesis_hash() && self.network_magic == magic,
            "funding context belongs to another network"
        );
        ensure!(
            decode(&self.parent)? == expected && self.records.len() == plan.public.len(),
            "unexpected parent or funding set"
        );
        let anchor = LedgerAnchor {
            network: self.network_magic,
            genesis: decode(&self.genesis)?,
            tip: expected,
            height: self.height,
            epoch: self.origin_epoch,
            gross_issuance: self.gross_issuance.parse()?,
        };
        let mut selected: BTreeMap<_, _> = plan.rings.iter().map(|r| (&r.spend, r)).collect();
        let mut records = Vec::with_capacity(self.records.len());
        let mut inputs = Vec::with_capacity(selected.len());
        for (raw, outpoint) in self.records.into_iter().zip(&plan.public) {
            let (record, kem) = raw.unpack(outpoint)?;
            if let Some(selection) = selected.remove(outpoint) {
                let owned =
                    recover_owned(&record, kem, anchor.network, anchor.genesis, keys, scanner)?
                        .context(
                            "wallet does not own the selected input at the specified subaddresses",
                        )?;
                inputs.push(WalletInput {
                    outpoint: outpoint.binary()?,
                    opening: owned.0,
                    spend_key: owned.1,
                    ring: selection
                        .ring
                        .iter()
                        .map(Outpoint::binary)
                        .collect::<Result<_>>()?,
                });
            }
            records.push(record);
        }
        ensure!(selected.is_empty(), "missing selected wallet input");
        Ok((anchor, records, inputs))
    }
}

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

pub(super) fn network_magic(network: bth_address_codec::Network) -> u32 {
    u32::from_le_bytes(chain_network(network).magic_bytes())
}

pub(super) fn chain_network(network: bth_address_codec::Network) -> bth_transaction_types::Network {
    match network {
        bth_address_codec::Network::Mainnet => bth_transaction_types::Network::Mainnet,
        bth_address_codec::Network::Testnet => bth_transaction_types::Network::Testnet,
    }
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

#[cfg(test)]
mod verification_cost;
