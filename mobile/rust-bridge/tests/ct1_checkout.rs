//! Independent read of a release app's single approval, signed transaction,
//! certified batch, and both output openings on the private exercise chain.
#![cfg(feature = "ct1-payment")]

use bth_address_codec::Network;
use bth_ct1_archive::{
    verify_settled_transfer, wallet_funding::Record, LedgerAnchor, SettledRecord,
};
use bth_wasm_signer::{ct1_payment::FundingKeys, ct1_recovery::verify_saved_attempt};
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn read(path: impl AsRef<Path>) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn amount(display: &str) -> u64 {
    let (_, field) = display.split_once(": ").unwrap();
    botho_wallet::transaction::parse_amount(field.strip_suffix(" BTH").unwrap()).unwrap()
}

#[test]
#[ignore = "requires captured checkout and published training identities"]
fn verify_packaged_checkout() {
    let dir = PathBuf::from(env::var("BOTHO_CHECKOUT_CASE").unwrap());
    let root = dir.parent().unwrap();
    let result = read(dir.join("acceptance.json"));
    let submitted = read(dir.join("submission-0.json"));
    let terms = &result["review"];
    let parent = result["signedParent"].as_str().unwrap();
    let ctx = &read(dir.join(format!("funding-{parent}.json")))["result"];
    let pin = submitted["params"]["committee"].as_str().unwrap();
    assert_eq!(result["approvals"], 1);
    assert!(result["reviewSeconds"].as_f64().unwrap() >= 30.);
    assert!(
        result["signedHeight"].as_u64().unwrap() >= result["reviewHeight"].as_u64().unwrap() + 2
    );
    assert_eq!(result["matchingCertificates"], 5);
    assert_eq!(ctx["parent"], parent);
    assert_eq!(ctx["committee"], pin);
    let (anchor, records) = funding(ctx);
    let wire = hex::decode(submitted["params"]["tx_hex"].as_str().unwrap()).unwrap();
    let txid = bth_ct1_archive::transaction_id(&wire);
    let id = hex::encode(txid);
    assert_eq!(result["receipt"]["hash"], id);
    assert_eq!(
        submitted["result"],
        json!({"status":"accepted","txHash":id})
    );
    let transfer = verify_settled_transfer(anchor, &records, &wire).unwrap();
    assert_eq!(transfer.fee, amount(terms["fee"].as_str().unwrap()));
    let addresses = read(root.join("recipients.json"));
    let (sender, _) =
        bth_address_codec::decode_address(addresses["botho-mainnet-customer"].as_str().unwrap())
            .unwrap();
    let key = hex::encode(sender.spend_public_key().to_bytes());
    let receipt = json!({"wallet":key,"network":Network::Mainnet.chain_id(),"committee":pin,"parent":parent,"parentHeight":anchor.height.to_string(),"txHash":id});
    let committee = read(root.join("app-profile.json"))["committee"].to_string();
    let batch = fs::read(dir.join("batch.bin")).unwrap();
    for replica in 0..5 {
        let proof = read(dir.join(format!("replica-{replica}.json")));
        assert_eq!(
            proof["result"]["header"]["height"],
            result["confirmedHeight"]
        );
        assert_eq!(
            result["confirmedHeight"].as_u64().unwrap(),
            anchor.height + 1
        );
        assert!(verify_saved_attempt(
            Network::Mainnet,
            &key,
            &receipt.to_string(),
            &wire,
            &committee,
            &proof.to_string(),
            &batch
        )
        .unwrap());
    }
    let value = amount(terms["total"].as_str().unwrap()) - transfer.fee;
    let change = amount(terms["change"].as_str().unwrap());
    assert_eq!(
        value,
        if result["platform"] == "ios" {
            3_000_000_000_000
        } else {
            4_000_000_000_000
        }
    );
    assert_eq!(transfer.outputs, 2);
    verify_openings(&transfer.encrypted_outputs, txid, anchor, value, change);
    println!("{} approved once, paid {value} plus {} and recovered {change} change in certified block {}",result["platform"],transfer.fee,anchor.height+1);
}

