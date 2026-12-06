//! The committed funding response and the wallet's local selection for one CT1
//! payment.
use crate::{CoinbaseRecord, LedgerAnchor, SettledRecord, WalletInput};
use anyhow::{ensure, Context as _, Result};
use bth_crypto_keys::RistrettoPrivate;
use bth_ct_opening_reference::Opening;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Outpoint {
    pub id: String,
    pub index: u32,
}

impl Outpoint {
    pub fn binary(&self) -> Result<([u8; 32], u32)> {
        Ok((decode(&self.id)?, self.index))
    }
}

fn decode(s: &str) -> Result<[u8; 32]> {
    let mut hash = [0; 32];
    hex::decode_to_slice(s, &mut hash)?;
    Ok(hash)
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub spend: Outpoint,
    pub ring: Vec<Outpoint>,
}
/// Possible inclusion heights for the exact reviewed payment. At a three-second
/// cadence a 45-second review can span fifteen parents, leaving four more for
/// signing.
pub const REVIEW_BLOCKS: u64 = 20;
/// Bound work when the node advances repeatedly during discovery or submission.
pub const MAX_CHECKOUT_ATTEMPTS: u64 = 8;

#[derive(PartialEq, Eq)]
pub struct Plan {
    rings: Vec<Selection>,
    public: Vec<Outpoint>,
}
impl Plan {
    pub fn public(&self) -> &[Outpoint] {
        &self.public
    }
    pub fn rings(&self) -> &[Selection] {
        &self.rings
    }
    pub fn new(mut rings: Vec<Selection>) -> Result<Self> {
        ensure!(
            (1..=16).contains(&rings.len()),
            "expected one to sixteen input rings"
        );
        let mut real = BTreeSet::new();
        let mut public = BTreeSet::new();
        for r in &mut rings {
            r.spend.id = hex::encode(r.spend.binary()?.0);
            ensure!(real.insert(r.spend.clone()), "repeated input");
            for o in &mut r.ring {
                o.id = hex::encode(o.binary()?.0);
            }
            r.ring.sort();
            ensure!(
                r.ring.len() == crate::MIN_FUNDING_RECORDS
                    && r.ring.windows(2).all(|p| p[0] != p[1])
                    && r.ring.binary_search(&r.spend).is_ok(),
                "invalid funding ring"
            );
            ensure!(
                r.ring.iter().all(|member| public.insert(member.clone())),
                "funding rings must use distinct members across inputs"
            );
        }
        Ok(Self {
            rings,
            public: public.into_iter().collect(),
        })
    }
}

/// Project local prices through the existing approval window. At an open
/// tail-emission epoch an older node may lack global issuance. In that case
/// only include parents whose price can be derived from available data.
pub fn review_fees(
    payment: &crate::PreparedWalletPayment,
    anchor: LedgerAnchor,
    mut total_mined: Option<u128>,
) -> Result<Vec<Option<(u64, u64)>>> {
    ensure!(
        total_mined.is_none_or(|s| s >= anchor.gross_issuance),
        "invalid total mined"
    );
    if anchor.height < crate::ORIGIN_EPOCH_BLOCKS {
        ensure!(
            total_mined.is_none_or(|s| s == anchor.gross_issuance),
            "inconsistent first-epoch issuance"
        );
        total_mined = Some(anchor.gross_issuance);
    }
    let policy = bth_cluster_tax::monetary::mainnet_policy_mirror();
    let mut issued = anchor.gross_issuance;
    let mut prices = vec![Some((payment.fee(), payment.change()))];
    for offset in 1..REVIEW_BLOCKS {
        let height = anchor
            .height
            .checked_add(offset)
            .context("review height overflow")?;
        if height / crate::ORIGIN_EPOCH_BLOCKS == anchor.epoch {
            let reward = match total_mined {
                Some(total) => policy.block_reward_at(height, total),
                None => match policy.halving_reward(height) {
                    Some(value) => value,
                    None => break,
                },
            };
            issued = issued
                .checked_add(reward.into())
                .context("origin issuance overflow")?;
            if let Some(total) = &mut total_mined {
                *total = total
                    .checked_add(reward.into())
                    .context("total issuance overflow")?;
            }
        }
        prices.push(
            payment
                .quote_at_parent(height, issued)
                .map_err(anyhow::Error::msg)?,
        );
    }
    Ok(prices)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FundingContext {
    pub committee: String,
    network_magic: u32,
    genesis: String,
    parent: String,
    height: u64,
    origin_epoch: u64,
    gross_issuance: String,
    pub total_mined: Option<String>,
    records: Vec<Record>,
}
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Record {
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
    pub fn location(&self) -> (Outpoint, u64) {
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
    pub fn unpack(self, expected: &Outpoint) -> Result<(SettledRecord, Option<Vec<u8>>)> {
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

impl FundingContext {
    pub fn recover(
        self,
        expected: [u8; 32],
        network: bth_address_codec::Network,
        plan: &Plan,
        mut recover_owned: impl FnMut(
            &SettledRecord,
            Option<Vec<u8>>,
            u32,
            [u8; 32],
        ) -> Result<Option<(Opening, RistrettoPrivate)>>,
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
                let owned = recover_owned(&record, kem, anchor.network, anchor.genesis)?.context(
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

pub use crate::{chain_network, network_magic};
