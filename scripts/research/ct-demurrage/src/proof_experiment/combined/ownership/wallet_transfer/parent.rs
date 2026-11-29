use super::*;
#[cfg(test)]
use bth_account_keys::PublicAddress;
#[cfg(test)]
use bth_crypto_pq::MlKem768KeyPair;
use std::collections::BTreeMap;

pub(super) const CREATED: u64 = 880;
pub(super) const NETWORK: u32 = 90;
pub(super) const GENESIS: [u8; 32] = [0x35; 32];
const SLOTS: usize = 35;
const MAGIC: &[u8] = b"CT1 research parent v1\0";
/// Public monetary state at the accepted parent of a proposed detached
/// transfer.
#[derive(Clone, Copy)]
pub struct LedgerAnchor {
    pub network: u32,
    pub genesis: [u8; 32],
    pub height: u64,
    pub tip: [u8; 32],
    pub epoch: u64,
    pub gross_issuance: u128,
}
pub const ORIGIN_EPOCH_BLOCKS: u64 = 17_280;

#[derive(Clone, Copy)]
pub(super) struct Terms {
    pub network: u32,
    pub genesis: [u8; 32],
    pub created: u64,
    pub issued: u128,
    pub funding_root: Option<[u8; 32]>,
}
pub(super) const LEGACY: Terms = Terms {
    network: NETWORK,
    genesis: GENESIS,
    created: CREATED,
    issued: 11_000_000_000_000_000,
    funding_root: None,
};
impl Terms {
    pub(super) fn context(self, index: usize) -> Context<'static> {
        Context {
            network: self.network,
            genesis: self.genesis,
            index: index as u32,
            bridge_domains: &[],
        }
    }
    pub(super) fn tag(self, weight: u32) -> Tag {
        let mut origin = [0; 41];
        origin[1..33].copy_from_slice(&self.genesis);
        origin[33..].copy_from_slice(&(self.created / ORIGIN_EPOCH_BLOCKS).to_le_bytes());
        Tag { origin, weight }
    }
    pub(super) fn factor(self, weight: u32) -> u64 {
        let base = bth_cluster_tax::ClusterFactorCurve::default_params()
            .factor(self.issued)
            .max(1500);
        1000 + (base - 1000) * u64::from(weight) / 1_000_000
    }
}
#[cfg(test)]
pub(super) fn context(index: usize) -> Context<'static> {
    LEGACY.context(index)
}

#[cfg(test)]
pub(super) struct Wallet {
    pub view: RistrettoPrivate,
    pub spend: RistrettoPrivate,
    pub kem: MlKem768KeyPair,
    pub address: PublicAddress,
}

#[cfg(test)]
impl Wallet {
    // Public fixture identities. None of these addresses may hold live funds.
    pub fn fixture(label: u8) -> Self {
        let v = curve25519_dalek::Scalar::from(u64::from(label) + 3);
        let d = curve25519_dalek::Scalar::from(u64::from(label) + 5);
        let kem = MlKem768KeyPair::from_seed(&[label; 32]);
        let view = RistrettoPrivate::from(v);
        let spend = RistrettoPrivate::from(d);
        let address = PublicAddress::new(
            &RistrettoPublic::from(&spend),
            &RistrettoPublic::from(&RistrettoPrivate::from(v * d)),
        )
        .with_pq_keys(kem.public_key().as_bytes().to_vec(), Vec::new());
        Self {
            view,
            spend,
            kem,
            address,
        }
    }
}

pub(super) type Outpoint = ([u8; 32], u32);
pub(super) trait RingOutput {
    const PUBLIC_COINBASE: bool;
    const SETTLED: bool = false;
    fn ring_member(&self) -> ReducedTxOut;
    fn tags(&self) -> &[Tag];
}

impl RingOutput for Output {
    const PUBLIC_COINBASE: bool = false;
    fn ring_member(&self) -> ReducedTxOut {
        self.ring_member()
    }
    fn tags(&self) -> &[Tag] {
        self.tags()
    }
}

pub(super) struct Record<O = Output> {
    pub output: O,
    pub created: u64,
}
pub(super) struct Parent<O = Output> {
    pub terms: Terms,
    pub id: [u8; 32],
    pub height: u64,
    pub coins: BTreeMap<Outpoint, Record<O>>,
    pub targets: BTreeSet<[u8; 32]>,
    pub spent: BTreeSet<[u8; 32]>,
}
#[cfg(test)]
pub(super) fn tag() -> Tag {
    LEGACY.tag(1_000_000)
}

