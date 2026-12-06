//! Inactive wallet/proof integration on a content-addressed funding snapshot.
use super::*;
#[cfg(any(test, feature = "wallet-prover"))]
use bth_account_keys::PublicAddress;
use bth_cluster_tax::{BLOCKS_PER_YEAR_5S as YEAR, SETTLEMENT_HORIZON_BLOCKS as HORIZON};
#[cfg(any(test, feature = "wallet-prover"))]
use bth_crypto_ring_signature::KeyImage;
#[cfg(test)]
use bth_ct_opening_reference::{open, recover_spend};
#[cfg(any(test, feature = "wallet-prover"))]
use bth_ct_opening_reference::{seal, Opening};
use bth_ct_opening_reference::{Context, Output, Tag};
#[cfg(any(test, feature = "wallet-prover"))]
use bth_util_from_random::OsRng;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::OnceLock};
pub(crate) mod archive;
mod block;
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod chain;
mod coinbase;
#[cfg(all(
    test,
    feature = "coinbase-rehearsal",
    any(target_os = "linux", target_os = "macos")
))]
mod coinbase_rehearsal;
mod parent;
#[cfg(any(test, feature = "wallet-prover"))]
mod payer;
mod settled;
#[cfg(all(
    test,
    feature = "coinbase-rehearsal",
    feature = "standalone-wallet",
    any(target_os = "linux", target_os = "macos")
))]
mod settlement_rehearsal;
mod wire;
use parent::*;
use wire::Body;
#[cfg(any(test, feature = "wallet-prover"))]
use wire::Input;

const UNIT: u64 = 250_000_000_000;
const BITS: u8 = 2;
const HEIGHT: u64 = 1000;
fn hash(slices: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for s in slices {
        h.update(s);
    }
    h.finalize().into()
}
fn bp() -> &'static BulletproofGens {
    static BP: OnceLock<BulletproofGens> = OnceLock::new();
    BP.get_or_init(|| BulletproofGens::new(32768, 1))
}
#[cfg(any(test, feature = "wallet-prover"))]
fn blind() -> Scalar {
    Scalar::from_canonical_bytes(random_scalar(&mut OsRng).to_bytes()).unwrap()
}
fn commitment_of(o: &Output) -> [u8; 32] {
    *AsRef::<[u8; 32]>::as_ref(&o.ring_member().commitment)
}
fn ring_terms<O: RingOutput>(
    parent: &Parent<O>,
    records: &[&Record<O>],
) -> Result<(u64, u64), String> {
    let (weight, oldest) = ring_weight_and_oldest(parent, records)?;
    Ok((parent.terms.factor(weight), parent.height - oldest))
}

fn ring_weight_and_oldest<O: RingOutput>(
    parent: &Parent<O>,
    records: &[&Record<O>],
) -> Result<(u32, u64), String> {
    let mut weight = 0;
    let mut oldest = parent.height;
    for record in records {
        let [entry] = record.output.tags() else {
            return Err("expected one domestic origin".into());
        };
        if entry.origin != parent.terms.tag(1_000_000).origin {
            return Err("unexpected origin".into());
        }
        weight = weight.max(entry.weight);
        oldest = oldest.min(record.created);
    }
    if weight < 950_000 {
        return Err("output exceeds ring origin weight".into());
    }
    Ok((weight, oldest))
}
#[cfg(test)]
fn payment_tag() -> Tag {
    LEGACY.tag(950_000)
}

