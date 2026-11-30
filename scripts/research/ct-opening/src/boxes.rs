use super::{point, Context, Error, Opening, Output, Tag};
use bth_account_keys::{PublicAddress, ViewAccountKey};
use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
use bth_crypto_pq::{MlKem768Ciphertext, MlKem768KeyPair, MlKem768PublicKey, MlKem768SharedSecret};
use bth_crypto_ring_signature::{
    generators,
    onetime_keys::{
        create_shared_secret, create_tx_out_public_key, create_tx_out_target_key_hybrid,
        recover_public_subaddress_spend_key_hybrid,
    },
    Commitment, Scalar,
};
use bth_util_from_random::{FromRandom, OsRng};
use chacha20poly1305::{aead::AeadInPlace, ChaCha20Poly1305, KeyInit};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

enum Field {
    Amount,
    Memo,
}
impl Field {
    fn cipher(&self, extract: &Hkdf<Sha256>, out: &Output) -> (ChaCha20Poly1305, [u8; 12]) {
        let (key_label, nonce_label): (&[u8], &[u8]) = match self {
            Self::Amount => (b"BOTHO_CT1_AMOUNT_KEY\0", b"BOTHO_CT1_AMOUNT_NONCE\0"),
            Self::Memo => (b"BOTHO_CT1_MEMO_KEY\0", b"BOTHO_CT1_MEMO_NONCE\0"),
        };
        let index = out.index.to_le_bytes();
        let mut key = Zeroizing::new([0u8; 32]);
        extract
            .expand_multi_info(
                &[key_label, &out.ephemeral, &out.target, &index],
                key.as_mut(),
            )
            .expect("32 bytes fit in HKDF-SHA256 output");
        let hash = Sha256::new()
            .chain_update(nonce_label)
            .chain_update(out.ephemeral)
            .chain_update(out.target)
            .chain_update(index)
            .finalize();
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&hash[..12]);
        (ChaCha20Poly1305::new((&*key).into()), nonce)
    }

    fn encrypt<const N: usize>(
        &self,
        secret: &Hkdf<Sha256>,
        out: &Output,
        ad: &[u8],
        plain: &[u8],
    ) -> Result<[u8; N], Error> {
        let (cipher, nonce) = self.cipher(secret, out);
        let mut buf = Zeroizing::new([0u8; N]);
        let (body, tag) = buf.split_at_mut(plain.len());
        body.copy_from_slice(plain);
        tag.copy_from_slice(
            &cipher
                .encrypt_in_place_detached((&nonce).into(), ad, body)
                .map_err(|_| Error::InvalidOpening)?,
        );
        Ok(*buf)
    }

    fn decrypt<const N: usize>(
        &self,
        secret: &Hkdf<Sha256>,
        out: &Output,
        ad: &[u8],
        boxed: &[u8],
    ) -> Result<Zeroizing<[u8; N]>, Error> {
        let (cipher, nonce) = self.cipher(secret, out);
        let (body, tag) = boxed.split_at(N);
        let mut plain = Zeroizing::new([0u8; N]);
        plain.copy_from_slice(body);
        cipher
            .decrypt_in_place_detached((&nonce).into(), ad, plain.as_mut(), tag.into())
            .map_err(|_| Error::InvalidOpening)?;
        Ok(plain)
    }
}

// Candidate fixed-width IKM. Both wallets supply the same r*C = a*R and K.
// Only HKDF expansions with explicit CT1 field domains leave this module.
fn extract(ctx: &Context<'_>, dh: &RistrettoPublic, kem: &MlKem768SharedSecret) -> Hkdf<Sha256> {
    let mut material = Zeroizing::new([0u8; 64]);
    material[..32].copy_from_slice(&dh.to_bytes());
    material[32..].copy_from_slice(kem.as_bytes());
    Hkdf::new(Some(&ctx.genesis), material.as_slice())
}

fn commitment(amount: u64, blind: [u8; 32]) -> Result<[u8; 32], Error> {
    let scalar =
        Option::<Scalar>::from(Scalar::from_canonical_bytes(blind)).ok_or(Error::InvalidOpening)?;
    Ok(Commitment::new(amount, scalar, &generators(0))
        .point
        .compress()
        .to_bytes())
}

fn memo_ad(core: &[u8], out: &Output) -> Vec<u8> {
    [b"BOTHO_CT1_MEMO_AD\0".as_slice(), core, &out.amount_box].concat()
}

