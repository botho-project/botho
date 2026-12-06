//! Offline regression for a certified 16-input payment from the five-validator
//! mainnet-genesis rehearsal at 92d334d0. The two mnemonics are public
//! fixtures.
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

/// Three separately funded transactions, produced by the release browser
/// Wasm, Swift and Kotlin bindings and submitted through the same relay.
#[test]
fn portable_payments_settled_with_the_amount_fee_and_change_shown_at_review() {
    use bth_ct1_archive::wallet_funding::Record;
    use serde::Deserialize;
    #[derive(Deserialize)]
    struct Review {
        client: String,
        parent: String,
        height: u64,
        gross_issuance: String,
        tx: String,
        fee: String,
        principal: String,
        change: String,
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ct1-portable");
    let committee = WalletCommittee::load(
        &dir.join("committee.json"),
        bth_transaction_types::Network::Testnet,
    )
    .unwrap();
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../web/packages/wasm-signer/test/fixtures/ct1-payment-reward.json"
    ))
    .unwrap();
    let context = &fixture["context"];
    assert_eq!(hex::encode(committee.digest()), context["committee"]);
    let records: Vec<Record> = serde_json::from_value(context["records"].clone()).unwrap();
    let records: Vec<_> = records
        .into_iter()
        .map(|r| {
            let point = r.location().0;
            r.unpack(&point).unwrap().0
        })
        .collect();
    let recipient = WalletKeys::from_mnemonic(
        "ozone drill grab fiber curtain grace pudding thank cruise elder eight picnic",
    )
    .unwrap();
    let payer = WalletKeys::from_mnemonic(&format!("{}art", "abandon ".repeat(23))).unwrap();
    let reviews: Vec<Review> =
        serde_json::from_slice(include_bytes!("fixtures/ct1-portable/reviews.json")).unwrap();
    assert_eq!(reviews.len(), 3);
    let mut images = BTreeSet::new();
    for r in reviews {
        let anchor = LedgerAnchor {
            network: u32::from_le_bytes(*b"BTHT"),
            genesis: hash(Network::Testnet.genesis_hash()),
            tip: hash(&r.parent),
            height: r.height,
            epoch: 0,
            gross_issuance: r.gross_issuance.parse().unwrap(),
        };
        let batch = std::fs::read(dir.join(format!("{}-batch.bin", r.client))).unwrap();
        let decision = std::fs::read(dir.join(format!("{}-decision.json", r.client))).unwrap();
        let DecisionProof::Finalized(proof) = serde_json::from_slice(&decision).unwrap() else {
            panic!("expected certificate")
        };
        let child = committee.verify(proof, anchor.tip, anchor.height).unwrap();
        assert!(child.contains(&batch, hash(&r.tx)).unwrap());
        let mut body = batch.as_slice();
        assert_eq!(count(&mut body), 1);
        let wire = blob(&mut body);
        assert_eq!(transaction_id(wire), hash(&r.tx));
        let verified = verify_settled_transfer(anchor, &records, wire).unwrap();
        assert_eq!(verified.key_images.len(), 1);
        assert!(images.insert(verified.key_images[0]));
        assert_eq!(verified.fee.to_string(), r.fee);
        assert_eq!(verified.encrypted_outputs.len(), 2);
        for (index, (keys, amount)) in [(&recipient, r.principal), (&payer, r.change)]
            .into_iter()
            .enumerate()
        {
            let ctx = Context {
                network: anchor.network,
                genesis: anchor.genesis,
                index: index as u32,
                bridge_domains: &[],
            };
            let out = Output::decode(&verified.encrypted_outputs[index], &ctx).unwrap();
            let opening = open(
                &ctx,
                &out,
                keys.account_key().view_private_key(),
                keys.public_address().spend_public_key(),
                keys.pq_account_key().pq_kem_keypair(),
            )
            .unwrap();
            assert_eq!(opening.amount.to_string(), amount);
        }
    }
}
