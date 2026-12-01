use super::*;
use bth_crypto_ring_signature::Scalar;

#[test]
fn authenticated_plaintext_must_open_the_commitment_and_match_its_context() {
    let ctx = Context {
        network: 90,
        genesis: [0x35; 32],
        index: 0,
        bridge_domains: &[],
    };
    let mut output = Output::decode(include_bytes!("../../tests/vectors/plain.bin"), &ctx).unwrap();
    let view = RistrettoPrivate::from(Scalar::from(3u64));
    let kem = MlKem768KeyPair::from_seed(&[0x42; 32]);
    let ciphertext = MlKem768Ciphertext::from_bytes(&output.kem).unwrap();
    let dh = create_shared_secret(&point(&output.ephemeral, false).unwrap(), &view);
    let secret = extract(&ctx, &dh, &kem.decapsulate(&ciphertext).unwrap());
    let ad = output.associated_data(&ctx);
    let original = Field::Amount
        .decrypt::<56>(&secret, &output, &ad, &output.amount_box)
        .unwrap();
    // Each modified plaintext has a valid AEAD tag for this exact context.
    for (offset, value) in [(0, 1), (8, 0), (16, 0xff), (48, 1), (52, 2)] {
        let mut changed = original.clone();
        changed[offset] = value;
        if offset == 16 {
            changed[16..48].fill(0xff);
        }
        output.amount_box = Field::Amount
            .encrypt(&secret, &output, &ad, changed.as_slice())
            .unwrap();
        assert!(
            open_boxes(&ctx, &output, &secret).is_err(),
            "field at {offset}"
        );
    }
    // A matching amount/nonce pair under the memo domain cannot open as an amount.
    output.amount_box = Field::Memo
        .encrypt(&secret, &output, &ad, original.as_slice())
        .unwrap();
    assert!(open_boxes(&ctx, &output, &secret).is_err());
}

#[test]
fn order_memo_binds_its_amount_box_and_field_domains() {
    let ctx = Context {
        network: 90,
        genesis: [0x35; 32],
        index: 15,
        bridge_domains: &[],
    };
    let mut out = Output::decode(include_bytes!("../../tests/vectors/order.bin"), &ctx).unwrap();
    let view = RistrettoPrivate::from(Scalar::from(3u64));
    let kem = MlKem768KeyPair::from_seed(&[0x42; 32]);
    let dh = create_shared_secret(&point(&out.ephemeral, false).unwrap(), &view);
    let ss = kem
        .decapsulate(&MlKem768Ciphertext::from_bytes(&out.kem).unwrap())
        .unwrap();
    let secret = extract(&ctx, &dh, &ss);
    let core = out.associated_data(&ctx);
    let correct_ad = memo_ad(&core, &out);
    let plain = Field::Memo
        .decrypt::<66>(&secret, &out, &correct_ad, out.memo_box.as_ref().unwrap())
        .unwrap();
    let mut changed_ad = correct_ad.clone();
    *changed_ad.last_mut().unwrap() ^= 1;
    out.memo_box = Some(
        Field::Memo
            .encrypt(&secret, &out, &changed_ad, plain.as_slice())
            .unwrap(),
    );
    assert!(open_boxes(&ctx, &out, &secret).is_err());
    let (amount_cipher, amount_nonce) = Field::Amount.cipher(&secret, &out);
    let (memo_cipher, memo_nonce) = Field::Memo.cipher(&secret, &out);
    assert_ne!(amount_nonce, memo_nonce);
    for (cipher, nonce) in [(amount_cipher, memo_nonce), (memo_cipher, amount_nonce)] {
        let mut body = plain.clone();
        let tag = cipher
            .encrypt_in_place_detached((&nonce).into(), &correct_ad, body.as_mut())
            .unwrap();
        let mut boxed = [0u8; 82];
        boxed[..66].copy_from_slice(body.as_slice());
        boxed[66..].copy_from_slice(&tag);
        out.memo_box = Some(boxed);
        assert!(open_boxes(&ctx, &out, &secret).is_err());
    }
}
