//! Offline settlement, change reuse and fee-return pricing regressions.
//! Certified payments and recipient keys use public rehearsal fixtures.
#![cfg(feature = "ct1-wallet")]

use botho::ledger::{DecisionProof, WalletCommittee};
use botho_wallet::WalletKeys;
use bth_address_codec::Network;
use bth_ct1_archive::{
    transaction_id, verify_settled_transfer, CoinbaseRecord, LedgerAnchor, SettledRecord,
};
use bth_ct_opening_reference::{open, Context, Output};
use std::{collections::BTreeSet, path::Path};

const BATCH: &[u8] = include_bytes!("fixtures/ct1-sixteen-inputs/batch.bin");
const REWARDS: &str = include_str!("fixtures/ct1-sixteen-inputs/rewards.csv");
const DECISION: &str = include_str!("fixtures/ct1-sixteen-inputs/decision.json");
const COMMITTEE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/ct1-sixteen-inputs/committee.json"
);

fn hash(text: &str) -> [u8; 32] {
    let mut value = [0; 32];
    hex::decode_to_slice(text, &mut value).unwrap();
    value
}

fn count(bytes: &mut &[u8]) -> usize {
    u32::from_le_bytes(*bytes.split_off(..4).unwrap().first_chunk().unwrap()) as usize
}

fn blob<'a>(bytes: &mut &'a [u8]) -> &'a [u8] {
    let length = count(bytes);
    bytes.split_off(..length).unwrap()
}

#[test]
fn wallet_recovers_both_outputs_of_certified_maximum_input_payment() {
    let parent = LedgerAnchor {
        network: u32::from_le_bytes(*b"BTHM"),
        genesis: hash(Network::Mainnet.genesis_hash()),
        tip: hash("3ece7c42b6f67d1ff3646f9991a40b5fba212b4b854c74e62aec72d671fcd64e"),
        height: 17_086,
        epoch: 0,
        gross_issuance: 854_300_000_000_000_000,
    };
    let committee = WalletCommittee::load(
        Path::new(COMMITTEE),
        bth_transaction_types::Network::Mainnet,
    )
    .unwrap();
    let DecisionProof::Finalized(proof) = serde_json::from_str(DECISION).unwrap() else {
        panic!("expected a finalized block");
    };
    let block = committee.verify(proof, parent.tip, parent.height).unwrap();
    assert_eq!(block.height(), 17_087);
    assert_eq!(
        block.hash(),
        hash("497f9091849984e5e5930e335f40e05767e4450e516d7e1192e13539bf58146b")
    );

    let mut batch = BATCH;
    assert_eq!(count(&mut batch), 1);
    let wire = blob(&mut batch);
    assert!(block.contains(BATCH, transaction_id(wire)).unwrap());
    let records: Vec<_> = REWARDS
        .lines()
        .skip(1)
        .map(|line| {
            let mut row = line.split(',');
            let reward = CoinbaseRecord {
                height: row.next().unwrap().parse().unwrap(),
                block: hash(row.next().unwrap()),
                public_key: hash(row.next().unwrap()),
                target_key: hash(row.next().unwrap()),
                amount: 50_000_000_000_000,
            };
            assert!(row.next().is_none());
            SettledRecord::Reward(reward)
        })
        .collect();
    assert_eq!(records.len(), 320);
    let payment = verify_settled_transfer(parent, &records, wire).unwrap();
    assert_eq!(payment.key_images.len(), 16);
    assert_eq!(payment.key_images.iter().collect::<BTreeSet<_>>().len(), 16);
    assert_eq!(payment.fee, 7_298_534_883_328);
    assert_eq!(count(&mut batch), 2);
    assert_eq!(payment.encrypted_outputs.len(), 2);

    let destinations = [
        (
            "ozone drill grab fiber curtain grace pudding thank cruise elder eight picnic",
            774_000_000_000_001,
        ),
        (
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
            18_701_465_116_671,
        ),
    ];
    for (index, (phrase, expected)) in destinations.iter().enumerate() {
        let bytes = blob(&mut batch);
        assert_eq!(payment.encrypted_outputs[index], bytes);
        let keys = WalletKeys::from_mnemonic(phrase).unwrap();
        let context = Context {
            network: parent.network,
            genesis: parent.genesis,
            index: index as u32,
            bridge_domains: &[],
        };
        let output = Output::decode(bytes, &context).unwrap();
        let opening = open(
            &context,
            &output,
            keys.account_key().view_private_key(),
            keys.public_address().spend_public_key(),
            keys.pq_account_key().pq_kem_keypair(),
        )
        .unwrap();
        assert_eq!(opening.amount, *expected);
    }
    assert!(batch.is_empty());
    assert_eq!(
        destinations[0].1 + destinations[1].1 + payment.fee,
        16 * 50_000_000_000_000
    );
}

#[path = "ct1_settlement/change_reuse.rs"]
mod change_reuse;

#[test]
fn deferred_per_purchase_returns_cannot_fund_a_standalone_payment() {
    let study: serde_json::Value = serde_json::from_str(include_str!(
        "../../docs/research/generated/ct-fee-return-cashflow.json"
    ))
    .unwrap();
    let wallets = study["wallets"].as_array().unwrap();
    assert_eq!(wallets.len(), 64);
    for pool in ["return_pico", "wallet_financed_return_pico"] {
        let mut notes: Vec<_> = wallets
            .iter()
            .map(|w| w[pool]["purchase"].as_u64().unwrap())
            .collect();
        notes.sort_unstable_by(|a, b| b.cmp(a));
        assert!(notes.iter().all(|&n| n > 0));
        // The largest possible sum at each input count still cannot pay one
        // picocredit with zero origin charge. This even allows pooling wallets.
        let mut sum = 0u128;
        for (index, note) in notes.iter().take(16).enumerate() {
            sum += u128::from(*note);
            assert!(bth_ct1_archive::wallet_quote(sum, 1, index + 1, 0).is_none());
        }
    }
}

#[path = "ct1_settlement/return_use.rs"]
mod return_use;
