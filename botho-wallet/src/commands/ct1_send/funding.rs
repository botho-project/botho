use super::*;
use crate::transaction::{recover_base_key, scan_accounts};
use anyhow::Context as _;
use bth_account_keys::{CHANGE_SUBADDRESS_INDEX, DEFAULT_SUBADDRESS_INDEX};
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
        extra: &[u64],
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
        let indices = scan_indices(extra);
        for (raw, outpoint) in self.records.into_iter().zip(&plan.public) {
            let (record, kem) = raw.unpack(outpoint)?;
            if let Some(selection) = selected.remove(outpoint) {
                let owned =
                    recover_owned(&record, kem, anchor.network, anchor.genesis, keys, &indices)?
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
    indices: &[u64],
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
            indices
                .iter()
                .find_map(|i| recover_base_key(&output, keys, *i, 0))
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
            let mut found = None;
            'accounts: for account in scan_accounts(keys) {
                for i in indices {
                    match recover_spend(
                        &domain,
                        &output,
                        account.view_private_key(),
                        &account.subaddress_spend_private(*i),
                        keys.kem_keypair(),
                    ) {
                        Ok(o) => {
                            found = Some(o);
                            break 'accounts;
                        }
                        Err(bth_ct_opening_reference::Error::InvalidOpening) => {}
                        Err(e) => bail!("confidential opening: {e:?}"),
                    }
                }
            }
            found
        }
    })
}

pub(super) fn scan_indices(extra: &[u64]) -> Vec<u64> {
    let mut indices = extra.to_vec();
    indices.extend([DEFAULT_SUBADDRESS_INDEX, CHANGE_SUBADDRESS_INDEX]);
    indices.sort_unstable();
    indices.dedup();
    indices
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