// The receiver of the transaction reconstructs the arithmetic and rings using
// public bytes alone.
fn statement(
    parent: &Parent<impl RingOutput>,
    body: &Body,
    charges: &[[u8; 32]],
) -> Result<Public, String> {
    if body.inputs.len() != charges.len() {
        return Err("charge count".into());
    }
    let mut network = [0; 32];
    network[..4].copy_from_slice(&parent.terms.network.to_le_bytes());
    let fo = parent.terms.factor(950_000);
    let mut inputs = Vec::new();
    let mut rings = Vec::new();
    for (i, charge) in body.inputs.iter().zip(charges) {
        let records = parent.resolve(&i.refs)?;
        let (fi, elapsed) = ring_terms(parent, &records)?;
        let ring: Vec<_> = records.iter().map(|r| r.output.ring_member()).collect();
        let mut context = Sha256::new();
        context.update(b"CT1 research resolved ring v1\0");
        if let Some(root) = parent.terms.funding_root {
            context.update(b"Botho detached domestic inputs v1\0");
            context.update(root);
            context.update(parent.terms.issued.to_le_bytes());
        }
        for (((id, index), member), record) in i.refs.iter().zip(&ring).zip(records) {
            context.update(id);
            context.update(index.to_le_bytes());
            context.update(record.created.to_le_bytes());
            context.update(member.target_key.as_bytes());
            context.update(AsRef::<[u8; 32]>::as_ref(&member.commitment));
            for entry in record.output.tags() {
                context.update(entry.origin);
                context.update(entry.weight.to_le_bytes());
            }
        }
        rings.push(ring);
        inputs.push(PublicStatement {
            version: 1,
            network,
            context: context.finalize().into(),
            token: 0,
            input_factor: fi,
            output_factor: fo,
            elapsed,
            schedule: ChargeSchedule::Protocol10 {
                height: parent.height,
            },
            year: YEAR,
            horizon: HORIZON,
            amount_commitment: i.pseudo,
            charge_commitment: *charge,
        });
    }
    let arithmetic = Statement {
        version: public_ratio::EXIT_VERSION,
        network,
        genesis: parent.terms.genesis,
        parent: parent.id,
        policy: wire::policy(parent),
        body: hash(&[b"CT1 research unsigned body v1\0", &body.encode(parent)]),
        height: parent.height,
        expiry: parent.height,
        significant_bits: BITS,
        base_unit: UNIT,
        fee: body.fee,
        inputs,
        outputs: body.outputs.iter().map(commitment_of).collect(),
    };
    Ok(Public { arithmetic, rings })
}

#[cfg(any(test, feature = "wallet-prover"))]
struct Coin {
    id: Outpoint,
    opening: Opening,
    key: RistrettoPrivate,
}
#[cfg(any(test, feature = "wallet-prover"))]
struct Prepared {
    body: Body,
    public: Public,
    secret: Secret,
    charges: Vec<[u8; 32]>,
}
#[cfg(test)]
fn prepare(parent: &Parent, count: usize) -> Result<Prepared, String> {
    prepare_for(
        parent,
        count,
        &Wallet::fixture(1),
        &Wallet::fixture(2).address,
    )
}

#[cfg(test)]
fn prepare_for(
    parent: &Parent,
    count: usize,
    payer: &Wallet,
    recipient: &PublicAddress,
) -> Result<Prepared, String> {
    prepare_payment(parent, count, recipient, |ctx, output| match recover_spend(
        ctx,
        output,
        &payer.view,
        &payer.spend,
        &payer.kem,
    ) {
        Ok(owned) => Ok(Some(owned)),
        Err(bth_ct_opening_reference::Error::InvalidOpening) => Ok(None),
        Err(_) => Err("malformed parent output".into()),
    })
}

#[cfg(test)]
fn prepare_payment<O: RingOutput>(
    parent: &Parent<O>,
    count: usize,
    recipient: &PublicAddress,
    recover: impl Fn(&Context<'_>, &O) -> Result<Option<(Opening, RistrettoPrivate)>, String>,
) -> Result<Prepared, String> {
    if !(1..=16).contains(&count) {
        return Err("input count".into());
    }
    let mut coins = Vec::new();
    let mut decoys = Vec::new();
    for (id, record) in &parent.coins {
        if !parent.mature(record) {
            continue;
        }
        match recover(&parent.terms.context(id.1 as usize), &record.output)? {
            Some((opening, key)) if !parent.spent.contains(KeyImage::from(&key).as_bytes()) => {
                coins.push(Coin {
                    id: *id,
                    opening,
                    key,
                });
            }
            _ => decoys.push(*id),
        }
    }
    if coins.len() < count || decoys.len() < RING_SIZE - 1 {
        return Err("insufficient mature wallet inputs or decoys".into());
    }
    coins.truncate(count);
    // Prefer recently accepted records in this fixture so later transfers
    // exercise rings composed entirely of descendants. Ties keep outpoint order.
    decoys.sort_by_key(|id| std::cmp::Reverse(parent.coins[id].created));
    decoys.truncate(RING_SIZE - 1);
    let rings = coins
        .iter()
        .map(|coin| {
            let mut ring = decoys.clone();
            ring.push(coin.id);
            ring.sort_unstable();
            ring
        })
        .collect();
    prepare_rings(parent, coins, rings, |sum, charge| {
        let fee =
            u64::try_from(u128::from(UNIT) * count as u128 + charge).map_err(|_| "fee overflow")?;
        let available = sum.checked_sub(fee.into()).ok_or("insufficient funds")?;
        let outputs = (0..count)
            .map(|i| {
                let value = u64::try_from(
                    available / count as u128 + u128::from((i as u128) < available % count as u128),
                )
                .map_err(|_| "output amount")?;
                Ok((recipient, value, Some([0x72; 66])))
            })
            .collect::<Result<_, String>>()?;
        Ok((fee, outputs))
    })
}

#[cfg(any(test, feature = "wallet-prover"))]
type Destinations<'a> = Vec<(&'a PublicAddress, u64, Option<[u8; 66]>)>;

