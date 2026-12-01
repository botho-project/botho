//! Public mining rewards used as CT ring members at a pinned protocol 10
//! parent.
use super::*;
use bth_crypto_keys::CompressedRistrettoPublic;
use std::collections::BTreeMap;

/// Public fields of an accepted direct coinbase output. The ledger caller
/// authenticates the creating body and derivation context before construction.
#[derive(Clone, Copy)]
pub struct CoinbaseRecord {
    pub block: [u8; 32],
    pub height: u64,
    pub amount: u64,
    pub target_key: [u8; 32],
    pub public_key: [u8; 32],
}

pub(super) struct CoinbaseOutput {
    pub(super) record: CoinbaseRecord,
    member: ReducedTxOut,
    tag: Tag,
}

impl RingOutput for CoinbaseOutput {
    const PUBLIC_COINBASE: bool = true;
    fn ring_member(&self) -> ReducedTxOut {
        self.member.clone()
    }
    fn tags(&self) -> &[Tag] {
        std::slice::from_ref(&self.tag)
    }
}

fn point(bytes: &[u8; 32]) -> Result<CompressedRistrettoPublic, String> {
    let key = RistrettoPublic::try_from(bytes).map_err(|_| "invalid coinbase curve point")?;
    if bytes == &[0; 32] || key.to_bytes() != *bytes {
        return Err("identity or noncanonical coinbase point".into());
    }
    Ok(CompressedRistrettoPublic::from(&key))
}

