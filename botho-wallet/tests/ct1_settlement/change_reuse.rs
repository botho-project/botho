//! Follow two regular wallets from their only deposited receipt through the
//! next purchase and the spend of their own confirmed change.
use super::{blob, count, hash};
use botho::ledger::{DecisionProof, WalletCommittee};
use botho_wallet::{
    decoy_selection::{age_similarity_window, age_similarity_window_width},
    WalletKeys,
};
use bth_address_codec::Network;
use bth_crypto_ring_signature::KeyImage;
use bth_ct1_archive::{
    settled_references, transaction_id, verify_settled_transfer, CoinbaseRecord, LedgerAnchor,
    SettledRecord, VerifiedTransfer,
};
use bth_ct_opening_reference::{recover_spend, Context, Output};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

type Hash = [u8; 32];
const COIN: u64 = 1_000_000_000_000;
const MERCHANT: &str =
    "ozone drill grab fiber curtain grace pudding thank cruise elder eight picnic";
const BUYERS: [&str; 2] = [
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
    "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong",
];

#[derive(Deserialize)]
struct Review {
    tx: String,
    height: u64,
    amount: u64,
    fee: u64,
    change: u64,
    approvals: u32,
    seconds: f64,
}
#[derive(Deserialize)]
struct Buyer {
    deposit: String,
    purchase: Review,
    reuse: Review,
}
#[derive(Deserialize)]
struct Replay {
    buyers: [Buyer; 2],
    sparse_height: u64,
    dense_height: u64,
    change_height: u64,
    final_height: u64,
    final_tip: String,
}

fn opened(payment: &VerifiedTransfer, index: usize, keys: &WalletKeys) -> (u64, Hash) {
    let ctx = Context {
        network: u32::from_le_bytes(*b"BTHT"),
        genesis: hash(Network::Testnet.genesis_hash()),
        index: index as u32,
        bridge_domains: &[],
    };
    let output = Output::decode(&payment.encrypted_outputs[index], &ctx).unwrap();
    let (opening, spend) = recover_spend(
        &ctx,
        &output,
        keys.account_key().view_private_key(),
        &keys.account_key().subaddress_spend_private(0),
        keys.pq_account_key().pq_kem_keypair(),
    )
    .unwrap();
    (opening.amount, *KeyImage::from(&spend).as_bytes())
}

fn check_sparse_quotes(
    bytes: &[u8],
    replay: &Replay,
    catalog: &BTreeMap<(Hash, u32), SettledRecord>,
    source: Hash,
) {
    let draws: Vec<Option<Vec<(String, u32)>>> = serde_json::from_slice(bytes).unwrap();
    let age = replay.final_height - replay.sparse_height;
    assert_eq!(draws.len(), 48);
    // This count describes the archived trials. A fresh randomized run may differ.
    assert_eq!(draws.iter().flatten().count(), 32);
    for ring in draws.into_iter().flatten() {
        assert_eq!(ring.len(), 20);
        let refs: BTreeSet<_> = ring.into_iter().map(|(id, i)| (hash(&id), i)).collect();
        assert_eq!(refs.len(), 20);
        assert!(refs.contains(&(source, 0)));
        let ages: Vec<_> = refs
            .iter()
            .map(|p| {
                replay.final_height
                    - match &catalog[p] {
                        SettledRecord::Reward(r) => r.height,
                        SettledRecord::Payment { created, .. } => *created,
                    }
            })
            .collect();
        assert!((0..=age_similarity_window_width(age)).any(|offset| {
            let (lo, hi) = age_similarity_window(age, offset);
            ages.iter().all(|a| (lo..=hi).contains(a))
        }));
    }
}