pub(super) const NATIVE_MAGIC: &[u8] = b"Botho detached CT1 domestic funding v1\0";
/// The trusted funding checkpoint covers the creation height and every CT
/// output.
pub fn funding_height(raw: &[u8], expected_sha256: [u8; 32]) -> Result<u64, String> {
    if raw.len() > 256 * 1024 || hash(&[raw]) != expected_sha256 {
        return Err("detached funding checksum or size".into());
    }
    let bytes = raw
        .strip_prefix(NATIVE_MAGIC)
        .and_then(|rest| rest.get(..8))
        .ok_or("detached funding format")?;
    Ok(u64::from_le_bytes(bytes.try_into().unwrap()))
}
#[cfg(test)]
pub(super) fn bank() -> Vec<u8> {
    bank_with(LEGACY, MAGIC.to_vec())
}
#[cfg(test)]
pub(super) fn bank_with(terms: Terms, mut raw: Vec<u8>) -> Vec<u8> {
    let owner = Wallet::fixture(1);
    let other = Wallet::fixture(3);
    for i in 0..SLOTS {
        let recipient = if i % 2 == 0 && i < 32 { &owner } else { &other };
        let (out, _) = seal(
            &terms.context(0),
            &recipient.address,
            2_000_000_000_000 + 7103 * i as u64,
            None,
            &[terms.tag(1_000_000)],
        )
        .unwrap();
        raw.extend(out.encode());
    }
    raw
}
impl Parent {
    pub fn from_snapshot(raw: &[u8], height: u64) -> Result<Self, String> {
        if height <= CREATED + 10 || height >= 17280 {
            return Err("fixture height outside mature issuance epoch".into());
        }
        let rest = raw.strip_prefix(MAGIC).ok_or("parent format")?;
        let id = hash(&[MAGIC, &(height - 1).to_le_bytes(), raw]);
        Self::read_records(rest, LEGACY, height, id)
    }

    pub(super) fn at_ledger(
        raw: &[u8],
        funding_root: [u8; 32],
        anchor: LedgerAnchor,
    ) -> Result<Self, String> {
        let created = funding_height(raw, funding_root)?;
        let height = anchor
            .height
            .checked_add(1)
            .ok_or("inclusion height overflow")?;
        if created == 0
            || created / ORIGIN_EPOCH_BLOCKS != anchor.epoch
            || anchor.gross_issuance == 0
            || !height.checked_sub(created).is_some_and(|age| age > 10)
        {
            return Err("unknown or immature domestic origin".into());
        }
        let terms = Terms {
            network: anchor.network,
            genesis: anchor.genesis,
            created,
            issued: anchor.gross_issuance,
            funding_root: Some(funding_root),
        };
        Self::read_records(&raw[NATIVE_MAGIC.len() + 8..], terms, height, anchor.tip)
    }

    fn read_records(
        mut rest: &[u8],
        terms: Terms,
        height: u64,
        id: [u8; 32],
    ) -> Result<Self, String> {
        let mut coins = BTreeMap::new();
        let mut targets = BTreeSet::new();
        for _ in 0..SLOTS {
            let original = rest;
            let output = Output::read(&mut rest, &terms.context(0)).map_err(|_| "parent record")?;
            if output.tags() != [terms.tag(1_000_000)]
                || !targets.insert(*output.ring_member().target_key.as_bytes())
            {
                return Err("unexpected funding tag or duplicate key".into());
            }
            // Each record is the only output in its fixture funding transaction.
            let txid = hash(&[
                b"CT1 research funding v1\0",
                &original[..original.len() - rest.len()],
            ]);
            if coins
                .insert(
                    (txid, 0),
                    Record {
                        output,
                        created: terms.created,
                    },
                )
                .is_some()
            {
                return Err("duplicate funding record".into());
            }
        }
        if !rest.is_empty() {
            return Err("parent trailing bytes".into());
        }
        Ok(Self {
            terms,
            id,
            height,
            coins,
            targets,
            spent: BTreeSet::new(),
        })
    }
}

impl<O> Parent<O> {
    pub fn resolve(&self, refs: &[Outpoint]) -> Result<Vec<&Record<O>>, String> {
        if refs.len() != RING_SIZE || refs.windows(2).any(|w| w[0] >= w[1]) {
            return Err("ring outpoints must be distinct and ordered".into());
        }
        refs.iter()
            .map(|id| {
                let record = self.coins.get(id).ok_or("unknown parent outpoint")?;
                if !self.mature(record) {
                    return Err("immature parent outpoint".into());
                }
                Ok(record)
            })
            .collect()
    }

    pub fn mature(&self, record: &Record<O>) -> bool {
        // Keep the fixture's existing ten-block waiting period for each output.
        self.height
            .checked_sub(record.created)
            .is_some_and(|age| age > 10)
    }
}