#[cfg(any(test, feature = "wallet-prover"))]
fn prepare_rings<'a, O: RingOutput>(
    parent: &Parent<O>,
    coins: Vec<Coin>,
    rings: Vec<Vec<Outpoint>>,
    allocate: impl FnOnce(u128, u128) -> Result<(u64, Destinations<'a>), String>,
) -> Result<Prepared, String> {
    let count = coins.len();
    let fo = parent.terms.factor(950_000);
    let schedule = ChargeSchedule::Protocol10 {
        height: parent.height,
    };
    let mut candidates = Vec::new();
    let mut sum = 0u128;
    let mut total_charge = 0u128;
    for (coin, refs) in coins.iter().zip(rings) {
        let v = coin.opening.amount;
        let (fi, age) = ring_terms(parent, &parent.resolve(&refs)?)?;
        let c = Candidate::construct(v, fi, fo, age, schedule, YEAR, HORIZON);
        sum += u128::from(v);
        total_charge += u128::from(c.result("settled"));
        candidates.push((refs, c));
    }
    let (fee, destinations) = allocate(sum, bucket(total_charge, BITS))?;
    let mut outputs = Vec::new();
    let mut output_witnesses = Vec::new();
    let mut remaining_blind = Scalar::ZERO;
    for (i, (recipient, value, memo)) in destinations.into_iter().enumerate() {
        let (out, w) = seal(
            &parent.terms.context(i),
            recipient,
            value,
            memo,
            &[parent.terms.tag(950_000)],
        )
        .map_err(|_| "seal output")?;
        let b = Option::<Scalar>::from(Scalar::from_canonical_bytes(w.blinding))
            .ok_or("output blind")?;
        remaining_blind += b;
        output_witnesses.push(OutputWitness {
            value,
            bits_value: n(value),
            blind: b,
        });
        outputs.push(out);
    }
    let mut inputs = Vec::new();
    let mut witnesses = Vec::new();
    let mut charges = Vec::new();
    let mut keys = Vec::new();
    let mut ring_blinds = Vec::new();
    let mut real_indices = Vec::new();
    for (i, (coin, (refs, c))) in coins.into_iter().zip(candidates).enumerate() {
        real_indices.push(
            refs.binary_search(&coin.id)
                .expect("real outpoint was inserted"),
        );
        let amount = coin.opening.amount;
        let charge = c.result("settled");
        let amount_blind = if i + 1 == count {
            remaining_blind
        } else {
            blind()
        };
        remaining_blind -= amount_blind;
        let charge_blind = blind();
        inputs.push(Input {
            refs,
            image: *KeyImage::from(&coin.key).as_bytes(),
            pseudo: project_commit(amount, amount_blind, 0),
        });
        charges.push(project_commit(charge, charge_blind, 0));
        keys.push(coin.key);
        ring_blinds.push(
            Option::<curve25519_dalek::Scalar>::from(
                curve25519_dalek::Scalar::from_canonical_bytes(coin.opening.blinding),
            )
            .ok_or("funding blind")?,
        );
        witnesses.push(Witness {
            values: c.wires.into_iter().map(|v| v.value).collect(),
            amount,
            charge,
            amount_blind,
            charge_blind,
        });
    }
    let body = Body {
        fee,
        inputs,
        outputs,
    };
    let public = statement(parent, &body, &charges)?;
    let (lo, hi) = public.arithmetic.endpoints()?;
    let arithmetic = CombinedWitness {
        inputs: witnesses,
        outputs: output_witnesses,
        lo_gap: (total_charge - lo).into(),
        hi_gap: (hi - total_charge).into(),
    };
    Ok(Prepared {
        body,
        public,
        secret: Secret {
            arithmetic,
            keys,
            ring_blinds,
            real_indices,
        },
        charges,
    })
}
#[cfg(test)]
fn emit(snapshot: &[u8], count: usize, height: u64) -> Result<Vec<u8>, String> {
    let parent = Parent::from_snapshot(snapshot, height)?;
    signed_for(&parent, count, 1, 2)
}
#[cfg(test)]
fn signed_for(parent: &Parent, count: usize, from: u8, to: u8) -> Result<Vec<u8>, String> {
    let prepared = prepare_for(
        parent,
        count,
        &Wallet::fixture(from),
        &Wallet::fixture(to).address,
    )?;
    sign_payment(parent, prepared)
}