pub(super) fn reward_member(r: &CoinbaseRecord) -> Result<ReducedTxOut, String> {
    Ok(ReducedTxOut {
        public_key: point(&r.public_key)?,
        target_key: point(&r.target_key)?,
        commitment: CompressedCommitment::new(
            r.amount,
            curve25519_dalek::Scalar::ZERO,
            &generators(0),
        ),
    })
}
pub(super) fn from_rewards(
    anchor: LedgerAnchor,
    records: &[CoinbaseRecord],
) -> Result<Parent<CoinbaseOutput>, String> {
    if !(RING_SIZE..=RING_SIZE * 16).contains(&records.len()) || anchor.gross_issuance == 0 {
        return Err("coinbase ring set size or missing issuance".into());
    }
    let height = anchor
        .height
        .checked_add(1)
        .ok_or("inclusion height overflow")?;
    let mut terms = Terms {
        network: anchor.network,
        genesis: anchor.genesis,
        created: records[0].height,
        issued: anchor.gross_issuance,
        funding_root: None,
    };
    let tag = terms.tag(1_000_000);
    let mut targets = BTreeSet::new();
    let mut coins = BTreeMap::new();
    for r in records {
        if r.height == 0
            || r.height / ORIGIN_EPOCH_BLOCKS != anchor.epoch
            || r.amount == 0
            || !height.checked_sub(r.height).is_some_and(|age| age > 10)
        {
            return Err("invalid coinbase amount, epoch or maturity".into());
        }
        let member = reward_member(r)?;
        if !targets.insert(r.target_key)
            || coins
                .insert(
                    (r.block, 0),
                    Record {
                        created: r.height,
                        output: CoinbaseOutput {
                            record: *r,
                            member,
                            tag,
                        },
                    },
                )
                .is_some()
        {
            return Err("duplicate coinbase outpoint or target".into());
        }
    }
    let mut digest = Sha256::new();
    digest.update(b"Botho protocol 10 coinbase ring set v1\0");
    for row in coins.values() {
        let r = &row.output.record;
        digest.update(r.block);
        digest.update(r.height.to_le_bytes());
        digest.update(r.amount.to_le_bytes());
        digest.update(r.target_key);
        digest.update(r.public_key);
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

/// Candidate references are untrusted until the caller resolves them and the
/// full proof verifies. Each coinbase uses output index zero of its block hash.
pub fn coinbase_references(
    tx: &[u8],
    network: u32,
    genesis: [u8; 32],
    tip: [u8; 32],
    parent_height: u64,
) -> Result<Vec<[u8; 32]>, String> {
    wire::input_references(
        tx,
        network,
        genesis,
        tip,
        parent_height,
        wire::coinbase_policy(),
    )?
    .into_iter()
    .map(|(id, index)| {
        if index == 0 {
            Ok(id)
        } else {
            Err("expected coinbase output index zero".into())
        }
    })
    .collect()
}

pub fn verify_coinbase_transfer(
    anchor: LedgerAnchor,
    records: &[CoinbaseRecord],
    tx: &[u8],
) -> Result<archive::VerifiedTransfer, String> {
    let p = from_rewards(anchor, records)?;
    if p.coins.keys().map(|id| id.0).ne(coinbase_references(
        tx,
        anchor.network,
        anchor.genesis,
        anchor.tip,
        anchor.height,
    )?) {
        return Err("coinbase funding set differs from referenced outpoints".into());
    }
    archive::verified_transfer(
        &p,
        p.terms.funding_root.expect("coinbase set was hashed"),
        tx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coinbase_proof_authenticates_public_rewards_and_their_age() {
        let epoch = ORIGIN_EPOCH_BLOCKS;
        let anchor = LedgerAnchor {
            network: 0x54485442,
            genesis: [17; 32],
            height: epoch + 120,
            tip: [73; 32],
            epoch: 1,
            gross_issuance: 6_000_000_000_000_000,
        };
        let mut records = Vec::new();
        let mut keys = Vec::new();
        for i in 0..RING_SIZE {
            let key = RistrettoPrivate::from(curve25519_dalek::Scalar::from(100 + i as u64));
            let ephemeral = RistrettoPrivate::from(curve25519_dalek::Scalar::from(300 + i as u64));
            records.push(CoinbaseRecord {
                block: [i as u8 + 1; 32],
                height: epoch + i as u64,
                amount: 50_000_000_000_000 - i as u64,
                target_key: RistrettoPublic::from(&key).to_bytes(),
                public_key: RistrettoPublic::from(&ephemeral).to_bytes(),
            });
            keys.push(key);
        }
        let parent = from_rewards(anchor, &records).unwrap();
        let payer = &records[0];
        let recipient = Wallet::fixture(2);
        let payment = prepare_payment(&parent, 1, &recipient.address, |_, item| {
            Ok((item.record.block == payer.block).then(|| {
                (
                    Opening {
                        amount: payer.amount,
                        blinding: [0; 32],
                        memo: None,
                    },
                    keys[0].clone(),
                )
            }))
        })
        .unwrap();
        assert_eq!(payment.public.arithmetic.inputs[0].elapsed, 121);
        let tx = sign_payment(&parent, payment).unwrap();
        assert_eq!(
            verify_coinbase_transfer(anchor, &records, &tx)
                .unwrap()
                .key_images,
            vec![*KeyImage::from(&keys[0]).as_bytes()]
        );
        records.reverse();
        verify_coinbase_transfer(anchor, &records, &tx).unwrap();
        for mutate in [
            |r: &mut CoinbaseRecord| r.amount += 1,
            |r: &mut CoinbaseRecord| r.height += 1,
            |r: &mut CoinbaseRecord| r.public_key = r.target_key,
            |r: &mut CoinbaseRecord| r.height = ORIGIN_EPOCH_BLOCKS - 1,
            |r: &mut CoinbaseRecord| r.target_key = [0; 32],
            |r: &mut CoinbaseRecord| r.height = ORIGIN_EPOCH_BLOCKS + 111,
        ] {
            let mut changed = records.clone();
            mutate(&mut changed[0]);
            assert!(verify_coinbase_transfer(anchor, &changed, &tx).is_err());
        }
        assert!(verify_coinbase_transfer(
            LedgerAnchor {
                gross_issuance: anchor.gross_issuance + 1,
                ..anchor
            },
            &records,
            &tx
        )
        .is_err());
        assert!(verify_coinbase_transfer(anchor, &records[1..], &tx).is_err());
        let mut duplicate = records.clone();
        duplicate[0] = duplicate[1];
        assert!(from_rewards(anchor, &duplicate).is_err());
        // Resolving an ordinary or payout slot as a mining reward is always invalid.
        let mut non_coinbase = tx.clone();
        let first_index = 4 + 4 + 3 * 32 + 4 * 8 + 2 + 32;
        non_coinbase[first_index] = 1;
        assert!(coinbase_references(
            &non_coinbase,
            anchor.network,
            anchor.genesis,
            anchor.tip,
            anchor.height
        )
        .is_err());
    }
}