fn funding(ctx: &Value) -> (LedgerAnchor, Vec<SettledRecord>) {
    let anchor = LedgerAnchor {
        network: ctx["networkMagic"].as_u64().unwrap().try_into().unwrap(),
        genesis: hex::decode(ctx["genesis"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap(),
        tip: hex::decode(ctx["parent"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap(),
        height: ctx["height"].as_u64().unwrap(),
        epoch: ctx["originEpoch"].as_u64().unwrap(),
        gross_issuance: ctx["grossIssuance"].as_str().unwrap().parse().unwrap(),
    };
    assert_eq!(hex::encode(anchor.genesis), Network::Mainnet.genesis_hash());
    let records: Vec<_> = serde_json::from_value::<Vec<Record>>(ctx["records"].clone())
        .unwrap()
        .into_iter()
        .map(|r| {
            let (point, _) = r.location();
            r.unpack(&point).unwrap().0
        })
        .collect();
    (anchor, records)
}

fn verify_openings(
    outputs: &[Vec<u8>],
    txid: [u8; 32],
    anchor: LedgerAnchor,
    value: u64,
    change: u64,
) {
    let payer = bip39::Mnemonic::from_entropy(&[0; 32]).unwrap().to_string();
    // The rehearsal sender is account zero of the existing SLIP-10 test vector.
    let vectors: Value =
        serde_json::from_str(include_str!("../../../core/tests/slip10_mnemonic.json")).unwrap();
    let customer = vectors[24]["phrase"].as_str().unwrap();
    for (words, expected) in [(payer.as_str(), value), (customer, change)] {
        let keys = FundingKeys::new(words, &[]).unwrap();
        let mut amounts = vec![];
        for (i, bytes) in outputs.iter().enumerate() {
            let record = SettledRecord::Payment {
                txid,
                index: i as u32,
                created: anchor.height + 1,
                bytes: bytes.clone(),
            };
            if let Some((o, _)) = keys
                .recover(&record, None, anchor.network, anchor.genesis)
                .unwrap()
            {
                amounts.push(o.amount);
            }
        }
        assert_eq!(amounts, vec![expected]);
    }
}

#[test]
#[ignore = "requires the installed Android archived-parent replay packet"]
fn verify_archived_checkout_outputs() {
    let dir = PathBuf::from(env::var("BOTHO_REVIEW_CHECKOUT").unwrap());
    let submitted = read(dir.join("android-submit-0.json"));
    let ctx = read(dir.join("wire-context.json"));
    let review = read(dir.join("android-price-at-231.json"));
    let (anchor, records) = funding(&ctx);
    assert_eq!(anchor.height, 232);
    assert_eq!(submitted["params"]["parent"], ctx["parent"]);
    assert_eq!(submitted["params"]["committee"], ctx["committee"]);
    let wire = hex::decode(submitted["params"]["tx_hex"].as_str().unwrap()).unwrap();
    let txid = bth_ct1_archive::transaction_id(&wire);
    let tx_hash = hex::encode(txid);
    assert_eq!(
        submitted["response"]["result"],
        json!({"status":"accepted","txHash":tx_hash})
    );
    let transfer = verify_settled_transfer(anchor, &records, &wire).unwrap();
    let fee = amount(review["fee"].as_str().unwrap());
    let change = amount(review["change"].as_str().unwrap());
    let principal = amount(review["total"].as_str().unwrap()) - fee;
    assert_eq!(principal, 4_000_000_000_000);
    assert_eq!(fee, 568_719_476_736);
    assert_eq!(transfer.fee, fee);
    assert_eq!(transfer.outputs, 2);
    verify_openings(&transfer.encrypted_outputs, txid, anchor, principal, change);
    println!("Verified {tx_hash}, recipient {principal}, fee {fee}, change {change}.");
}
