//! Executable specification vectors for:
//! - Issue #2052: CT1 hidden-input holding-charge floor comparison, Protocol 9
//!   exact single-floor vs September staged arithmetic, Protocol 10 baseline,
//!   16-input equal-weight dust-stuffing counterexample, and chain-observer
//!   inference intervals under `D_total = sum_i d_i` + `Q_2`.
//! - Issue #2053: Frozen CT1 Opening Format Revision 1 byte-level test vector
//!   (ordinary output with 1 domestic tag and a mode-2 destination memo),
//!   Token-0 Pedersen generator check (`C = v * H + b * G`), companion corpus
//!   digests, and complete malformed/adversarial rejection matrix.
#![deny(warnings, clippy::all)]

use blake2::{Blake2b512, Digest as _};
use bth_account_keys::{AccountKey, PublicAddress, ViewAccountKey};
use bth_cluster_tax::{
    amount_matched_ring_floor_factor, capitalized_reset_charge, demurrage_charge,
    monetary::mainnet_policy_mirror, ring_centroid_implied_factor,
    spend_demurrage_charge_with_exit_rate, ClusterFactorCurve, RingFloorInput, BLOCKS_PER_YEAR_5S,
    SETTLEMENT_HORIZON_BLOCKS,
};
use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
use bth_crypto_pq::{MlKem768Ciphertext, MlKem768KeyPair};
use bth_crypto_ring_signature::{
    generators,
    onetime_keys::{
        create_shared_secret, create_tx_out_public_key, create_tx_out_target_key_hybrid,
        recover_onetime_private_key_hybrid, recover_public_subaddress_spend_key_hybrid,
    },
    Commitment, Scalar,
};
use bth_ct_opening_reference::{
    open, recover_spend, Context, Error as OpeningError, Opening, Output, Tag, ViewScanner,
};
use bth_transaction_clsag::lottery_v2::Context as LotteryV2Context;
use bth_transaction_types::Network;
use chacha20poly1305::{aead::AeadInPlace, ChaCha20Poly1305, KeyInit};
use hkdf::Hkdf;
use sha2::Sha256;

const BTH: u64 = 1_000_000_000_000;
const ISSUANCE_10M: u64 = 10_000_000 * BTH;
const BASE_UNIT: u128 = 250_000_000_000;

const ADR_0015_DOC: &str = include_str!("../../docs/decisions/0015-ct-era-ring-floor.md");
const CT_CONTRACT_DOC: &str = include_str!("../../docs/design/ct-transaction-contract.md");
const CT1_OPENING_SPEC_DOC: &str = include_str!("../../docs/design/ct1-encrypted-amount-format.md");

const PLAIN_BIN: &[u8] =
    include_bytes!("../../scripts/research/ct-opening/tests/vectors/plain.bin");
const ZERO_BIN: &[u8] = include_bytes!("../../scripts/research/ct-opening/tests/vectors/zero.bin");
const ORDER_BIN: &[u8] =
    include_bytes!("../../scripts/research/ct-opening/tests/vectors/order.bin");

/// Pinned 1,088-byte ML-KEM-768 ciphertext encapsulated to
/// `MlKem768KeyPair::from_seed(&[0x42; 32])` for the §4 worked test vector.
const PINNED_KEM_CT_HEX: &str = concat!(
    "05f4e5e11d999a69801e24e9caa912551fbb8178a8e085efec417f8ba48374c0",
    "f94371090931a95cc03fb4877ee3a4c39aeb1b08f877a88d9449581d587d65d1",
    "22cf7ec656189a3197878c3365c234aefd6c0930323257c4b2b527d68e0c4c40",
    "a4afd00ebfd2482dfc03e0eae82f7f74134e213b73e3bd4ea953c577358266a0",
    "c12d5e0e28534baed13d68ab56b818b9b10ff00278a35b3e6f8170892c5ff1f8",
    "3618c309f208b7da2c3b0df7f58a72c370eda85255b070426161771a644de86f",
    "056543d3c773df031776eb3786b4232dc669d73630f2efc01f83e657bdef186c",
    "75813a8ec6156caf239f7e1ede77cad722858174370754d8bfef0154ab96856e",
    "3e4eb8b7972b7017099da2f3f782ca6f096390cb729d5e42dd97b166d934f656",
    "6256d1fcdf4e9abd40f295e38a3e1e595ce3c7beba7b61b23f593a7ac0e351b7",
    "d1ab5a924488fde6e15fb23f803ab11298d0e8b8474bce0712a6e721461ca305",
    "c89deefbeb3052bf88688f7278c8c026249e7d5dccb7a89775b66dcda6e447eb",
    "f933522d0815cacd296e477d3d8aef79a86334688dd7f04567de0f3b4514cc32",
    "05ab243f00c623d403b408adacf9417b61946b29438774f03863a93f58802e5a",
    "17a0669971b64c1e4207e8da35426738f77414b931b19c3c33b5d4bcdb1dd164",
    "d12085aa1c241537211b82b5e23ad0eff043083e33606899fd06bacc5a19c5e1",
    "8f56050b9faa054336ea1e765a8287f861918f061f513fa3a39dcaf3c8ff71a4",
    "31c5e733caf953d6fab1bc4b04da5b1fbec62d5d043012ec458108524b69f9d7",
    "a3d5ee8e08c17165e32b2914b041b2e4bcd5a5ed108fc35aa81d9f3f0acfa6dc",
    "177b5c9a088820a2fac148581e4698bad93291793795f5fc6c458f9a70023675",
    "529769550749a81e27e6e48994b07e489e3cbc2acd37e38748bc95cb1414f233",
    "7cb9661a1026f8a01354f7079c8cbdc1403f5e7866839bd1f5be2ecf7abf772f",
    "9b0f7fa7c6bc3dce247790e0a9cdb13bc921faf90e37458ce0bafbfd1144a523",
    "b9ae51218af07d7d1c5f62b0b30038a377adb713fe75f1143773f7d8a57b7f7e",
    "3c78ab6a19c455ad9b385a194193768af02b18747c3079a289fb847cf7dbb2e6",
    "c30a5a97e9e9314e04e486d0c40a4bc129b9127a399503f841e8a84a0fe841de",
    "9fbc5d356d4f6a66127a81236636f6ceebd32955882858e32a56d5add1605a42",
    "99c25d987b7845abcd353c2876427e1c41a88f76efa5ebb0ec7b84947f266bf8",
    "e3eab6609f423806345e92a286ef7fdf7e76eb2fa4620ed308aa6b1301279286",
    "c1d3d39344673adcdd98ce873a1b96530a1fc877fc28ae876f6b80bfd1686627",
    "aea467c129ead80d2018edc6afd4c59d5a8c55fb3e886e69296a32e0f937b5a3",
    "c73390a5eec5e3830efeb986a2201c75e1145eef80898bc753c9567137f9ecd7",
    "9bcfed626cfcdd9770086a9b657217ede2580d1cb138d69cedc234a48da22d91",
    "81165995cd0c3a38927f4e85626bc7847c557158ab5cc1c515fcb6376b39bd6f",
);