/// Seal and self-check an ordinary output. The returned witness is needed by a
/// transaction prover.
pub fn seal(
    ctx: &Context<'_>,
    recipient: &PublicAddress,
    amount: u64,
    memo: Option<[u8; 66]>,
    tags: &[Tag],
) -> Result<(Output, Opening), Error> {
    if tags.len() > 32 || ctx.index >= 16 {
        return Err(Error::InvalidRecord);
    }
    point(&recipient.view_public_key().to_bytes(), false)?;
    point(&recipient.spend_public_key().to_bytes(), false)?;
    let key = MlKem768PublicKey::from_bytes(recipient.kem_public_key())
        .map_err(|_| Error::InvalidRecord)?;
    // ML-KEM-768's three modulus-q polynomials use two 12-bit coefficients per
    // three bytes. Its final 32 bytes hold the unconstrained public matrix
    // seed.
    for group in key.as_bytes()[..1152].chunks_exact(3) {
        let lo = u16::from(group[0]) | (u16::from(group[1] & 15) << 8);
        let hi = u16::from(group[1] >> 4) | (u16::from(group[2]) << 4);
        if lo >= 3329 || hi >= 3329 {
            return Err(Error::InvalidRecord);
        }
    }
    let (ct, k) = key.encapsulate();
    let ephemeral = RistrettoPrivate::from_random(&mut OsRng);
    let witness = Opening {
        amount,
        blinding: RistrettoPrivate::from_random(&mut OsRng).to_bytes(),
        memo,
    };
    let output = seal_with_parts(ctx, recipient, &ephemeral, &ct, &k, &witness, tags)?;
    Ok((output, witness))
}

fn seal_with_parts(
    ctx: &Context<'_>,
    recipient: &PublicAddress,
    r: &RistrettoPrivate,
    ct: &MlKem768Ciphertext,
    kem: &MlKem768SharedSecret,
    witness: &Opening,
    tags: &[Tag],
) -> Result<Output, Error> {
    let mut out = Output {
        target: create_tx_out_target_key_hybrid(r, recipient, kem.as_bytes(), ctx.index).to_bytes(),
        ephemeral: create_tx_out_public_key(r, recipient.spend_public_key()).to_bytes(),
        commitment: commitment(witness.amount, witness.blinding)?,
        kem: *ct.as_bytes(),
        amount_box: [0; 72],
        memo_box: witness.memo.map(|_| [0; 82]),
        tags: tags.to_vec(),
        index: ctx.index,
    };
    out.validate(ctx)?;
    let secret = extract(
        ctx,
        &create_shared_secret(recipient.view_public_key(), r),
        kem,
    );
    let core = out.associated_data(ctx);
    let mut plain = Zeroizing::new([0u8; 56]);
    plain[8..16].copy_from_slice(&witness.amount.to_le_bytes());
    plain[16..48].copy_from_slice(&witness.blinding);
    plain[48..52].copy_from_slice(&ctx.index.to_le_bytes());
    plain[52..56].copy_from_slice(&1u32.to_le_bytes());
    out.amount_box = Field::Amount.encrypt(&secret, &out, &core, plain.as_slice())?;
    if let Some(memo) = &witness.memo {
        out.memo_box = Some(Field::Memo.encrypt(&secret, &out, &memo_ad(&core, &out), memo)?);
    }
    if open_boxes(ctx, &out, &secret)? != *witness {
        return Err(Error::InvalidOpening);
    }
    Ok(out)
}

fn open_boxes(ctx: &Context<'_>, out: &Output, secret: &Hkdf<Sha256>) -> Result<Opening, Error> {
    let ad = out.associated_data(ctx);
    let data = Field::Amount.decrypt::<56>(secret, out, &ad, &out.amount_box)?;
    if data[..8] != [0; 8]
        || data[48..52] != ctx.index.to_le_bytes()
        || data[52..] != 1u32.to_le_bytes()
    {
        return Err(Error::InvalidOpening);
    }
    let amount = u64::from_le_bytes(data[8..16].try_into().expect("fixed amount field"));
    let blinding = data[16..48].try_into().expect("fixed blinding field");
    if commitment(amount, blinding)? != out.commitment {
        return Err(Error::InvalidOpening);
    }
    let memo = out
        .memo_box
        .as_ref()
        .map(|boxed| {
            Field::Memo
                .decrypt::<66>(secret, out, &memo_ad(&ad, out), boxed)
                .map(|m| *m)
        })
        .transpose()?;
    Ok(Opening {
        amount,
        blinding,
        memo,
    })
}

