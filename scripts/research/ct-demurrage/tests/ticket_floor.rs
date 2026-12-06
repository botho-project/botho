//! Isolated, public-source eligibility control over already authenticated CT
//! output commitments.
use bth_crypto_ring_signature::generators;
use bth_ct_opening_reference::{Context, Output};
use bulletproofs_og::{BulletproofGens, PedersenGens, RangeProof};
use curve25519_dalek_v4::{ristretto::CompressedRistretto, scalar::Scalar};
use merlin::Transcript;
use std::{env, fs, io::Read, time::Instant};

const FLOOR: u64 = 1_000_000;
struct Statement {
    genesis: [u8; 32],
    tx: [u8; 32],
    index: u32,
    commitment: CompressedRistretto,
}

fn bases() -> PedersenGens {
    let g = generators(0);
    PedersenGens {
        B: CompressedRistretto(g.B.compress().to_bytes())
            .decompress()
            .unwrap(),
        B_blinding: CompressedRistretto(g.B_blinding.compress().to_bytes())
            .decompress()
            .unwrap(),
    }
}

impl Statement {
    fn transcript(&self) -> Transcript {
        let mut t = Transcript::new(b"Botho receipt floor study v1");
        t.append_message(b"network", b"BTHM");
        t.append_message(b"genesis", &self.genesis);
        t.append_message(b"source-transaction", &self.tx);
        t.append_u64(b"source-index", u64::from(self.index));
        t.append_u64(b"minimum-pico", FLOOR);
        t.append_message(b"source-commitment", self.commitment.as_bytes());
        t
    }
    fn adjusted(&self, g: &PedersenGens) -> CompressedRistretto {
        (self.commitment.decompress().unwrap() - Scalar::from(FLOOR) * g.B).compress()
    }
    fn prove(
        &self,
        amount: u64,
        blind: Scalar,
        g: &PedersenGens,
        bp: &BulletproofGens,
    ) -> Option<RangeProof> {
        let excess = amount.checked_sub(FLOOR)?;
        let (proof, commitment) =
            RangeProof::prove_single(bp, g, &mut self.transcript(), excess, &blind, 64).ok()?;
        (commitment == self.adjusted(g)).then_some(proof)
    }
    fn verifies(&self, proof: &RangeProof, g: &PedersenGens, bp: &BulletproofGens) -> bool {
        proof
            .verify_single(bp, g, &mut self.transcript(), &self.adjusted(g), 64)
            .is_ok()
    }
}

#[test]
fn bound_and_receipt_context() {
    let g = bases();
    let bp = BulletproofGens::new(64, 1);
    for amount in [FLOOR - 1, FLOOR, FLOOR + 1, u64::MAX] {
        let blind = Scalar::from(81u64);
        let mut s = Statement {
            genesis: [13; 32],
            tx: [35; 32],
            index: 0,
            commitment: g.commit(Scalar::from(amount), blind).compress(),
        };
        let proof = s.prove(amount, blind, &g, &bp);
        if amount < FLOOR {
            assert!(proof.is_none());
            continue;
        }
        let proof = proof.unwrap();
        assert!(s.verifies(&proof, &g, &bp));
        s.index = 1;
        assert!(!s.verifies(&proof, &g, &bp));
    }
}

fn take<const N: usize>(bytes: &mut &[u8]) -> [u8; N] {
    let mut out = [0u8; N];
    bytes.read_exact(&mut out).unwrap();
    out
}

// The independent committee reader writes the authenticated output bytes in
// tx/index order. The verifier takes only these public records and
// length-prefixed proofs.
fn statements(mut bytes: &[u8]) -> Vec<Statement> {
    let genesis = take(&mut bytes);
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let tx = take(&mut bytes);
        let index = u32::from_le_bytes(take(&mut bytes));
        let size = u32::from_le_bytes(take(&mut bytes)) as usize;
        let (record, rest) = bytes.split_at_checked(size).unwrap();
        let ctx = Context {
            network: u32::from_le_bytes(*b"BTHM"),
            genesis,
            index,
            bridge_domains: &[],
        };
        let decoded = Output::decode(record, &ctx).unwrap();
        let commitment = CompressedRistretto(decoded.ring_member().commitment.point.to_bytes());
        out.push(Statement {
            genesis,
            tx,
            index,
            commitment,
        });
        bytes = rest;
    }
    assert!(!out.is_empty());
    out
}

#[test]
#[ignore = "requires ordinary test wallet openings and the signed fixture records"]
fn prove_fixture_receipts() {
    let public = fs::read(env::var_os("BOTHO_TICKET_PUBLIC").unwrap()).unwrap();
    let statements = statements(&public);
    let secrets = fs::read(env::var_os("BOTHO_TICKET_OPENINGS").unwrap()).unwrap();
    let mut witnesses = secrets.as_slice();
    let g = bases();
    let bp = BulletproofGens::new(64, 1);
    let mut proofs = Vec::new();
    for s in statements {
        let amount = u64::from_le_bytes(take(&mut witnesses));
        let blind =
            Option::<Scalar>::from(Scalar::from_canonical_bytes(take(&mut witnesses))).unwrap();
        let start = Instant::now();
        let proof = s.prove(amount, blind, &g, &bp).unwrap().to_bytes();
        println!(
            "floor_prove_us {} {}",
            proof.len(),
            start.elapsed().as_micros()
        );
        proofs.extend(u32::try_from(proof.len()).unwrap().to_le_bytes());
        proofs.extend(proof);
    }
    assert!(witnesses.is_empty());
    fs::write(env::var_os("BOTHO_TICKET_PROOFS").unwrap(), proofs).unwrap();
}

#[test]
#[ignore = "requires public receipt bytes and detached proofs"]
fn verify_fixture_receipts() {
    let public = fs::read(env::var_os("BOTHO_TICKET_PUBLIC").unwrap()).unwrap();
    let proofs = fs::read(env::var_os("BOTHO_TICKET_PROOFS").unwrap()).unwrap();
    verify_receipts(&public, &proofs);
}

#[test]
fn verify_certified_fixture_receipts() {
    verify_receipts(
        include_bytes!("fixtures/ticket-floor/public-receipts.bin"),
        include_bytes!("fixtures/ticket-floor/receipt-proofs.bin"),
    );
}

fn verify_receipts(public: &[u8], mut proofs: &[u8]) {
    let statements = statements(public);
    assert_eq!(statements.len(), 28);
    let g = bases();
    let bp = BulletproofGens::new(64, 1);
    for s in statements {
        let size = u32::from_le_bytes(take(&mut proofs)) as usize;
        let (encoded, rest) = proofs.split_at_checked(size).unwrap();
        let start = Instant::now();
        let proof = RangeProof::from_bytes(encoded).unwrap();
        assert!(s.verifies(&proof, &g, &bp));
        println!("floor_verify_us {size} {}", start.elapsed().as_micros());
        proofs = rest;
    }
    assert!(proofs.is_empty());
}
