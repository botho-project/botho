use super::*;
use bth_crypto_ring_signature::{CurveScalar, KeyImage};
pub(super) const MAX_TX: usize = 102400;
const PROOF_CAP: usize = 32768;

#[derive(Clone)]
pub(super) struct Input {
    pub refs: Vec<Outpoint>,
    pub image: [u8; 32],
    pub pseudo: [u8; 32],
}
pub(super) struct Body {
    pub fee: u64,
    pub inputs: Vec<Input>,
    pub outputs: Vec<Output>,
}
pub(super) fn coinbase_policy() -> [u8; 32] {
    hash(&[b"Botho CT1 protocol 10 coinbase boundary v1: zero blind; split-rate-10; radix bits=2; base=250000000000; output weight=950000"])
}
pub(super) fn settlement_policy() -> [u8; 32] {
    hash(&[b"Botho CT1 settled domestic ring v1: split-rate-10; radix bits=2; base=250000000000; output weight=950000"])
}
pub(super) fn policy<O: RingOutput>(parent: &Parent<O>) -> [u8; 32] {
    if O::SETTLED {
        return settlement_policy();
    }
    if O::PUBLIC_COINBASE {
        return coinbase_policy();
    }
    if parent.terms.funding_root.is_some() {
        return hash(&[b"Botho detached CT1 domestic epoch v1: split-rate-10; radix bits=2; base=250000000000; output weight=950000"]);
    }
    // Dedicated research policy. The split-rate circuit has no deployed CT1 policy
    // identifier.
    hash(&[b"Botho research wallet transfer v3: split-rate-10 exit ratios; radix bits=2; base=250000000000; issuance=11000; domestic output weight=950000"])
}
fn prefix(parent: &Parent<impl RingOutput>) -> Vec<u8> {
    prefix_fields(
        parent.terms.network,
        parent.terms.genesis,
        policy(parent),
        parent.id,
        parent.height,
    )
}
fn prefix_fields(
    network: u32,
    genesis: [u8; 32],
    policy: [u8; 32],
    tip: [u8; 32],
    inclusion: u64,
) -> Vec<u8> {
    let mut b = b"BCT1".to_vec();
    b.extend(network.to_le_bytes());
    b.extend(genesis);
    b.extend(policy);
    b.extend(tip);
    b.extend(inclusion.to_le_bytes());
    b.extend(inclusion.to_le_bytes());
    b.extend(0u64.to_le_bytes());
    b
}
impl Body {
    pub fn encode(&self, p: &Parent<impl RingOutput>) -> Vec<u8> {
        let mut b = prefix(p);
        b.extend(self.fee.to_le_bytes());
        b.push(self.inputs.len() as u8);
        b.push(self.outputs.len() as u8);
        for i in &self.inputs {
            for (txid, index) in &i.refs {
                b.extend(txid);
                b.extend(index.to_le_bytes());
            }
            b.extend(i.image);
            b.extend(i.pseudo);
        }
        for o in &self.outputs {
            b.extend(o.encode());
        }
        b
    }
}
fn read<'a>(p: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
    let (v, rest) = p.split_at_checked(n).ok_or("truncated transaction")?;
    *p = rest;
    Ok(v)
}
fn word<const N: usize>(raw: &mut &[u8]) -> Result<[u8; N], String> {
    Ok(read(raw, N)?.try_into().expect("exact field width"))
}
fn len16(raw: &mut &[u8]) -> Result<usize, String> {
    Ok(u16::from_le_bytes(word(raw)?) as usize)
}
fn scalar_word(raw: &mut &[u8]) -> Result<CurveScalar, String> {
    let s = curve25519_dalek::Scalar::from_canonical_bytes(word(raw)?);
    Option::<curve25519_dalek::Scalar>::from(s)
        .map(Into::into)
        .ok_or_else(|| "signature scalar".into())
}
fn image(raw: &mut &[u8]) -> Result<KeyImage, String> {
    let v = word(raw)?;
    if RistrettoPublic::try_from(&v).is_err() {
        return Err("invalid signature image".into());
    }
    KeyImage::try_from(v).map_err(|_| "invalid image".into())
}
#[cfg(any(test, feature = "wallet-prover"))]
pub(super) fn pack(
    body: &Body,
    p: &Parent<impl RingOutput>,
    charges: &[[u8; 32]],
    e: &Envelope,
) -> Vec<u8> {
    let mut b = body.encode(p);
    let mut section = vec![charges.len() as u8];
    for c in charges {
        section.extend(c);
    }
    section.extend(&e.arithmetic_proof);
    assert!(section.len() <= PROOF_CAP);
    b.extend((section.len() as u32).to_le_bytes());
    b.extend(section);
    for sig in &e.signatures {
        assert_eq!(sig.responses.len(), RING_SIZE);
        b.extend((32u16 * (3 + RING_SIZE as u16)).to_le_bytes());
        b.extend(sig.c_zero.as_bytes());
        b.extend(sig.key_image.as_bytes());
        b.extend(sig.commitment_key_image.as_bytes());
        for s in &sig.responses {
            b.extend(s.as_bytes());
        }
    }
    assert!(b.len() <= MAX_TX);
    b
}
fn read_inputs(rest: &mut &[u8], ni: u8) -> Result<Vec<Input>, String> {
    let mut inputs = Vec::new();
    let mut images = BTreeSet::new();
    for _ in 0..ni {
        let mut refs = Vec::new();
        for _ in 0..RING_SIZE {
            refs.push((word(rest)?, u32::from_le_bytes(word(rest)?)));
        }
        let ki = *image(rest)?.as_bytes();
        if ki == [0; 32] || !images.insert(ki) {
            return Err("identity or repeated input image".into());
        }
        inputs.push(Input {
            refs,
            image: ki,
            pseudo: word(rest)?,
        });
    }
    Ok(inputs)
}

