use bth_account_keys::PublicAddress;
use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
use bth_crypto_pq::MlKem768KeyPair;
use bth_crypto_ring_signature::{generators, Scalar};
use bth_ct_opening_reference::{open, seal, Opening, Output, Tag};

mod context;
pub use context::{ctx, GENESIS};
pub const PLAIN: &[u8] = include_bytes!("../vectors/plain.bin");
pub const ORDER: &[u8] = include_bytes!("../vectors/order.bin");
pub const ZERO: &[u8] = include_bytes!("../vectors/zero.bin");

pub fn keys() -> (RistrettoPrivate, PublicAddress, MlKem768KeyPair) {
    let view = RistrettoPrivate::from(Scalar::from(3u64));
    let spend = RistrettoPrivate::from(Scalar::from(5u64));
    let subview = RistrettoPrivate::from(Scalar::from(15u64));
    let kem = MlKem768KeyPair::from_seed(&[0x42; 32]);
    let address = PublicAddress::new(
        &RistrettoPublic::from(&spend),
        &RistrettoPublic::from(&subview),
    )
    .with_pq_keys(kem.public_key().as_bytes().to_vec(), Vec::new());
    (view, address, kem)
}
pub fn order_memo() -> [u8; 66] {
    let mut m = [0; 66];
    m[0] = 2;
    for (i, byte) in m[2..].iter_mut().enumerate() {
        *byte = (i * 71 + 247) as u8;
    }
    m
}
pub fn tags() -> Vec<Tag> {
    (0..32u64)
        .map(|i| {
            let mut origin = [0; 41];
            origin[1..33].copy_from_slice(&GENESIS);
            origin[33..].copy_from_slice(&i.to_le_bytes());
            Tag {
                origin,
                weight: 30_000,
            }
        })
        .collect()
}
pub fn recover(raw: &[u8], index: u32) -> Opening {
    let (view, addr, kem) = keys();
    let ctx = ctx(index);
    let out = Output::decode(raw, &ctx).unwrap();
    assert_eq!(out.encode(), raw);
    open(&ctx, &out, &view, addr.spend_public_key(), &kem).unwrap()
}
pub fn check_fixed() {
    reject_truncation_trailing_bytes_and_invalid_record_fields();
    binds_wallet_chain_and_encrypted_fields();
    assert_eq!(
        generators(0).B.compress().to_bytes(),
        [
            0x80, 0x60, 0x24, 0xd8, 0xf4, 0x1f, 0x25, 0xe2, 0x80, 0xa0, 0xca, 0x45, 0xfa, 0x2f,
            0xa2, 0x8c, 0x05, 0x29, 0xf7, 0xb0, 0xcb, 0xaf, 0x18, 0x2d, 0xc1, 0x95, 0xfa, 0x23,
            0xcc, 0x58, 0xc8, 0x2b
        ]
    );
    for (wire, index, amount, blind, memo) in [
        (PLAIN, 0, 9_007_199_254_740_993, 19, None),
        (ORDER, 15, u64::MAX, 23, Some(order_memo())),
        (ZERO, 2, 0, 0, None),
    ] {
        let found = recover(wire, index);
        assert_eq!(found.amount, amount);
        assert!(found.blinding == Scalar::from(blind as u64).to_bytes());
        assert!(found.memo == memo);
    }
}
pub fn check_fresh(wire: &[u8]) {
    let opening = recover(wire, 15);
    assert_eq!(opening.amount, u64::MAX);
    assert!(opening.memo == Some(order_memo()));
    assert_eq!(
        opening.destination_memo().unwrap().as_slice(),
        &order_memo()[2..]
    );
}
pub fn emit() -> Vec<u8> {
    let (view, addr, kem) = keys();
    let ctx = ctx(15);
    let (out, witness) = seal(&ctx, &addr, u64::MAX, Some(order_memo()), &tags()).unwrap();
    assert!(open(&ctx, &out, &view, addr.spend_public_key(), &kem).unwrap() == witness);
    out.encode()
}

pub fn reject_truncation_trailing_bytes_and_invalid_record_fields() {
    let ctx = ctx(15);
    for n in 0..ORDER.len() {
        assert!(Output::decode(&ORDER[..n], &ctx).is_err());
    }
    let mut extended = ORDER.to_vec();
    extended.push(0);
    assert!(Output::decode(&extended, &ctx).is_err());
    let mut bad = ORDER.to_vec();
    for (pos, value) in [
        (1256, 1),
        (1256, 3),
        (1339, 33),
        (1340, 2),
        (2780, 6),
        (2781, 1),
        (2782, 2),
        (2783, 16),
    ] {
        bad[pos] = value;
        assert!(
            Output::decode(&bad, &ctx).is_err(),
            "unexpectedly accepted byte {pos}"
        );
        bad[pos] = ORDER[pos];
    }
    for range in [0..32, 32..64, 64..96] {
        bad[range.clone()].fill(255);
        assert!(Output::decode(&bad, &ctx).is_err());
        bad.copy_from_slice(ORDER);
        if range.start < 64 {
            bad[range].fill(0);
            assert!(Output::decode(&bad, &ctx).is_err());
            bad.copy_from_slice(ORDER);
        }
    }
    // Adjacent encoded origins must increase. Both zero and out-of-range weights
    // fail.
    bad.copy_within(1340..1381, 1385);
    assert!(Output::decode(&bad, &ctx).is_err());
    for weight in [0, 1_000_001, u32::MAX, 100_000] {
        bad.copy_from_slice(ORDER);
        bad[1381..1385].copy_from_slice(&weight.to_le_bytes());
        assert!(Output::decode(&bad, &ctx).is_err());
    }
}
pub fn binds_wallet_chain_and_encrypted_fields() {
    use self::ctx as ctx_at;
    let (view, addr, kem) = keys();
    let ctx = ctx(15);
    let out = Output::decode(ORDER, &ctx).unwrap();
    let wrong = RistrettoPrivate::from(Scalar::from(97u64));
    assert!(open(&ctx, &out, &wrong, addr.spend_public_key(), &kem).is_err());
    assert!(open(&ctx, &out, &view, &RistrettoPublic::from(&wrong), &kem).is_err());
    assert!(open(
        &ctx,
        &out,
        &view,
        addr.spend_public_key(),
        &MlKem768KeyPair::from_seed(&[3; 32])
    )
    .is_err());
    let mut other = ctx_at(15);
    other.network += 1;
    assert!(open(&other, &out, &view, addr.spend_public_key(), &kem).is_err());
    other = ctx_at(15);
    other.genesis[1] ^= 1;
    let plain = Output::decode(PLAIN, &ctx_at(0)).unwrap();
    other.index = 0;
    assert!(open(&other, &plain, &view, addr.spend_public_key(), &kem).is_err());
    assert!(Output::decode(ORDER, &ctx_at(14)).is_err());
    for pos in [96, 1183, 1184, 1201, 1255, 1257, 1338, 1381] {
        let mut bytes = ORDER.to_vec();
        bytes[pos] ^= 1;
        let changed = Output::decode(&bytes, &ctx).unwrap();
        assert!(
            open(&ctx, &changed, &view, addr.spend_public_key(), &kem).is_err(),
            "byte {pos}"
        );
    }
    let mut removed = ORDER.to_vec();
    removed[1256] = 0;
    removed.drain(1257..1339);
    assert!(open(
        &ctx,
        &Output::decode(&removed, &ctx).unwrap(),
        &view,
        addr.spend_public_key(),
        &kem
    )
    .is_err());
}
