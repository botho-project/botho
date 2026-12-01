mod support;
use bth_ct_opening_reference::{open, seal, Output, Tag};
use support::*;

#[test]
fn stream_cursor_and_subaddress_key_recovery() {
    use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
    use bth_crypto_ring_signature::Scalar;
    use bth_ct_opening_reference::recover_spend;

    let joined = [PLAIN, ORDER].concat();
    let mut cursor = joined.as_slice();
    let plain = Output::read(&mut cursor, &ctx(0)).unwrap();
    assert_eq!(cursor, ORDER);
    assert!(Output::read(&mut cursor, &ctx(0)).is_err());
    assert_eq!(cursor, ORDER);
    Output::read(&mut cursor, &ctx(15)).unwrap();
    assert!(cursor.is_empty());
    let (view, _, kem) = keys();
    let spend = RistrettoPrivate::from(Scalar::from(5u64));
    let (opening, signing) = recover_spend(&ctx(0), &plain, &view, &spend, &kem).unwrap();
    assert_eq!(opening.amount, 9_007_199_254_740_993);
    assert_eq!(RistrettoPublic::from(&signing).to_bytes(), PLAIN[..32]);
    let wrong = RistrettoPrivate::from(Scalar::from(6u64));
    assert!(recover_spend(&ctx(0), &plain, &view, &wrong, &kem).is_err());
}

#[test]
fn independently_encoded_records_and_new_sends() {
    check_fixed();
    let first = emit();
    let second = emit();
    assert_ne!(first, second);
    check_fresh(&first);
    check_fresh(&second);
}
#[test]
fn parent_bridge_registry_and_per_output_tag_limits() {
    let (view, addr, kem) = keys();
    let mut origin = [0; 41];
    origin[0] = 1;
    origin[1..33].copy_from_slice(&[91; 32]);
    let entry = Tag {
        origin,
        weight: 1_000_000,
    };
    let mut c = ctx(1);
    assert!(seal(&c, &addr, 92, None, &[entry]).is_err());
    c.bridge_domains = &[[91; 32]];
    let (out, witness) = seal(&c, &addr, 92, None, &[entry]).unwrap();
    assert!(open(&c, &out, &view, addr.spend_public_key(), &kem).unwrap() == witness);
    assert!(Output::decode(&out.encode(), &ctx(1)).is_err());
    assert!(seal(&c, &addr, 0, None, &[entry; 33]).is_err());
}

#[cfg(not(any(target_arch = "wasm32", target_os = "ios", target_os = "android")))]
#[test]
fn bridge_order_uuid_round_trips_only_in_a_destination_memo() {
    use bth_bridge_core::{BridgeOrder, Chain};

    let (view, recipient, kem) = keys();
    let mut order = BridgeOrder::new_mint(
        Chain::Ethereum,
        1_000_000,
        0,
        "test-deposit".into(),
        "test-receiver".into(),
    );
    let expected = order.generate_memo();
    let mut memo = [0; 66];
    memo[..2].copy_from_slice(&[2, 0]);
    memo[2..].copy_from_slice(&expected);
    let mut unknown = memo;
    unknown[0] = 0x83;
    for candidate in [Some(memo), Some(unknown), None] {
        let context = ctx(0);
        let (out, _) = seal(&context, &recipient, order.amount, candidate, &[]).unwrap();
        let opening = open(&context, &out, &view, recipient.spend_public_key(), &kem).unwrap();
        let recovered = opening.destination_memo();
        if candidate == Some(memo) {
            assert_eq!(recovered, Some(&expected));
            assert_eq!(
                recovered.and_then(BridgeOrder::order_id_from_memo),
                Some(order.id)
            );
        } else {
            assert!(recovered.is_none());
        }
    }
}
