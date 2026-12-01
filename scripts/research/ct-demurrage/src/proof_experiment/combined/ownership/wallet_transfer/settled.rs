//! Rings resolved from the accepted native and confidential output sets.
use super::*;

#[derive(Clone)]
pub enum SettledRecord {
    Reward(coinbase::CoinbaseRecord),
    Payment {
        txid: [u8; 32],
        index: u32,
        created: u64,
        bytes: Vec<u8>,
    },
}

pub(super) enum SettledOutput {
    Reward(ReducedTxOut, Tag),
    Payment(Output),
}
impl RingOutput for SettledOutput {
    const SETTLED: bool = true;
    const PUBLIC_COINBASE: bool = false;
    fn ring_member(&self) -> ReducedTxOut {
        match self {
            Self::Reward(member, _) => member.clone(),
            Self::Payment(out) => out.ring_member(),
        }
    }
    fn tags(&self) -> &[Tag] {
        match self {
            Self::Reward(_, tag) => std::slice::from_ref(tag),
            Self::Payment(out) => out.tags(),
        }
    }
}

pub fn payment_epoch(
    network: u32,
    genesis: [u8; 32],
    index: u32,
    bytes: &[u8],
) -> Result<u64, String> {
    let out = Output::decode(
        bytes,
        &Context {
            network,
            genesis,
            index,
            bridge_domains: &[],
        },
    )
    .map_err(|_| "invalid settled output")?;
    let [tag] = out.tags() else {
        return Err("expected domestic output tag".into());
    };
    if tag.origin[0] != 0 || tag.origin[1..33] != genesis || tag.weight != 950_000 {
        return Err("invalid settled payment origin".into());
    }
    Ok(u64::from_le_bytes(tag.origin[33..].try_into().unwrap()))
}

pub fn is_settled_transfer(tx: &[u8]) -> bool {
    tx.get(40..72) == Some(wire::settlement_policy().as_slice())
}
pub fn settled_references(
    tx: &[u8],
    network: u32,
    genesis: [u8; 32],
    tip: [u8; 32],
    parent_height: u64,
) -> Result<Vec<([u8; 32], u32)>, String> {
    wire::input_references(
        tx,
        network,
        genesis,
        tip,
        parent_height,
        wire::settlement_policy(),
    )
}

/// Read public spend markers from a transfer whose block body has already
/// been authenticated by the ledger.
pub fn committed_key_images(
    raw: &[u8],
    network: u32,
    genesis: [u8; 32],
    parent: [u8; 32],
    parent_height: u64,
) -> Result<Vec<[u8; 32]>, String> {
    let policy = if is_settled_transfer(raw) {
        wire::settlement_policy()
    } else {
        wire::coinbase_policy()
    };
    Ok(
        wire::public_inputs(raw, network, genesis, parent, parent_height, policy)?
            .into_iter()
            .map(|input| input.image)
            .collect(),
    )
}

/// Supported number of distinct public outpoints in a domestic proof.
pub const MIN_FUNDING_RECORDS: usize = RING_SIZE;
pub const MAX_FUNDING_RECORDS: usize = RING_SIZE * MAX_COUNT;

/// Check the same origin tags, curve points, maturity and uniqueness used by
/// the verifier before a wallet spends time preparing a proof.
pub fn check_funding_records(
    anchor: LedgerAnchor,
    records: &[SettledRecord],
) -> Result<(), String> {
    from_records(anchor, records).map(|_| ())
}

pub(super) fn from_records(
    anchor: LedgerAnchor,
    records: &[SettledRecord],
) -> Result<Parent<SettledOutput>, String> {
    use std::collections::BTreeMap;
    if !(MIN_FUNDING_RECORDS..=MAX_FUNDING_RECORDS).contains(&records.len())
        || anchor.gross_issuance == 0
    {
        return Err("invalid settled ring set or issuance".into());
    }
    let height = anchor
        .height
        .checked_add(1)
        .ok_or("inclusion height overflow")?;
    let mut terms = Terms {
        network: anchor.network,
        genesis: anchor.genesis,
        created: anchor
            .epoch
            .checked_mul(ORIGIN_EPOCH_BLOCKS)
            .ok_or("epoch overflow")?,
        issued: anchor.gross_issuance,
        funding_root: None,
    };
    let mut coins = BTreeMap::new();
    let mut targets = BTreeSet::new();
    for r in records {
        let (id, created, output) = match r {
            SettledRecord::Reward(r) => {
                if r.amount == 0 || r.height / ORIGIN_EPOCH_BLOCKS != anchor.epoch {
                    return Err("invalid domestic reward".into());
                }
                (
                    (r.block, 0),
                    r.height,
                    SettledOutput::Reward(coinbase::reward_member(r)?, terms.tag(1_000_000)),
                )
            }
            SettledRecord::Payment {
                txid,
                index,
                created,
                bytes,
            } => {
                let out = Output::decode(bytes, &terms.context(*index as usize))
                    .map_err(|_| "invalid settled output")?;
                if out.tags() != [terms.tag(950_000)] {
                    return Err("unexpected domestic payment origin".into());
                }
                ((*txid, *index), *created, SettledOutput::Payment(out))
            }
        };
        if created == 0 || !height.checked_sub(created).is_some_and(|age| age > 10) {
            return Err("immature settled outpoint".into());
        }
        if !targets.insert(*output.ring_member().target_key.as_bytes())
            || coins.insert(id, Record { created, output }).is_some()
        {
            return Err("duplicate settled outpoint or target".into());
        }
    }
    let mut digest = Sha256::new();
    digest.update(b"Botho accepted domestic ring set v1\0");
    for ((txid, index), r) in &coins {
        digest.update(txid);
        digest.update(index.to_le_bytes());
        digest.update(r.created.to_le_bytes());
        match &r.output {
            SettledOutput::Reward(member, _) => {
                digest.update([0]);
                digest.update(member.public_key.as_bytes());
                digest.update(member.target_key.as_bytes());
                digest.update(AsRef::<[u8; 32]>::as_ref(&member.commitment));
            }
            SettledOutput::Payment(out) => {
                digest.update([1]);
                digest.update(hash(&[&out.encode()]));
            }
        }
    }
    terms.funding_root = Some(digest.finalize().into());
    Ok(Parent {
        terms,
        id: anchor.tip,
        height,
        coins,
        targets,
        spent: BTreeSet::new(),
    })
}
pub fn verify_settled_transfer(
    anchor: LedgerAnchor,
    records: &[SettledRecord],
    tx: &[u8],
) -> Result<archive::VerifiedTransfer, String> {
    let p = from_records(anchor, records)?;
    if p.coins.keys().copied().ne(settled_references(
        tx,
        anchor.network,
        anchor.genesis,
        anchor.tip,
        anchor.height,
    )?) {
        return Err("settled outpoint set mismatch".into());
    }
    archive::verified_transfer(&p, p.terms.funding_root.unwrap(), tx)
}