#[cfg(any(test, feature = "wallet-prover"))]
fn sign_payment(parent: &Parent<impl RingOutput>, prepared: Prepared) -> Result<Vec<u8>, String> {
    let proof = prove(&prepared.public, &prepared.secret, bp())?;
    Ok(wire::pack(
        &prepared.body,
        parent,
        &prepared.charges,
        &proof,
    ))
}
#[cfg(test)]
fn validate(snapshot: &[u8], tx: &[u8], height: u64) -> Result<(), String> {
    let parent = Parent::from_snapshot(snapshot, height)?;
    checked_body(&parent, tx)?;
    Ok(())
}
fn checked_body(parent: &Parent<impl RingOutput>, tx: &[u8]) -> Result<(Body, Metrics), String> {
    let (body, charges, envelope) = wire::unpack(tx, parent)?;
    if body.inputs.iter().any(|i| parent.spent.contains(&i.image)) {
        return Err("input key image already spent".into());
    }
    if body.outputs.iter().any(|out| {
        parent
            .targets
            .contains(out.ring_member().target_key.as_bytes())
    }) {
        return Err("output target already exists".into());
    }
    let public = statement(parent, &body, &charges)?;
    let metrics = verify_protocol10(&public, &envelope, bp(), parent.height)?;
    Ok((body, metrics))
}
#[cfg(test)]
fn reconcile(snapshot: &[u8], raw: &[u8], height: u64) -> Result<(u128, u64), String> {
    let parent = Parent::from_snapshot(snapshot, height)?;
    let (body, _, _) = wire::unpack(raw, &parent)?;
    let recipient = Wallet::fixture(2);
    let payer = Wallet::fixture(1);
    let mut incoming = 0u128;
    for (index, out) in body.outputs.iter().enumerate() {
        let w = open(
            &context(index),
            out,
            &recipient.view,
            recipient.address.spend_public_key(),
            &recipient.kem,
        )
        .map_err(|_| "recipient opening")?;
        if w.memo != Some([0x72; 66]) {
            return Err("recipient memo".into());
        }
        incoming += u128::from(w.amount);
    }
    let expected: BTreeSet<_> = body.inputs.iter().map(|i| i.image).collect();
    let mut found = BTreeSet::new();
    let mut spent = 0u128;
    for ((_, index), record) in &parent.coins {
        if let Ok((o, k)) = recover_spend(
            &context(*index as usize),
            &record.output,
            &payer.view,
            &payer.spend,
            &payer.kem,
        ) {
            let image = *KeyImage::from(&k).as_bytes();
            if expected.contains(&image) {
                found.insert(image);
                spent += u128::from(o.amount);
            }
        }
    }
    if expected != found || spent != incoming + u128::from(body.fee) {
        return Err("wallet accounting".into());
    }
    Ok((incoming, body.fee))
}