/// Read only bounded candidate references before consulting the accepted
/// ledger. Full proof verification checks the entire prefix, body and
/// signatures.
pub(super) fn input_references(
    raw: &[u8],
    network: u32,
    genesis: [u8; 32],
    tip: [u8; 32],
    parent_height: u64,
    policy: [u8; 32],
) -> Result<Vec<Outpoint>, String> {
    let inputs = public_inputs(raw, network, genesis, tip, parent_height, policy)?;
    let mut unique = BTreeSet::new();
    for input in inputs {
        if input.refs.windows(2).any(|w| w[0] >= w[1]) {
            return Err("ring outpoints must be distinct and ordered".into());
        }
        unique.extend(input.refs);
    }
    Ok(unique.into_iter().collect())
}
pub(super) fn public_inputs(
    raw: &[u8],
    network: u32,
    genesis: [u8; 32],
    tip: [u8; 32],
    parent_height: u64,
    policy: [u8; 32],
) -> Result<Vec<Input>, String> {
    if raw.len() > MAX_TX {
        return Err("transaction size".into());
    }
    let mut rest = raw.strip_prefix(b"BCT1").ok_or("transaction format")?;
    read(&mut rest, 4 + 32)?; // network and genesis
    if word::<32>(&mut rest)? != policy {
        return Err(if policy == coinbase_policy() {
            "expected coinbase funding policy"
        } else {
            "expected settled funding policy"
        }
        .into());
    }
    let height = parent_height
        .checked_add(1)
        .ok_or("inclusion height overflow")?;
    let expected = prefix_fields(network, genesis, policy, tip, height);
    let mut rest = raw
        .strip_prefix(expected.as_slice())
        .ok_or("network, parent, policy, height or expiry")?;
    read(&mut rest, 8)?; // fee
    let [ni, no] = word(&mut rest)?;
    if !(1..=16).contains(&ni) || !(1..=16).contains(&no) {
        return Err("input/output count".into());
    }
    read_inputs(&mut rest, ni)
}
pub(super) fn unpack(
    raw: &[u8],
    p: &Parent<impl RingOutput>,
) -> Result<(Body, Vec<[u8; 32]>, Envelope), String> {
    if raw.len() > MAX_TX {
        return Err("transaction size".into());
    }
    let mut rest = raw
        .strip_prefix(prefix(p).as_slice())
        .ok_or("network, parent, policy, height or expiry")?;
    let fee = u64::from_le_bytes(word(&mut rest)?);
    let [ni, no] = word(&mut rest)?;
    if !(1..=16).contains(&ni) || !(1..=16).contains(&no) {
        return Err("input/output count".into());
    }
    let inputs = read_inputs(&mut rest, ni)?;
    let mut outputs = Vec::new();
    let mut keys = BTreeSet::new();
    for i in 0..no {
        let out = Output::read(&mut rest, &p.terms.context(i.into()))
            .map_err(|_| "invalid encrypted output")?;
        if out.tags() != [p.terms.tag(950_000)]
            || !keys.insert(*out.ring_member().target_key.as_bytes())
        {
            return Err("output policy or duplicate key".into());
        }
        outputs.push(out);
    }
    let size = u32::from_le_bytes(word(&mut rest)?) as usize;
    if size > PROOF_CAP {
        return Err("proof section bound".into());
    }
    let mut section = read(&mut rest, size)?;
    if word::<1>(&mut section)? != [ni] {
        return Err("charge count".into());
    }
    let charges = (0..ni)
        .map(|_| word(&mut section))
        .collect::<Result<Vec<_>, _>>()?;
    if section.is_empty() {
        return Err("empty arithmetic proof".into());
    }
    let mut signatures = Vec::new();
    for input in &inputs {
        if len16(&mut rest)? != 32 * (3 + RING_SIZE) {
            return Err("signature length".into());
        }
        let c_zero = scalar_word(&mut rest)?;
        let key_image = image(&mut rest)?;
        if key_image.as_bytes() != &input.image {
            return Err("signature image differs from body".into());
        }
        let commitment_key_image = image(&mut rest)?;
        let responses = (0..RING_SIZE)
            .map(|_| scalar_word(&mut rest))
            .collect::<Result<Vec<_>, _>>()?;
        signatures.push(Clsag {
            c_zero,
            key_image,
            commitment_key_image,
            responses,
        });
    }
    if !rest.is_empty() {
        return Err("trailing transaction".into());
    }
    Ok((
        Body {
            fee,
            inputs,
            outputs,
        },
        charges,
        Envelope {
            arithmetic_proof: section.to_vec(),
            signatures,
        },
    ))
}