/// Recover only for the expected subaddress, using its public spend key and the
/// account view key.
pub fn open(
    ctx: &Context<'_>,
    out: &Output,
    view: &RistrettoPrivate,
    spend: &RistrettoPublic,
    kem: &MlKem768KeyPair,
) -> Result<Opening, Error> {
    open_owned(ctx, out, view, spend, kem).map(|(opening, _, _)| opening)
}

/// Authenticate an ordinary output and recover its one-time signing key.
pub fn recover_spend(
    ctx: &Context<'_>,
    out: &Output,
    view: &RistrettoPrivate,
    subaddress_spend: &RistrettoPrivate,
    kem: &MlKem768KeyPair,
) -> Result<(Opening, RistrettoPrivate), Error> {
    let (opening, k, ephemeral) = open_owned(
        ctx,
        out,
        view,
        &RistrettoPublic::from(subaddress_spend),
        kem,
    )?;
    let key = bth_crypto_ring_signature::onetime_keys::recover_onetime_private_key_hybrid(
        &ephemeral,
        view,
        subaddress_spend,
        k.as_bytes(),
        ctx.index,
    );
    if RistrettoPublic::from(&key).to_bytes() != out.target {
        return Err(Error::InvalidOpening);
    }
    Ok((opening, key))
}

fn open_owned(
    ctx: &Context<'_>,
    out: &Output,
    view: &RistrettoPrivate,
    spend: &RistrettoPublic,
    kem: &MlKem768KeyPair,
) -> Result<(Opening, MlKem768SharedSecret, RistrettoPublic), Error> {
    point(&spend.to_bytes(), false)?;
    let keys = ReceiverKeys::derive(ctx, out, view, kem)?;
    if keys.destination != *spend {
        return Err(Error::InvalidOpening);
    }
    let opening = keys.open(ctx, out, view)?;
    Ok((opening, keys.shared, keys.ephemeral))
}

struct ReceiverKeys {
    destination: RistrettoPublic,
    ephemeral: RistrettoPublic,
    shared: MlKem768SharedSecret,
}

impl ReceiverKeys {
    fn derive(
        ctx: &Context<'_>,
        out: &Output,
        view: &RistrettoPrivate,
        kem: &MlKem768KeyPair,
    ) -> Result<Self, Error> {
        out.validate(ctx)?;
        let target = point(&out.target, false)?;
        let ephemeral = point(&out.ephemeral, false)?;
        let ciphertext =
            MlKem768Ciphertext::from_bytes(&out.kem).map_err(|_| Error::InvalidRecord)?;
        let shared = kem
            .decapsulate(&ciphertext)
            .map_err(|_| Error::InvalidOpening)?;
        let destination = recover_public_subaddress_spend_key_hybrid(
            view,
            &target,
            &ephemeral,
            shared.as_bytes(),
            ctx.index,
        );
        Ok(Self {
            destination,
            ephemeral,
            shared,
        })
    }

    fn open(
        &self,
        ctx: &Context<'_>,
        out: &Output,
        view: &RistrettoPrivate,
    ) -> Result<Opening, Error> {
        let dh = create_shared_secret(&self.ephemeral, view);
        if dh.to_bytes() == [0; 32] {
            return Err(Error::InvalidOpening);
        }
        open_boxes(ctx, out, &extract(ctx, &dh, &self.shared))
    }
}

/// Read ordinary CT1 records using the account view key and its ML-KEM keypair.
/// The wallet chooses its tracked subaddresses before scanning any outputs.
pub struct ViewScanner<'a> {
    view: &'a RistrettoPrivate,
    kem: &'a MlKem768KeyPair,
    destinations: BTreeMap<[u8; 32], u64>,
}

impl<'a> ViewScanner<'a> {
    pub fn new(account: &'a ViewAccountKey, kem: &'a MlKem768KeyPair, indices: &[u64]) -> Self {
        let destinations = indices
            .iter()
            .map(|&index| (account.subaddress_spend_public(index).to_bytes(), index))
            .collect();
        Self {
            view: account.view_private_key(),
            kem,
            destinations,
        }
    }

    /// Returns the wallet's subaddress index and authenticated opening on a
    /// match. The caller supplies the parent registry and independently
    /// checks body membership.
    pub fn scan(&self, ctx: &Context<'_>, out: &Output) -> Result<Option<(u64, Opening)>, Error> {
        let keys = ReceiverKeys::derive(ctx, out, self.view, self.kem)?;
        let Some(index) = self.destinations.get(&keys.destination.to_bytes()) else {
            return Ok(None);
        };
        let opening = keys.open(ctx, out, self.view)?;
        Ok(Some((*index, opening)))
    }
}

#[cfg(test)]
mod tests;