#[test]
fn wallet_public_ratio_circuit_sizes() {
    assert_eq!(
        (
            LEGACY.factor(tag().weight),
            LEGACY.factor(payment_tag().weight)
        ),
        (1992, 1942)
    );
    let parent = Parent::from_snapshot(&bank(), HEIGHT).unwrap();
    for count in [1, 4, 16] {
        let p = prepare(&parent, count).unwrap();
        let (envelope, prover) = prove_measured(&p.public, &p.secret, bp()).unwrap();
        let verifier = verify_protocol10(&p.public, &envelope, bp(), HEIGHT).unwrap();
        assert_eq!(prover.multipliers, 300 * count + 136);
        assert_eq!(prover.multipliers, verifier.multipliers);
        assert_eq!(prover.constraints, verifier.constraints);
        println!(
            "WALLET_CIRCUIT n={count} multipliers={} constraints={} proof_bytes={} tx_bytes={}",
            prover.multipliers,
            prover.constraints,
            envelope.arithmetic_proof.len(),
            wire::pack(&p.body, &parent, &p.charges, &envelope).len()
        );
    }
}

#[test]
fn recovered_wallet_outputs_fund_a_verified_transfer() {
    let snapshot = bank();
    let tx = emit(&snapshot, 1, HEIGHT).unwrap();
    validate(&snapshot, &tx, HEIGHT).unwrap();
    let (received, fee) = reconcile(&snapshot, &tx, HEIGHT).unwrap();
    assert!(received > 0 && fee > UNIT);
    assert!(validate(&snapshot, &tx, HEIGHT + 1).is_err());
    // A different, well-formed memo ciphertext still parses, but cannot verify
    // under the original proof.
    let p = Parent::from_snapshot(&snapshot, HEIGHT).unwrap();
    let (body, c, e) = wire::unpack(&tx, &p).unwrap();
    let mut output = body.outputs[0].encode();
    let memo_at = 32 * 3 + 1088 + 72 + 1;
    output[memo_at] ^= 1;
    let changed = Body {
        outputs: vec![Output::decode(&output, &context(0)).unwrap()],
        ..body
    };
    let altered = wire::pack(&changed, &p, &c, &e);
    assert!(wire::unpack(&altered, &p).is_ok());
    assert!(validate(&snapshot, &altered, HEIGHT).is_err());
}

#[cfg(all(test, target_arch = "wasm32"))]
mod browser {
    use super::*;
    use wasm_bindgen::prelude::*;
    /// Private funding identities and framing for the inactive wallet
    /// rehearsal.
    #[wasm_bindgen]
    pub struct FixtureChain {
        parent: Parent,
    }

    #[wasm_bindgen]
    impl FixtureChain {
        #[wasm_bindgen(constructor)]
        pub fn new(snapshot: &[u8]) -> Result<FixtureChain, String> {
            Ok(Self {
                parent: Parent::from_snapshot(snapshot, HEIGHT)?,
            })
        }
        pub fn tip(&self) -> Vec<u8> {
            self.parent.id.to_vec()
        }
        pub fn append(&mut self, block: &[u8]) -> Result<(), String> {
            block::Delta::verify(&self.parent, block)?.apply(&mut self.parent);
            Ok(())
        }
        pub fn spend(
            &self,
            expected_tip: &[u8],
            count: u32,
            from: u8,
            to: u8,
        ) -> Result<Vec<u8>, String> {
            if self.parent.id.as_slice() != expected_tip {
                return Err("checkpoint mismatch".into());
            }
            signed_for(&self.parent, count as usize, from, to)
        }
    }

    #[wasm_bindgen]
    pub fn warm_generators() {
        let _ = bp();
    }
    #[wasm_bindgen]
    pub fn send(snapshot: &[u8], count: u32, height: u32) -> Result<Vec<u8>, String> {
        emit(snapshot, count as usize, height.into())
    }
    #[wasm_bindgen]
    pub fn verify_transfer(snapshot: &[u8], tx: &[u8], height: u32) -> bool {
        validate(snapshot, tx, height.into()).is_ok()
    }
    #[wasm_bindgen]
    pub fn reconcile_wallets(snapshot: &[u8], tx: &[u8], height: u32) -> Result<String, String> {
        let (sum, fee) = reconcile(snapshot, tx, height.into())?;
        Ok(format!("{sum} {fee}"))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod runner;
