//! Offline arithmetic relation for a short window of domestic, single-origin
//! fees. The caller supplies already-resolved ring metadata and an
//! authenticated anchor. Neither a wallet transaction nor a validator admission
//! path uses this relation.
use super::*;
use bth_cluster_tax::{
    monetary::mainnet_policy_mirror, ClusterFactorCurve, BLOCKS_PER_YEAR_5S,
    SETTLEMENT_HORIZON_BLOCKS,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
mod envelope;
mod tests;

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
enum Method {
    #[default]
    Exact,
    Bounded,
}

const EPOCH: u64 = ownership::wallet_transfer::archive::ORIGIN_EPOCH_BLOCKS;
const BASE: u64 = 250_000_000_000;
const BITS: u8 = 2;
const MAX_HEIGHTS: u64 = 4;
const GENESIS: [u8; 32] = [
    52, 204, 215, 36, 130, 184, 188, 72, 210, 148, 149, 26, 22, 68, 6, 46, 150, 246, 125, 185, 247,
    38, 235, 230, 59, 89, 240, 143, 145, 12, 176, 155,
];
const POLICY: &[u8] = b"botho/inactive/domestic-protocol10-2bit-250000000000";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolvedRing {
    oldest: u64,
    max_weight: u32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    parent: [u8; 32],
    height: u64,
    total_mined: u128,
    origin_epoch: u64,
    origin_issued: u128,
    rings: Vec<ResolvedRing>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payment {
    body_digest: [u8; 32],
    expiry: u64,
    fee: u64,
    amounts: Vec<[u8; 32]>,
    outputs: Vec<[u8; 32]>,
}

impl Anchor {
    fn statements(&self, payment: &Payment) -> Result<Vec<Statement>, String> {
        let span = payment
            .expiry
            .checked_sub(self.height)
            .ok_or("expiry before anchor")?;
        if !(1..=MAX_HEIGHTS).contains(&span)
            || !(1..=MAX_COUNT).contains(&self.rings.len())
            || self.rings.len() != payment.amounts.len()
            || !(1..=MAX_COUNT).contains(&payment.outputs.len())
        {
            return Err("unsupported interval or payment shape".into());
        }
        if self.origin_epoch > self.height / EPOCH
            || self.origin_issued == 0
            || self.origin_issued > self.total_mined
        {
            return Err("invalid domestic origin at anchor".into());
        }
        let first = self.height + 1;
        for ring in &self.rings {
            if !matches!(ring.max_weight, 950_000 | 1_000_000)
                || ring.oldest / EPOCH < self.origin_epoch
                || !first.checked_sub(ring.oldest).is_some_and(|age| age > 10)
            {
                return Err("invalid resolved ring terms".into());
            }
        }
        let mut network = [0; 32];
        network[..4].copy_from_slice(b"BTHM");
        let policy_id: [u8; 32] = Sha256::digest(POLICY).into();
        let curve = ClusterFactorCurve::default_params();
        let policy = mainnet_policy_mirror();
        let (mut total, mut issued) = (self.total_mined, self.origin_issued);
        let mut rows = Vec::new();
        for height in first..=payment.expiry {
            let base = curve.factor(issued).max(1500);
            let factor = |weight: u32| 1000 + (base - 1000) * u64::from(weight) / 1_000_000;
            let inputs = self
                .rings
                .iter()
                .zip(&payment.amounts)
                .map(|(ring, amount)| PublicStatement {
                    version: 1,
                    network,
                    context: payment.body_digest,
                    token: 0,
                    input_factor: factor(ring.max_weight),
                    output_factor: factor(950_000),
                    elapsed: height - ring.oldest,
                    schedule: ChargeSchedule::Protocol10 { height },
                    year: BLOCKS_PER_YEAR_5S,
                    horizon: SETTLEMENT_HORIZON_BLOCKS,
                    amount_commitment: *amount,
                    // The per-height charge is an internal R1CS variable.
                    charge_commitment: [0; 32],
                })
                .collect();
            rows.push(Statement {
                version: public_ratio::EXIT_VERSION,
                network,
                genesis: GENESIS,
                parent: self.parent,
                policy: policy_id,
                body: payment.body_digest,
                height,
                expiry: height,
                significant_bits: BITS,
                base_unit: BASE,
                fee: payment.fee,
                inputs,
                outputs: payment.outputs.clone(),
            });
            if height < payment.expiry {
                let reward = u128::from(policy.block_reward_at(height, total));
                total = total.checked_add(reward).ok_or("total issuance overflow")?;
                if height / EPOCH == self.origin_epoch {
                    issued = issued
                        .checked_add(reward)
                        .ok_or("origin issuance overflow")?;
                }
            }
        }
        Ok(rows)
    }

    fn transcript(&self, payment: &Payment, rows: &[Statement]) -> Transcript {
        let mut t = Transcript::new(b"botho/inactive/domestic-fee-window-dominant-exit-v2");
        t.append_message(
            b"chain",
            b"botho/mainnet/34ccd72482b8bc48d294951a1644062e96f67db9f726ebe63b59f08f910cb09b",
        );
        t.append_message(b"policy", b"protocol10-domestic-2bit-250000000000");
        t.append_message(b"parent", &self.parent);
        t.append_u64(b"anchor-height", self.height);
        t.append_u64(b"expiry", payment.expiry);
        t.append_u64(b"origin-epoch", self.origin_epoch);
        t.append_message(b"total-mined", &self.total_mined.to_le_bytes());
        t.append_message(b"origin-issued", &self.origin_issued.to_le_bytes());
        for ring in &self.rings {
            t.append_u64(b"oldest", ring.oldest);
            t.append_u64(b"max-weight", u64::from(ring.max_weight));
        }
        for row in rows {
            row.append_statement(&mut t, Controls::COMPLETE);
        }
        t
    }
}

// A fixed exit term (or identically zero exit on both sides) and increasing
// holding coefficient give a nondecreasing maximum, including floors and caps.
fn monotone_edge(a: &PublicStatement, b: &PublicStatement) -> bool {
    let coefficients = |s: &PublicStatement| {
        let (holding, exit) = s.schedule.rates();
        let coeff = |rate, factor, blocks| {
            u128::from(rate) * u128::from(factor - 1000u64) * u128::from(blocks)
        };
        (
            coeff(holding, s.input_factor, s.elapsed),
            coeff(exit, s.input_factor, s.horizon),
            coeff(exit, s.output_factor, s.horizon),
        )
    };
    let (h1, i1, o1) = coefficients(a);
    let (h2, i2, o2) = coefficients(b);
    h1 <= h2 && ((i1 == i2 && o1 == o2) || (i1 <= o1 && i2 <= o2))
}

fn checked_rows(rows: &[Statement]) -> Vec<usize> {
    let mut check = vec![false; rows.len()];
    check[0] = true;
    check[rows.len() - 1] = true;
    for (i, pair) in rows.windows(2).enumerate() {
        if !pair[0]
            .inputs
            .iter()
            .zip(&pair[1].inputs)
            .all(|(a, b)| monotone_edge(a, b))
        {
            check[i] = true;
            check[i + 1] = true;
        }
    }
    check
        .iter()
        .enumerate()
        .filter_map(|(i, needed)| needed.then_some(i))
        .collect()
}

// Select the existing exact difference-of-floors gadget when both capital
// terms fit u64 even at the largest input. For any nonnegative value v,
// floor(v I/D) - floor(v O/D) >= floor(v (I-O)/D) >= floor(v H/D).
// This reduction applies only to the auxiliary circuit. The signed statement
// and height comparisons retain the resolved age and both original rates.
fn exit_covers_holding(s: &PublicStatement) -> bool {
    let (holding, exit) = s.schedule.rates();
    let capital =
        |factor: u64| u128::from(exit) * u128::from(factor - 1000) * u128::from(s.horizon);
    let input = capital(s.input_factor);
    let output = capital(s.output_factor);
    let accrued = u128::from(holding) * u128::from(s.input_factor - 1000) * u128::from(s.elapsed);
    input > output && input <= u128::from(K) * u128::from(s.year) && accrued <= input - output
}

fn constrain<CS: ConstraintSystem>(
    cs: &mut CS,
    rows: &[Statement],
    amounts: &[LinearCombination],
    outputs: &[LinearCombination],
    witnesses: Option<&[CombinedWitness]>,
    method: Method,
) -> Result<(), String> {
    if method == Method::Bounded {
        return envelope::Bounds::new(rows)?.constrain(
            cs,
            &rows[0],
            amounts,
            outputs,
            witnesses.map(|w| &w[0]),
        );
    }
    for index in checked_rows(rows) {
        let mut arithmetic = rows[index].clone();
        for input in &mut arithmetic.inputs {
            if exit_covers_holding(input) {
                input.elapsed = 0;
            }
        }
        let witness = witnesses.map(|w| &w[index]);
        let charges = (0..amounts.len())
            .map(|i| {
                cs.allocate(witness.map(|w| Scalar::from(w.inputs[i].charge)))
                    .map(LinearCombination::from)
                    .map_err(|e| e.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Each copy consumes the very same committed input and output variables.
        allocate(
            cs,
            &arithmetic,
            amounts,
            &charges,
            outputs,
            witness,
            Controls::COMPLETE,
        )?;
    }
    Ok(())
}

fn verify(
    anchor: &Anchor,
    payment: &Payment,
    bytes: &[u8],
    bp: &BulletproofGens,
    method: Method,
) -> Result<Metrics, String> {
    let rows = anchor.statements(payment)?;
    rows[0].group_balance()?;
    let gens = rows[0].inputs[0].gens();
    let mut transcript = anchor.transcript(payment, &rows);
    if method == Method::Bounded {
        transcript.append_message(b"fee-relation", b"interval-coefficient-envelope-v1");
    }
    let mut verifier = Verifier::new(&mut transcript);
    let mut register = |points: &[[u8; 32]]| {
        points
            .iter()
            .map(|p| verifier.commit(CompressedRistretto(*p)).into())
            .collect::<Vec<_>>()
    };
    let amounts = register(&payment.amounts);
    let outputs = register(&payment.outputs);
    constrain(&mut verifier, &rows, &amounts, &outputs, None, method)?;
    let proof = R1CSProof::from_bytes(bytes).map_err(|e| e.to_string())?;
    let metrics = verifier.metrics();
    verifier
        .verify(&proof, &gens, bp)
        .map_err(|e| e.to_string())?;
    Ok(metrics)
}
