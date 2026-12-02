use super::{point, Context, Error, Tag};
use bth_crypto_pq::ML_KEM_768_CIPHERTEXT_BYTES;

const MAX_TAGS: usize = 32;
const MAX_WEIGHT: u32 = 1_000_000;
const NORMAL_CONTEXT_BYTES: u16 = 5;

/// Only ordinary CT1 output records can be decoded by this type.
#[derive(Clone, PartialEq, Eq)]
pub struct Output {
    pub(crate) target: [u8; 32],
    pub(crate) ephemeral: [u8; 32],
    pub(crate) commitment: [u8; 32],
    pub(crate) kem: [u8; ML_KEM_768_CIPHERTEXT_BYTES],
    pub(crate) amount_box: [u8; 72],
    pub(crate) memo_box: Option<[u8; 82]>,
    pub(crate) tags: Vec<Tag>,
    pub(crate) index: u32,
}

fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], Error> {
    let (head, tail) = input.split_at_checked(N).ok_or(Error::InvalidRecord)?;
    *input = tail;
    head.try_into().map_err(|_| Error::InvalidRecord)
}

impl Output {
    /// Public points used by a ring verifier, in ephemeral, target, commitment
    /// order.
    pub fn ring_member(&self) -> bth_crypto_ring_signature::ReducedTxOut {
        bth_crypto_ring_signature::ReducedTxOut {
            public_key: bth_crypto_keys::CompressedRistrettoPublic::try_from(&self.ephemeral[..])
                .expect("validated point"),
            target_key: bth_crypto_keys::CompressedRistrettoPublic::try_from(&self.target[..])
                .expect("validated point"),
            commitment: bth_crypto_ring_signature::CompressedCommitment::try_from(&self.commitment)
                .expect("validated commitment"),
        }
    }

    /// Public encapsulation used by the hybrid subaddress ownership check.
    pub fn kem_ciphertext(&self) -> &[u8; ML_KEM_768_CIPHERTEXT_BYTES] {
        &self.kem
    }

    /// The public origin weights in their canonical wire order.
    pub fn tags(&self) -> &[Tag] {
        &self.tags
    }

    pub(crate) fn validate(&self, ctx: &Context<'_>) -> Result<(), Error> {
        if self.index != ctx.index || self.index >= 16 || self.tags.len() > MAX_TAGS {
            return Err(Error::InvalidRecord);
        }
        point(&self.target, false)?;
        point(&self.ephemeral, false)?;
        point(&self.commitment, true)?;
        if self.tags.windows(2).any(|w| w[0].origin >= w[1].origin) {
            return Err(Error::InvalidRecord);
        }
        let mut remaining = MAX_WEIGHT;
        for tag in &self.tags {
            let domain = &tag.origin[1..33];
            let known = match tag.origin[0] {
                0 => domain == ctx.genesis,
                1 => ctx.bridge_domains.iter().any(|d| d == domain),
                _ => false,
            };
            if !known || tag.weight == 0 {
                return Err(Error::InvalidRecord);
            }
            remaining = remaining
                .checked_sub(tag.weight)
                .ok_or(Error::InvalidRecord)?;
        }
        Ok(())
    }

    /// Parse one complete record selected by the enclosing BCT1 version.
    pub fn decode(bytes: &[u8], ctx: &Context<'_>) -> Result<Self, Error> {
        let mut rest = bytes;
        let out = Self::read(&mut rest, ctx)?;
        if !rest.is_empty() {
            return Err(Error::InvalidRecord);
        }
        Ok(out)
    }

    /// Consume exactly one ordinary record in an enclosing body on success.
    pub fn read(bytes: &mut &[u8], ctx: &Context<'_>) -> Result<Self, Error> {
        let mut input = *bytes;
        let target = take(&mut input)?;
        let ephemeral = take(&mut input)?;
        let commitment = take(&mut input)?;
        let kem = take(&mut input)?;
        let amount_box = take(&mut input)?;
        let memo_box = match take(&mut input)? {
            [0] => None,
            [2] => Some(take(&mut input)?),
            _ => return Err(Error::InvalidRecord),
        };
        let [count] = take(&mut input)?;
        if usize::from(count) > MAX_TAGS {
            return Err(Error::InvalidRecord);
        }
        let mut tags = Vec::with_capacity(count.into());
        for _ in 0..count {
            tags.push(Tag {
                origin: take(&mut input)?,
                weight: u32::from_le_bytes(take(&mut input)?),
            });
        }
        if u16::from_le_bytes(take(&mut input)?) != NORMAL_CONTEXT_BYTES
            || take::<1>(&mut input)? != [0]
        {
            return Err(Error::InvalidRecord);
        }
        let index = u32::from_le_bytes(take(&mut input)?);
        let output = Self {
            target,
            ephemeral,
            commitment,
            kem,
            amount_box,
            memo_box,
            tags,
            index,
        };
        output.validate(ctx)?;
        *bytes = input;
        Ok(output)
    }

    /// Encode the complete ordinary output with the two encrypted fields in
    /// wire order.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_record(&mut out, true);
        out
    }

    pub(crate) fn associated_data(&self, ctx: &Context<'_>) -> Vec<u8> {
        let mut out = Vec::from(ctx.network.to_le_bytes());
        out.extend_from_slice(&ctx.genesis);
        out.extend_from_slice(&ctx.index.to_le_bytes());
        self.write_record(&mut out, false);
        out
    }

    fn write_record(&self, out: &mut Vec<u8>, include_boxes: bool) {
        out.extend_from_slice(&self.target);
        out.extend_from_slice(&self.ephemeral);
        out.extend_from_slice(&self.commitment);
        out.extend_from_slice(&self.kem);
        if include_boxes {
            out.extend_from_slice(&self.amount_box);
        }
        out.push(if self.memo_box.is_some() { 2 } else { 0 });
        if let (true, Some(ciphertext)) = (include_boxes, &self.memo_box) {
            out.extend_from_slice(ciphertext);
        }
        out.push(self.tags.len() as u8);
        for tag in &self.tags {
            out.extend_from_slice(&tag.origin);
            out.extend_from_slice(&tag.weight.to_le_bytes());
        }
        out.extend_from_slice(&NORMAL_CONTEXT_BYTES.to_le_bytes());
        out.push(0);
        out.extend_from_slice(&self.index.to_le_bytes());
    }
}