#[test]
fn ordinary_wallet_spends_its_confirmed_change_at_maturity_and_after_review_advances() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ct1-change-reuse");
    let read = |name: &str| fs::read(dir.join(name)).unwrap();
    let replay: Replay = serde_json::from_slice(&read("reviews.json")).unwrap();
    let proofs: Vec<DecisionProof> = serde_json::from_slice(&read("certificates.json")).unwrap();
    let committee = WalletCommittee::load(
        &dir.join("committee.json"),
        bth_transaction_types::Network::Testnet,
    )
    .unwrap();
    let genesis = hash(Network::Testnet.genesis_hash());
    let mut parent = genesis;
    let mut catalog = BTreeMap::<(Hash, u32), SettledRecord>::new();
    let mut results = BTreeMap::new();
    let mut populations = BTreeMap::new();
    let rewards = String::from_utf8(read("rewards.csv")).unwrap();
    assert_eq!(proofs.len() as u64, replay.final_height);
    assert_eq!(rewards.lines().count(), proofs.len());
    for (i, (decision, reward)) in proofs.into_iter().zip(rewards.lines()).enumerate() {
        let height = i as u64 + 1;
        let DecisionProof::Finalized(proof) = decision else {
            panic!("missing decision")
        };
        let child = committee.verify(proof, parent, height - 1).unwrap();
        let (block, public, target) = {
            let mut fields = reward.split(',');
            let r = (
                hash(fields.next().unwrap()),
                hash(fields.next().unwrap()),
                hash(fields.next().unwrap()),
            );
            assert!(fields.next().is_none());
            r
        };
        assert_eq!(block, child.hash());
        let anchor = LedgerAnchor {
            network: u32::from_le_bytes(*b"BTHT"),
            genesis,
            tip: parent,
            height: height - 1,
            epoch: 0,
            gross_issuance: u128::from(height - 1) * u128::from(50 * COIN),
        };
        let file = dir.join(format!("batch-{height}.bin"));
        let mut members = 1; // The private miner produced one 50 BTH reward each block.
        if child.batch_bytes() == 4 {
            assert!(!child.contains(&0u32.to_le_bytes(), [0; 32]).unwrap());
        } else {
            let batch = fs::read(file).unwrap();
            let mut body = batch.as_slice();
            let n = count(&mut body);
            for _ in 0..n {
                let wire = blob(&mut body);
                let id = transaction_id(wire);
                assert!(child.contains(&batch, id).unwrap());
                let refs =
                    settled_references(wire, anchor.network, genesis, parent, height - 1).unwrap();
                let records = refs
                    .iter()
                    .map(|p| catalog.get(p).unwrap().clone())
                    .collect::<Vec<SettledRecord>>();
                let verified = verify_settled_transfer(anchor, &records, wire).unwrap();
                assert_eq!(count(&mut body), verified.encrypted_outputs.len());
                for (index, bytes) in verified.encrypted_outputs.iter().enumerate() {
                    assert_eq!(blob(&mut body), bytes);
                    let index = index as u32;
                    assert!(catalog
                        .insert(
                            (id, index),
                            SettledRecord::Payment {
                                txid: id,
                                index,
                                created: height,
                                bytes: bytes.clone()
                            }
                        )
                        .is_none());
                    members += 1;
                }
                assert!(results.insert(id, (height, verified)).is_none());
            }
            assert!(body.is_empty());
        }
        assert!(catalog
            .insert(
                (block, 0),
                SettledRecord::Reward(CoinbaseRecord {
                    height,
                    block,
                    amount: 50 * COIN,
                    public_key: public,
                    target_key: target
                })
            )
            .is_none());
        populations.insert(height, members);
        parent = block;
    }
    assert_eq!(parent, hash(&replay.final_tip));
    assert_eq!(populations[&replay.sparse_height], 3);
    assert_eq!(populations[&replay.dense_height], 21);
    assert_eq!(populations[&replay.change_height], 21);
    // The birth-height reward and both outputs of every confirmed transfer
    // in this first-epoch ledger are eligible members of the same origin.
    let windows = |born: u64, age: u64| {
        let tip = born + age;
        (0..=age_similarity_window_width(age))
            .map(|offset| {
                let (lo, hi) = age_similarity_window(age, offset);
                populations
                    .range(tip.saturating_sub(hi)..=tip - lo)
                    .map(|(_, n)| n)
                    .sum::<usize>()
            })
            .collect::<Vec<_>>()
    };
    for age in 10..20 {
        assert_eq!(windows(replay.sparse_height, age), [3]);
    }
    assert_eq!(
        windows(replay.sparse_height, 20)
            .iter()
            .filter(|n| **n >= 20)
            .count(),
        2
    );
    assert_eq!(windows(replay.change_height, 10), [21]);
    let (sparse_id, (_, sparse_payment)) = results
        .iter()
        .find(|(_, (height, _))| *height == replay.sparse_height)
        .unwrap();
    let sparse_keys = WalletKeys::from_mnemonic(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap();
    assert_eq!(opened(sparse_payment, 0, &sparse_keys).0, 22 * COIN);
    check_sparse_quotes(&read("sparse-rings.json"), &replay, &catalog, *sparse_id);
    let merchant = WalletKeys::from_mnemonic(MERCHANT).unwrap();
    for (i, (r, phrase)) in replay.buyers.into_iter().zip(BUYERS).enumerate() {
        let buyer = WalletKeys::from_mnemonic(phrase).unwrap();
        let (born, funding) = &results[&hash(&r.deposit)];
        assert_eq!(*born, replay.dense_height);
        let (mut balance, mut next_image) = opened(funding, 0, &buyer);
        assert_eq!(balance, 22 * COIN);
        let mut source = *born;
        for (review, expected_amount) in [(r.purchase, 8 * COIN), (r.reuse, 6 * COIN)] {
            let (confirmed, payment) = &results[&hash(&review.tx)];
            assert_eq!(review.height, source + 10);
            let advance = u64::from(i == 1 && expected_amount == 6 * COIN);
            assert_eq!(*confirmed, review.height + 1 + advance);
            assert!(review.seconds >= 30.0);
            assert_eq!(review.approvals, 1);
            assert_eq!(review.amount, expected_amount);
            assert_eq!(payment.key_images, [next_image]);
            assert_eq!(payment.fee, review.fee);
            assert!(payment.fee <= expected_amount / 10);
            assert_eq!(opened(payment, 0, &merchant).0, expected_amount);
            let (change, marker) = opened(payment, 1, &buyer);
            assert_eq!(change, review.change);
            assert_eq!(balance, expected_amount + payment.fee + change);
            (balance, next_image, source) = (change, marker, *confirmed);
        }
    }
}