fn staged_september_charge(v: u64, f: u64, t: u64, r: u32, y: u64) -> u64 {
    if r == 0 || t == 0 || y == 0 {
        return 0;
    }
    let p = f.clamp(1000, 6000) - 1000;
    let time = (u128::from(t) * 1_000_000) / u128::from(y);
    let annual = ((u128::from(v) * u128::from(r) * u128::from(p)) / 10_000) / 5_000;
    let raw = annual.saturating_mul(time) / 1_000_000;
    raw.min(u128::from(u64::MAX)) as u64
}

fn staged_september_reset(v: u64, f_in: u64, f_out: u64, r: u32, y: u64, h: u64) -> u64 {
    if f_out >= f_in {
        return 0;
    }
    staged_september_charge(v, f_in, h, r, y)
        .saturating_sub(staged_september_charge(v, f_out, h, r, y))
}

fn quantize_d1(d: u128, bits: u32) -> u128 {
    assert!((2..=4).contains(&bits));
    assert!(d <= 16 * u128::from(u64::MAX));
    if d == 0 {
        return 0;
    }
    let shift = (128 - d.leading_zeros()).saturating_sub(bits);
    let step = 1u128 << shift;
    d.div_ceil(step) * step
}

fn preimage_d1(q: u128, bits: u32) -> (u128, u128) {
    let upper = 16 * u128::from(u64::MAX);
    let first_above = |limit: u128| {
        let (mut lo, mut hi) = (0u128, upper + 1);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if quantize_d1(mid, bits) <= limit {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    let lo = if q == 0 { 0 } else { first_above(q - 1) };
    let hi = first_above(q) - 1;
    assert!(lo <= hi && hi <= upper && quantize_d1(lo, bits) == q);
    (lo, hi)
}

#[derive(Clone, Copy)]
struct MixedInput {
    amount: u64,
    wealth: u64,
    factor: u64,
}

fn weighted_factor(inputs: &[MixedInput], weight: impl Fn(u64) -> u64) -> u64 {
    let mut num = 0u128;
    let mut den = 0u128;
    for input in inputs {
        let w = u128::from(weight(input.amount));
        num += w * u128::from(input.factor);
        den += w;
    }
    u64::try_from(num / den).unwrap()
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn declared_split_factor(inputs: &[MixedInput], domestic: u64, background: u64) -> u64 {
    let sum_for = |factor| {
        inputs
            .iter()
            .filter(|i| i.factor == factor)
            .map(|i| i.amount)
            .sum::<u64>()
    };
    let d = sum_for(domestic);
    let b = sum_for(background);
    let g = gcd(d, b);
    let (d, b) = (u128::from(d / g), u128::from(b / g));
    u64::try_from((d * u128::from(domestic) + b * u128::from(background)) / (d + b)).unwrap()
}

#[test]
fn issue_2052_staged_vs_protocol9_exact_and_protocol10_dilution() {
    let curve = ClusterFactorCurve::default_params();
    let f_dom = curve.factor(u128::from(ISSUANCE_10M)).max(1500);
    let f_bg = 1000u64;
    assert_eq!(f_dom, 5745);

    // 1. Historical September staged rounding vs Protocol 9.0.0 exact single-floor
    //    (#1875).
    assert_eq!(
        staged_september_charge(49, 6000, SETTLEMENT_HORIZON_BLOCKS, 200, BLOCKS_PER_YEAR_5S),
        0
    );
    assert_eq!(
        demurrage_charge(49, 6000, SETTLEMENT_HORIZON_BLOCKS, 200, BLOCKS_PER_YEAR_5S),
        4
    );
    assert_eq!(
        staged_september_reset(
            51,
            6000,
            3500,
            200,
            BLOCKS_PER_YEAR_5S,
            SETTLEMENT_HORIZON_BLOCKS
        ),
        5
    );
    assert_eq!(
        capitalized_reset_charge(
            51,
            6000,
            3500,
            SETTLEMENT_HORIZON_BLOCKS,
            200,
            BLOCKS_PER_YEAR_5S
        ),
        3
    );
    assert_eq!(
        staged_september_charge(BTH, 6000, 1, 200, BLOCKS_PER_YEAR_5S),
        0
    );
    assert_eq!(
        demurrage_charge(BTH, 6000, 1, 200, BLOCKS_PER_YEAR_5S),
        3_170
    );

    // 2. Protocol 10 split-rate monetary schedule (#1685).
    let policy = mainnet_policy_mirror();
    assert_eq!(policy.demurrage_rate_bps(100), 0);
    assert_eq!(policy.exit_pricing_rate_bps(100), 200);
    assert_eq!(policy.demurrage_rate_bps(6_307_200), 200);
    assert_eq!(policy.exit_pricing_rate_bps(6_307_200), 200);

    // 3. Protocol 9 pooled centroid dilution vs Protocol 10 amount-matched floor
    //    (#1686).
    for (dom_bth, bg_bth, expected_p9_factor, expected_p9, expected_p10_factor, expected_p10) in [
        (
            10u64,
            0u64,
            1032u64,
            5_760_000_000u64,
            5745u64,
            854_100_000_000u64,
        ),
        (5, 5, 1012, 2_160_000_000, 5619, 831_420_000_000),
        (1, 9, 1000, 0, 5093, 736_740_000_000),
        (9, 1, 1029, 5_220_000_000, 5728, 851_040_000_000),
        (5, 7, 1012, 2_592_000_000, 5584, 990_144_000_000),
    ] {
        let mut ring1 = vec![(dom_bth * BTH, u128::from(ISSUANCE_10M))];
        ring1.extend(std::iter::repeat_n((100_000 * BTH, 0u128), 19));
        let mut pooled = ring1.clone();
        let ring2 = vec![(bg_bth * BTH, 0u128); 20];
        let mut p10_inputs = vec![RingFloorInput {
            pseudo_amount: dom_bth * BTH,
            members: &ring1,
        }];
        if bg_bth > 0 {
            pooled.extend_from_slice(&ring2);
            p10_inputs.push(RingFloorInput {
                pseudo_amount: bg_bth * BTH,
                members: &ring2,
            });
        }
        let p9_factor = ring_centroid_implied_factor(&pooled, &curve);
        let output_sum = (dom_bth + bg_bth) * BTH * 9 / 10;
        let p9_charge = spend_demurrage_charge_with_exit_rate(
            output_sum,
            p9_factor,
            f_bg,
            SETTLEMENT_HORIZON_BLOCKS,
            200,
            200,
            BLOCKS_PER_YEAR_5S,
        );
        assert_eq!(p9_factor, expected_p9_factor);
        assert_eq!(p9_charge, expected_p9);

        let p10_factor = amount_matched_ring_floor_factor(&p10_inputs, &curve);
        let p10_charge = spend_demurrage_charge_with_exit_rate(
            output_sum,
            p10_factor,
            f_bg,
            SETTLEMENT_HORIZON_BLOCKS,
            200,
            200,
            BLOCKS_PER_YEAR_5S,
        );
        assert_eq!(p10_factor, expected_p10_factor);
        assert_eq!(p10_charge, expected_p10);
    }

    // 4. 16-input dust-stuffing evasion against Equal Weights.
    let whale_v = 10_000 * BTH;
    let dust_v = 1_000_000u64;
    let equal_16_factor = (f_dom + 15 * f_bg) / 16;
    assert_eq!(equal_16_factor, 1296);
    let exact_per_input_sum = spend_demurrage_charge_with_exit_rate(
        whale_v,
        f_dom,
        f_bg,
        SETTLEMENT_HORIZON_BLOCKS,
        200,
        200,
        BLOCKS_PER_YEAR_5S,
    );
    let equal_gross_charge = spend_demurrage_charge_with_exit_rate(
        whale_v + 15 * dust_v,
        equal_16_factor,
        f_bg,
        SETTLEMENT_HORIZON_BLOCKS,
        200,
        200,
        BLOCKS_PER_YEAR_5S,
    );
    assert_eq!(exact_per_input_sum, 949_000_000_000_000);
    assert_eq!(equal_gross_charge, 59_200_000_088_800);
}

#[test]
fn issue_2052_mixed_input_alternatives_and_doc_tables_match() {
    let curve = ClusterFactorCurve::default_params();
    let f_dom = curve.factor(u128::from(ISSUANCE_10M)).max(1500);
    let f_bg = 1000u64;

    // 1. Common output_sum = 0.9 * sum(v_i) table in ADR 0015.
    for (label, d, b) in [
        ("10 / 0 (single input)", 10u64, 0u64),
        ("5 / 5 (equal values)", 5, 5),
        ("1 / 9 (small wealthy)", 1, 9),
        ("9 / 1 (large wealthy)", 9, 1),
        ("5 / 7 (same `2^42` bucket)", 5, 7),
    ] {
        let mut inputs = vec![MixedInput {
            amount: d * BTH,
            wealth: ISSUANCE_10M,
            factor: f_dom,
        }];
        if b > 0 {
            inputs.push(MixedInput {
                amount: b * BTH,
                wealth: 0,
                factor: f_bg,
            });
        }
        let eval = |slice: &[MixedInput]| -> [u64; 6] {
            let members: Vec<_> = slice
                .iter()
                .map(|i| [(i.amount, u128::from(i.wealth)); 20])
                .collect();
            let rings: Vec<_> = slice
                .iter()
                .zip(&members)
                .map(|(i, m)| RingFloorInput {
                    pseudo_amount: i.amount,
                    members: m,
                })
                .collect();
            let factors = [
                amount_matched_ring_floor_factor(&rings, &curve),
                weighted_factor(slice, |v| v),
                weighted_factor(slice, |v| 1u64 << v.ilog2()),
                declared_split_factor(slice, f_dom, f_bg),
                weighted_factor(slice, |_| 1),
                slice.iter().map(|i| i.factor).max().unwrap(),
            ];
            let output_sum = (d + b) * BTH * 9 / 10;
            factors.map(|f| {
                spend_demurrage_charge_with_exit_rate(
                    output_sum,
                    f,
                    f_bg,
                    SETTLEMENT_HORIZON_BLOCKS,
                    200,
                    200,
                    BLOCKS_PER_YEAR_5S,
                )
            })
        };
        let forward = eval(&inputs);
        inputs.reverse();
        assert_eq!(forward, eval(&inputs), "input order permutation invariance");

        let mut p9_pooled = vec![(d * BTH, u128::from(ISSUANCE_10M))];
        p9_pooled.extend(std::iter::repeat_n((100_000 * BTH, 0u128), 19));
        if b > 0 {
            p9_pooled.extend(std::iter::repeat_n((b * BTH, 0u128), 20));
        }
        let p9_diluted = spend_demurrage_charge_with_exit_rate(
            (d + b) * BTH * 9 / 10,
            ring_centroid_implied_factor(&p9_pooled, &curve),
            f_bg,
            SETTLEMENT_HORIZON_BLOCKS,
            200,
            200,
            BLOCKS_PER_YEAR_5S,
        );

        let expected_row = format!(
            "   | {label} | {p9_diluted} | {} |",
            forward.map(|c| c.to_string()).join(" | ")
        );
        assert!(
            ADR_0015_DOC.lines().any(|line| line == expected_row),
            "ADR 0015 table mismatch for row: {expected_row}"
        );
    }

    // 2. Gross-input CT1 per-input sum + Q_2 + observer inference table in
    //    ct-transaction-contract.md.
    for (label, v1, f1, v2, f2) in [
        ("10 / 0 (1 input)", 10 * BTH, f_dom, 0u64, f_bg),
        ("5 / 5 (equal)", 5 * BTH, f_dom, 5 * BTH, f_bg),
        ("1 / 9 (unequal)", BTH, f_dom, 9 * BTH, f_bg),
        ("9 bg / 1 dom (reversed)", 9 * BTH, f_bg, BTH, f_dom),
        ("9 / 1 (unequal)", 9 * BTH, f_dom, BTH, f_bg),
        ("5 / 7 (same `2^42` bucket)", 5 * BTH, f_dom, 7 * BTH, f_bg),
    ] {
        let mut charges = vec![spend_demurrage_charge_with_exit_rate(
            v1,
            f1,
            f_bg,
            SETTLEMENT_HORIZON_BLOCKS,
            200,
            200,
            BLOCKS_PER_YEAR_5S,
        )];
        if v2 > 0 {
            charges.push(spend_demurrage_charge_with_exit_rate(
                v2,
                f2,
                f_bg,
                SETTLEMENT_HORIZON_BLOCKS,
                200,
                200,
                BLOCKS_PER_YEAR_5S,
            ));
        }
        let d_total: u128 = charges.iter().map(|&d| u128::from(d)).sum();
        let q2 = quantize_d1(d_total, 2);
        let (lo, hi) = preimage_d1(q2, 2);
        let fee = BASE_UNIT * (charges.len().max(2) as u128) + q2;
        let v_dom_min = (10_000 * lo).div_ceil(949);
        let v_dom_max = (10_000 * (hi + 1) - 1) / 949;
        assert_eq!((949 * v_dom_min) / 10_000, lo);
        assert!((949 * (v_dom_min - 1)) / 10_000 < lo);
        assert_eq!((949 * v_dom_max) / 10_000, hi);
        assert!((949 * (v_dom_max + 1)) / 10_000 > hi);

        let expected_row = format!(
            "| {label} | {d_total} | {q2} | {fee} | `[{lo}, {hi}]` | `[{v_dom_min}, {v_dom_max}]` |"
        );
        assert!(
            CT_CONTRACT_DOC.lines().any(|line| line == expected_row),
            "CT1 contract table mismatch for row: {expected_row}"
        );
    }
}

struct WorkedVectorFixture {
    network: u32,
    genesis: [u8; 32],
    index: u32,
    account: AccountKey,
    kem_kp: MlKem768KeyPair,
    amount: u64,
    blinding_bytes: [u8; 32],
    memo: [u8; 66],
    core_ad: Vec<u8>,
    memo_ad: Vec<u8>,
    ikm: [u8; 64],
    prk: [u8; 32],
    amount_key: [u8; 32],
    amount_nonce: [u8; 12],
    amount_plain: [u8; 56],
    amount_box: [u8; 72],
    memo_key: [u8; 32],
    memo_nonce: [u8; 12],
    memo_box: [u8; 82],
    wire: Vec<u8>,
}

fn build_worked_vector() -> WorkedVectorFixture {
    let network = 90u32;
    let genesis = [0x35u8; 32];
    let index = 1u32;
    let view_priv = RistrettoPrivate::from(Scalar::from(3u64));
    let root_spend_priv = RistrettoPrivate::from(Scalar::from(5u64));
    let account = AccountKey::new(&root_spend_priv, &view_priv);
    let base_subaddr = account.subaddress(0);
    let spend_pub = *base_subaddr.spend_public_key();
    let subview_pub = *base_subaddr.view_public_key();

    let kem_kp = MlKem768KeyPair::from_seed(&[0x42; 32]);
    let recipient = base_subaddr.with_pq_keys(kem_kp.public_key().as_bytes().to_vec(), Vec::new());

    let kem_ct_vec = hex::decode(PINNED_KEM_CT_HEX).unwrap();
    let kem_ct = MlKem768Ciphertext::from_bytes(&kem_ct_vec).unwrap();
    let kem_ss = kem_kp.decapsulate(&kem_ct).unwrap();

    let ephemeral_priv = RistrettoPrivate::from(Scalar::from(29u64));
    let amount = 1_250_000_000_000u64;
    let blinding_scalar = Scalar::from(31u64);
    let blinding_bytes = blinding_scalar.to_bytes();

    let mut memo = [0u8; 66];
    memo[0] = 0x02;
    memo[1] = 0x00;
    let payload_ascii = b"ct1-rev1-order:01234567-89ab-cdef-0123-456789abcdef";
    memo[2..2 + payload_ascii.len()].copy_from_slice(payload_ascii);

    let mut origin = [0u8; 41];
    origin[0] = 0x00;
    origin[1..33].copy_from_slice(&genesis);
    origin[33..41].copy_from_slice(&0u64.to_le_bytes());
    let tag = Tag {
        origin,
        weight: 950_000,
    };

    let target =
        create_tx_out_target_key_hybrid(&ephemeral_priv, &recipient, kem_ss.as_bytes(), index)
            .to_bytes();
    let ephemeral = create_tx_out_public_key(&ephemeral_priv, &spend_pub).to_bytes();
    let commitment = Commitment::new(amount, blinding_scalar, &generators(0))
        .point
        .compress()
        .to_bytes();

    let dh_sender = create_shared_secret(&subview_pub, &ephemeral_priv);
    let dh_receiver =
        create_shared_secret(&RistrettoPublic::try_from(&ephemeral).unwrap(), &view_priv);
    assert_eq!(dh_sender.to_bytes(), dh_receiver.to_bytes());

    let mut core_ad = Vec::new();
    core_ad.extend_from_slice(&network.to_le_bytes());
    core_ad.extend_from_slice(&genesis);
    core_ad.extend_from_slice(&index.to_le_bytes());
    core_ad.extend_from_slice(&target);
    core_ad.extend_from_slice(&ephemeral);
    core_ad.extend_from_slice(&commitment);
    core_ad.extend_from_slice(kem_ct.as_bytes());
    core_ad.push(2u8);
    core_ad.push(1u8);
    core_ad.extend_from_slice(&tag.origin);
    core_ad.extend_from_slice(&tag.weight.to_le_bytes());
    core_ad.extend_from_slice(&5u16.to_le_bytes());
    core_ad.push(0u8);
    core_ad.extend_from_slice(&index.to_le_bytes());

    let mut ikm = [0u8; 64];
    ikm[..32].copy_from_slice(&dh_sender.to_bytes());
    ikm[32..].copy_from_slice(kem_ss.as_bytes());
    let (prk_ga, hkdf) = Hkdf::<Sha256>::extract(Some(&genesis), &ikm);
    let prk: [u8; 32] = prk_ga.into();

    let suffix = [
        ephemeral.as_slice(),
        target.as_slice(),
        &index.to_le_bytes(),
    ]
    .concat();

    let mut amount_key = [0u8; 32];
    hkdf.expand(
        &[b"BOTHO_CT1_AMOUNT_KEY\0".as_slice(), &suffix].concat(),
        &mut amount_key,
    )
    .unwrap();
    let amount_nonce_hash =
        Sha256::digest([b"BOTHO_CT1_AMOUNT_NONCE\0".as_slice(), &suffix].concat());
    let amount_nonce: [u8; 12] = amount_nonce_hash[..12].try_into().unwrap();

    let mut amount_plain = [0u8; 56];
    amount_plain[0..8].copy_from_slice(&0u64.to_le_bytes());
    amount_plain[8..16].copy_from_slice(&amount.to_le_bytes());
    amount_plain[16..48].copy_from_slice(&blinding_bytes);
    amount_plain[48..52].copy_from_slice(&index.to_le_bytes());
    amount_plain[52..56].copy_from_slice(&1u32.to_le_bytes());

    let mut amount_body = amount_plain;
    let amount_tag = ChaCha20Poly1305::new((&amount_key).into())
        .encrypt_in_place_detached((&amount_nonce).into(), &core_ad, &mut amount_body)
        .unwrap();
    let mut amount_box = [0u8; 72];
    amount_box[..56].copy_from_slice(&amount_body);
    amount_box[56..].copy_from_slice(&amount_tag);

    let mut memo_key = [0u8; 32];
    hkdf.expand(
        &[b"BOTHO_CT1_MEMO_KEY\0".as_slice(), &suffix].concat(),
        &mut memo_key,
    )
    .unwrap();
    let memo_nonce_hash = Sha256::digest([b"BOTHO_CT1_MEMO_NONCE\0".as_slice(), &suffix].concat());
    let memo_nonce: [u8; 12] = memo_nonce_hash[..12].try_into().unwrap();
    let memo_ad = [b"BOTHO_CT1_MEMO_AD\0".as_slice(), &core_ad, &amount_box].concat();

    let mut memo_body = memo;
    let memo_tag = ChaCha20Poly1305::new((&memo_key).into())
        .encrypt_in_place_detached((&memo_nonce).into(), &memo_ad, &mut memo_body)
        .unwrap();
    let mut memo_box = [0u8; 82];
    memo_box[..66].copy_from_slice(&memo_body);
    memo_box[66..].copy_from_slice(&memo_tag);

    let mut wire = Vec::with_capacity(1392);
    wire.extend_from_slice(&target);
    wire.extend_from_slice(&ephemeral);
    wire.extend_from_slice(&commitment);
    wire.extend_from_slice(kem_ct.as_bytes());
    wire.extend_from_slice(&amount_box);
    wire.push(2u8);
    wire.extend_from_slice(&memo_box);
    wire.push(1u8);
    wire.extend_from_slice(&tag.origin);
    wire.extend_from_slice(&tag.weight.to_le_bytes());
    wire.extend_from_slice(&5u16.to_le_bytes());
    wire.push(0u8);
    wire.extend_from_slice(&index.to_le_bytes());
    assert_eq!(wire.len(), 1392);

    WorkedVectorFixture {
        network,
        genesis,
        index,
        account,
        kem_kp,
        amount,
        blinding_bytes,
        memo,
        core_ad,
        memo_ad,
        ikm,
        prk,
        amount_key,
        amount_nonce,
        amount_plain,
        amount_box,
        memo_key,
        memo_nonce,
        memo_box,
        wire,
    }
}

#[test]
fn issue_2053_frozen_revision1_worked_vector_and_doc_hex_match() {
    // Verify network magic u32 bindings documented in §1.1.
    assert_eq!(
        u32::from_le_bytes(Network::Mainnet.magic_bytes()),
        0x4D48_5442
    );
    assert_eq!(
        u32::from_le_bytes(Network::Testnet.magic_bytes()),
        0x5448_5442
    );

    // Verify pinned Token-0 Pedersen generators C = v * H + b * G in §1.2.
    let gens = generators(0);
    let g_hex = hex::encode(gens.B_blinding.compress().to_bytes());
    let h_hex = hex::encode(gens.B.compress().to_bytes());
    assert_eq!(
        g_hex,
        "e2f2ae0a6abc4e71a884a961c500515f58e30b6aa582dd8db6a65945e08d2d76"
    );
    assert_eq!(
        h_hex,
        "806024d8f41f25e280a0ca45fa2fa28c0529f7b0cbaf182dc195fa23cc58c82b"
    );

    let v = build_worked_vector();
    let ctx = Context {
        network: v.network,
        genesis: v.genesis,
        index: v.index,
        bridge_domains: &[],
    };
    let parsed = Output::decode(&v.wire, &ctx).unwrap();
    assert_eq!(parsed.encode(), v.wire);

    let view_priv = *v.account.view_private_key();
    let sub0_priv = v.account.subaddress_spend_private(0);
    let sub0_addr = v.account.subaddress(0);
    let spend_pub = *sub0_addr.spend_public_key();
    let subview_pub = *sub0_addr.view_public_key();

    let (opened, signing_key) =
        recover_spend(&ctx, &parsed, &view_priv, &sub0_priv, &v.kem_kp).unwrap();
    assert!(
        opened
            == Opening {
                amount: v.amount,
                blinding: v.blinding_bytes,
                memo: Some(v.memo),
            }
    );
    assert_eq!(opened.destination_memo().unwrap(), &v.memo[2..]);
    assert_eq!(RistrettoPublic::from(&signing_key).to_bytes(), v.wire[..32]);

    // Explicit commitment equation check: C == v * H + b * G (and != v * G + b *
    // H).
    let b_scalar = Option::<Scalar>::from(Scalar::from_canonical_bytes(v.blinding_bytes)).unwrap();
    let expected_c = (Scalar::from(v.amount) * gens.B + b_scalar * gens.B_blinding)
        .compress()
        .to_bytes();
    let swapped_c = (Scalar::from(v.amount) * gens.B_blinding + b_scalar * gens.B)
        .compress()
        .to_bytes();
    assert_eq!(expected_c, v.wire[64..96]);
    assert_ne!(swapped_c, v.wire[64..96]);

    // ViewScanner recovery check.
    let view_acct = ViewAccountKey::from(&v.account);
    let scanner = ViewScanner::new(&view_acct, &v.kem_kp, &[0, 1, 7]);
    let (matched_subaddr, scanned) = scanner.scan(&ctx, &parsed).unwrap().unwrap();
    assert_eq!(matched_subaddr, 0);
    assert!(scanned == opened);
    assert!(open(&ctx, &parsed, &view_priv, &spend_pub, &v.kem_kp).unwrap() == opened);

    // Direct stealth scalar & hybrid key recovery parity.
    let kem_ct = MlKem768Ciphertext::from_bytes(&v.wire[96..1184]).unwrap();
    let kem_ss = v.kem_kp.decapsulate(&kem_ct).unwrap();
    let mut stealth_hasher = Blake2b512::new();
    stealth_hasher.update(b"bth_hybrid_pq_stealth_scalar_v1");
    stealth_hasher.update(&v.ikm[..32]);
    stealth_hasher.update(kem_ss.as_bytes());
    stealth_hasher.update(v.index.to_le_bytes());
    let stealth_digest: [u8; 64] = stealth_hasher.finalize().into();
    let stealth_scalar = Scalar::from_bytes_mod_order_wide(&stealth_digest);
    assert_eq!(
        recover_public_subaddress_spend_key_hybrid(
            &view_priv,
            &RistrettoPublic::try_from(&v.wire[..32]).unwrap(),
            &RistrettoPublic::try_from(&v.wire[32..64]).unwrap(),
            kem_ss.as_bytes(),
            v.index,
        ),
        spend_pub
    );
    assert_eq!(
        recover_onetime_private_key_hybrid(
            &RistrettoPublic::try_from(&v.wire[32..64]).unwrap(),
            &view_priv,
            &sub0_priv,
            kem_ss.as_bytes(),
            v.index,
        )
        .to_bytes(),
        signing_key.to_bytes()
    );

    // Verify every single hex value appears verbatim in
    // docs/design/ct1-encrypted-amount-format.md!
    for required_hex in [
        g_hex,
        h_hex,
        hex::encode(sub0_priv.to_bytes()),
        hex::encode(spend_pub.to_bytes()),
        hex::encode(subview_pub.to_bytes()),
        hex::encode(Sha256::digest(v.kem_kp.public_key().as_bytes())),
        hex::encode(&v.wire[..32]),
        hex::encode(&v.wire[32..64]),
        hex::encode(&v.wire[64..96]),
        hex::encode(&v.ikm[..32]),
        hex::encode(kem_ss.as_bytes()),
        hex::encode(stealth_scalar.to_bytes()),
        hex::encode(v.ikm),
        hex::encode(v.prk),
        hex::encode(Sha256::digest(&v.core_ad)),
        hex::encode(v.amount_key),
        hex::encode(v.amount_nonce),
        hex::encode(v.amount_plain),
        hex::encode(v.amount_box),
        hex::encode(Sha256::digest(&v.memo_ad)),
        hex::encode(v.memo_key),
        hex::encode(v.memo_nonce),
        hex::encode(v.memo),
        hex::encode(v.memo_box),
        hex::encode(signing_key.to_bytes()),
        hex::encode(Sha256::digest(&v.wire)),
    ] {
        assert!(
            CT1_OPENING_SPEC_DOC.contains(&required_hex),
            "Missing or drifted hex constant in ct1-encrypted-amount-format.md: {required_hex}"
        );
    }

    // Verify the multi-line 1,392-byte wire hex block in §4.3 decodes to `v.wire`
    // byte-for-byte.
    let wire_hex_joined: String = v
        .wire
        .chunks(32)
        .map(hex::encode)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        CT1_OPENING_SPEC_DOC.contains(&wire_hex_joined),
        "1,392-byte wire hex block in ct1-encrypted-amount-format.md §4.3 does not match computed wire"
    );

    // Verify companion cross-runtime binary fixtures in §4.5.
    let direct_view = RistrettoPrivate::from(Scalar::from(3u64));
    let direct_spend = RistrettoPrivate::from(Scalar::from(5u64));
    let direct_subview = RistrettoPrivate::from(Scalar::from(15u64));
    let direct_addr = PublicAddress::new(
        &RistrettoPublic::from(&direct_spend),
        &RistrettoPublic::from(&direct_subview),
    )
    .with_pq_keys(v.kem_kp.public_key().as_bytes().to_vec(), Vec::new());

    for (raw, expected_len, index, expected_amount, expected_blind, has_memo) in [
        (
            PLAIN_BIN,
            1265usize,
            0u32,
            9_007_199_254_740_993u64,
            19u64,
            false,
        ),
        (ZERO_BIN, 1265, 2, 0, 0, false),
        (ORDER_BIN, 2787, 15, u64::MAX, 23, true),
    ] {
        assert_eq!(raw.len(), expected_len);
        let digest = hex::encode(Sha256::digest(raw));
        assert!(
            CT1_OPENING_SPEC_DOC.contains(&digest),
            "Missing companion fixture SHA-256 {digest}"
        );
        let c = Context {
            network: 90,
            genesis: [0x35; 32],
            index,
            bridge_domains: &[],
        };
        let out = Output::decode(raw, &c).unwrap();
        assert_eq!(out.encode(), raw);
        let recovered = open(
            &c,
            &out,
            &direct_view,
            direct_addr.spend_public_key(),
            &v.kem_kp,
        )
        .unwrap();
        assert_eq!(recovered.amount, expected_amount);
        assert_eq!(recovered.blinding, Scalar::from(expected_blind).to_bytes());
        assert_eq!(recovered.memo.is_some(), has_memo);
    }
}

#[test]
fn issue_2053_adversarial_mutations_and_rejection_matrix() {
    let v = build_worked_vector();
    let ctx = Context {
        network: v.network,
        genesis: v.genesis,
        index: v.index,
        bridge_domains: &[],
    };
    let view_priv = *v.account.view_private_key();
    let spend_pub = *v.account.subaddress(0).spend_public_key();
    let view_acct = ViewAccountKey::from(&v.account);
    let scanner = ViewScanner::new(&view_acct, &v.kem_kp, &[0]);

    // 1. Every proper prefix truncation and any trailing byte -> InvalidRecord.
    for prefix_len in 0..v.wire.len() {
        assert_eq!(
            Output::decode(&v.wire[..prefix_len], &ctx).err(),
            Some(OpeningError::InvalidRecord),
            "prefix {prefix_len}"
        );
    }
    let mut trailing = v.wire.clone();
    trailing.push(0x00);
    assert_eq!(
        Output::decode(&trailing, &ctx).err(),
        Some(OpeningError::InvalidRecord)
    );

    // 2. Wrong position index or out-of-range index (>= 16) -> InvalidRecord.
    for bad_index in [0u32, 2, 16] {
        let bad_ctx = Context {
            index: bad_index,
            ..ctx
        };
        assert_eq!(
            Output::decode(&v.wire, &bad_ctx).err(),
            Some(OpeningError::InvalidRecord)
        );
    }

    // 3. Identity target/ephemeral or non-canonical Ristretto points ->
    //    InvalidRecord.
    for range in [0..32usize, 32..64] {
        let mut id_bytes = v.wire.clone();
        id_bytes[range.clone()].fill(0x00);
        assert_eq!(
            Output::decode(&id_bytes, &ctx).err(),
            Some(OpeningError::InvalidRecord)
        );
    }
    for range in [0..32usize, 32..64, 64..96] {
        let mut non_canon = v.wire.clone();
        non_canon[range].fill(0xff);
        assert_eq!(
            Output::decode(&non_canon, &ctx).err(),
            Some(OpeningError::InvalidRecord)
        );
    }

    // 4. Legacy memo_mode = 1 or unknown memo_mode = 3 -> InvalidRecord.
    for bad_mode in [1u8, 3, 0xff] {
        let mut bad = v.wire.clone();
        bad[1256] = bad_mode;
        assert_eq!(
            Output::decode(&bad, &ctx).err(),
            Some(OpeningError::InvalidRecord)
        );
    }

    // 5. Lottery V2 37-byte context (discriminator = 2) -> InvalidRecord on
    //    ordinary parser.
    let lottery_ctx_bytes = LotteryV2Context {
        base_index: 1,
        tweak: Scalar::from(7u64).to_bytes(),
    }
    .encode()
    .unwrap();
    assert_eq!(lottery_ctx_bytes.len(), 37);
    assert_eq!(lottery_ctx_bytes[0], 2);
    let mut with_lottery_ctx = v.wire[..1385].to_vec();
    with_lottery_ctx.extend_from_slice(&37u16.to_le_bytes());
    with_lottery_ctx.extend_from_slice(&lottery_ctx_bytes);
    assert_eq!(
        Output::decode(&with_lottery_ctx, &ctx).err(),
        Some(OpeningError::InvalidRecord)
    );

    // 6. Malformed tags: tag_count > 32, zero weight, > 1_000_000 weight, unknown
    //    kind/domain, duplicate.
    let mut bad_tag_count = v.wire.clone();
    bad_tag_count[1339] = 33;
    assert_eq!(
        Output::decode(&bad_tag_count, &ctx).err(),
        Some(OpeningError::InvalidRecord)
    );
    for bad_weight in [0u32, 1_000_001, u32::MAX] {
        let mut bad = v.wire.clone();
        bad[1381..1385].copy_from_slice(&bad_weight.to_le_bytes());
        assert_eq!(
            Output::decode(&bad, &ctx).err(),
            Some(OpeningError::InvalidRecord)
        );
    }
    let mut unknown_bridge = v.wire.clone();
    unknown_bridge[1340] = 1; // bridge kind without approved domain
    assert_eq!(
        Output::decode(&unknown_bridge, &ctx).err(),
        Some(OpeningError::InvalidRecord)
    );
    let mut exact_dup = v.wire[..1339].to_vec();
    exact_dup.push(2);
    exact_dup.extend_from_slice(&v.wire[1340..1385]);
    exact_dup.extend_from_slice(&v.wire[1340..1385]);
    exact_dup.extend_from_slice(&v.wire[1385..]);
    assert_eq!(
        Output::decode(&exact_dup, &ctx).err(),
        Some(OpeningError::InvalidRecord)
    );

    // 7. Corrupted ML-KEM ciphertext (implicit rejection K' != K_kem) -> scan None,
    //    open InvalidOpening.
    let mut bad_kem = v.wire.clone();
    bad_kem[120] ^= 0x01;
    let parsed_bad_kem = Output::decode(&bad_kem, &ctx).unwrap();
    assert!(scanner.scan(&ctx, &parsed_bad_kem).unwrap().is_none());
    assert_eq!(
        open(&ctx, &parsed_bad_kem, &view_priv, &spend_pub, &v.kem_kp).err(),
        Some(OpeningError::InvalidOpening)
    );

    // 8. Wrong network, tampered amount_box, tampered memo_ciphertext, stripped
    //    memo -> InvalidOpening.
    let parsed_ok = Output::decode(&v.wire, &ctx).unwrap();
    let mainnet_ctx = Context {
        network: u32::from_le_bytes(Network::Mainnet.magic_bytes()),
        ..ctx
    };
    assert_eq!(
        open(&mainnet_ctx, &parsed_ok, &view_priv, &spend_pub, &v.kem_kp).err(),
        Some(OpeningError::InvalidOpening)
    );
    for flip_offset in [1184usize, 1255, 1257, 1338] {
        let mut flipped = v.wire.clone();
        flipped[flip_offset] ^= 0x01;
        let p = Output::decode(&flipped, &ctx).unwrap();
        assert_eq!(
            open(&ctx, &p, &view_priv, &spend_pub, &v.kem_kp).err(),
            Some(OpeningError::InvalidOpening),
            "flip at {flip_offset}"
        );
    }
    let mut stripped_memo = v.wire.clone();
    stripped_memo[1256] = 0;
    stripped_memo.drain(1257..1339);
    let parsed_stripped = Output::decode(&stripped_memo, &ctx).unwrap();
    assert_eq!(
        open(&ctx, &parsed_stripped, &view_priv, &spend_pub, &v.kem_kp).err(),
        Some(OpeningError::InvalidOpening)
    );

    // 9. Valid AEAD tags over malformed plaintext invariants or commitment mismatch
    //    -> InvalidOpening.
    for (case, mutate) in [
        (
            "non-zero token",
            (&(|p: &mut [u8; 56]| p[0] = 1)) as &dyn Fn(&mut [u8; 56]),
        ),
        (
            "commitment amount mismatch",
            &(|p: &mut [u8; 56]| p[8] ^= 1),
        ),
        (
            "non-canonical blinding scalar >= l",
            &(|p: &mut [u8; 56]| p[16..48].fill(0xff)),
        ),
        (
            "wrong inner original_index",
            &(|p: &mut [u8; 56]| p[48..52].copy_from_slice(&0u32.to_le_bytes())),
        ),
        (
            "wrong context_version",
            &(|p: &mut [u8; 56]| p[52..56].copy_from_slice(&2u32.to_le_bytes())),
        ),
    ] {
        let mut modified_plain = v.amount_plain;
        mutate(&mut modified_plain);
        let tag = ChaCha20Poly1305::new((&v.amount_key).into())
            .encrypt_in_place_detached((&v.amount_nonce).into(), &v.core_ad, &mut modified_plain)
            .unwrap();
        let mut forged_wire = v.wire.clone();
        forged_wire[1184..1240].copy_from_slice(&modified_plain);
        forged_wire[1240..1256].copy_from_slice(&tag);
        // Re-authenticate memo_box over the forged amount_box so only the plaintext
        // invariant fails!
        let forged_memo_ad = [
            b"BOTHO_CT1_MEMO_AD\0".as_slice(),
            &v.core_ad,
            &forged_wire[1184..1256],
        ]
        .concat();
        let mut memo_body = v.memo;
        let memo_tag = ChaCha20Poly1305::new((&v.memo_key).into())
            .encrypt_in_place_detached((&v.memo_nonce).into(), &forged_memo_ad, &mut memo_body)
            .unwrap();
        forged_wire[1257..1323].copy_from_slice(&memo_body);
        forged_wire[1323..1339].copy_from_slice(&memo_tag);

        let forged_out = Output::decode(&forged_wire, &ctx).unwrap();
        assert_eq!(
            open(&ctx, &forged_out, &view_priv, &spend_pub, &v.kem_kp).err(),
            Some(OpeningError::InvalidOpening),
            "case {case}"
        );
    }

    // 10. Swapping amount and memo key/nonce domains -> InvalidOpening.
    assert_ne!(v.amount_key, v.memo_key);
    assert_ne!(v.amount_nonce, v.memo_nonce);
    let mut wrong_domain_body = v.memo;
    let wrong_domain_tag = ChaCha20Poly1305::new((&v.amount_key).into())
        .encrypt_in_place_detached((&v.memo_nonce).into(), &v.memo_ad, &mut wrong_domain_body)
        .unwrap();
    let mut wrong_domain_wire = v.wire.clone();
    wrong_domain_wire[1257..1323].copy_from_slice(&wrong_domain_body);
    wrong_domain_wire[1323..1339].copy_from_slice(&wrong_domain_tag);
    let wrong_domain_out = Output::decode(&wrong_domain_wire, &ctx).unwrap();
    assert_eq!(
        open(&ctx, &wrong_domain_out, &view_priv, &spend_pub, &v.kem_kp).err(),
        Some(OpeningError::InvalidOpening)
    );
}
