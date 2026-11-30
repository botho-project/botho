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
pub(super) fn context(index: usize) -> Context<'static> {
    Context {
        network: NETWORK,
        genesis: GENESIS,
        index: index as u32,
        bridge_domains: &[],
    }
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
pub(super) struct Record {
    pub output: Output,
    pub created: u64,
}
pub(super) struct Parent {
    pub id: [u8; 32],
    pub height: u64,
    pub coins: BTreeMap<Outpoint, Record>,
    pub targets: BTreeSet<[u8; 32]>,
    pub spent: BTreeSet<[u8; 32]>,
}
pub(super) fn tag() -> Tag {
    let mut origin = [0; 41];
    origin[1..33].copy_from_slice(&GENESIS);
    Tag {
        origin,
        weight: 1_000_000,
    }
}
#[cfg(test)]
pub(super) fn bank() -> Vec<u8> {
    let owner = Wallet::fixture(1);
    let other = Wallet::fixture(3);
    let mut raw = MAGIC.to_vec();
    for i in 0..SLOTS {
        let recipient = if i % 2 == 0 && i < 32 { &owner } else { &other };
        let (out, _) = seal(
            &context(0),
            &recipient.address,
            2_000_000_000_000 + 7103 * i as u64,
            None,
            &[tag()],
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
        let mut rest = raw.strip_prefix(MAGIC).ok_or("parent format")?;
        let mut coins = BTreeMap::new();
        let mut targets = BTreeSet::new();
        for _ in 0..SLOTS {
            let original = rest;
            let output = Output::read(&mut rest, &context(0)).map_err(|_| "parent record")?;
            if output.tags() != [tag()]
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
                        created: CREATED,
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
        let id = hash(&[MAGIC, &(height - 1).to_le_bytes(), raw]);
        Ok(Self {
            id,
            height,
            coins,
            targets,
            spent: BTreeSet::new(),
        })
    }

    pub fn resolve(&self, refs: &[Outpoint]) -> Result<Vec<&Record>, String> {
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

    pub fn mature(&self, record: &Record) -> bool {
        // Keep the fixture's existing ten-block waiting period for each output.
        self.height
            .checked_sub(record.created)
            .is_some_and(|age| age > 10)
    }
}
