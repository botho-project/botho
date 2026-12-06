//! Reprice the original Android ring on each certified parent and exercise
//! exact-fee approval with the native signing and recovery entry points.
#![cfg(all(feature = "ct1-payment", feature = "mainnet"))]

use botho_mobile::MobileWallet;
use bth_address_codec::Network;
use bth_cluster_tax::monetary::mainnet_policy_mirror;
use bth_ct1_archive::{
    wallet_funding::REVIEW_BLOCKS, wallet_input_charge, wallet_quote, LedgerAnchor,
    ORIGIN_EPOCH_BLOCKS,
};
use bth_ct_certificate::{Committee, DecisionHeader};
use serde_json::{json, Value};
use std::{env, fs, path::PathBuf};

const AMOUNT: u64 = 4_000_000_000_000;
const FIRST_FEE: u64 = 551_539_607_552;
const NEXT_FEE: u64 = 568_719_476_736;

fn number(value: &Value) -> u64 {
    value.as_str().unwrap().parse().unwrap()
}

fn context(case: &Value, i: usize) -> Value {
    let mut c = case["parents"][i]["context"].clone();
    c["records"] = case["records"].clone();
    c
}

fn request(case: &Value, i: usize, spend: usize) -> Value {
    let c = &case["parents"][i]["context"];
    let ring: Vec<_> = case["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| json!({"id":r["id"], "index":r["index"]}))
        .collect();
    json!({"committee":c["committee"], "parent":c["parent"], "height":c["height"].to_string(),
        "amountPicocredits":case["amount"], "recipient":case["recipient"],
        "rings":[{"spend":ring[spend], "ring":ring}]})
}

/// The fixture contains one ring of equal-valued mining outputs. The owner of
/// each position therefore gets the same arithmetic. Production preparation
/// below independently opens an actual owned position and seals both outputs.
fn project(case: &Value, start: usize) -> Vec<(u64, u64)> {
    let row = &case["parents"][start];
    let ctx = &row["context"];
    let records = case["records"].as_array().unwrap();
    assert_eq!(records.len(), 20);
    let value = number(&records[0]["amount"]);
    assert!(records
        .iter()
        .all(|r| r["kind"] == "reward" && number(&r["amount"]) == value));
    let first = records
        .iter()
        .map(|r| r["createdAt"].as_u64().unwrap())
        .min()
        .unwrap();
    let mut anchor = LedgerAnchor {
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
    let mut mined: u128 = row["totalMined"].as_str().unwrap().parse().unwrap();
    let policy = mainnet_policy_mirror();
    (0..REVIEW_BLOCKS)
        .map(|_| {
            let fee = wallet_input_charge(anchor, value, 1_000_000, first).unwrap();
            let price = wallet_quote(value.into(), AMOUNT, 1, fee.into()).unwrap();
            anchor.height += 1;
            let reward = u128::from(policy.block_reward_at(anchor.height, mined));
            mined += reward;
            if anchor.height / ORIGIN_EPOCH_BLOCKS == anchor.epoch {
                anchor.gross_issuance += reward;
            }
            price
        })
        .collect()
}

fn verify_history(case: &Value) {
    let trust = Committee::from_json(
        case["committee"].to_string().as_bytes(),
        bth_ct1_archive::chain_network(Network::Mainnet),
    )
    .unwrap();
    let parents = case["parents"].as_array().unwrap();
    assert_eq!(parents.len(), 11);
    assert_eq!(
        parents[0]["context"]["parent"],
        "089cd52ed83e9025cc548e8e7a6e2371eeee6bd0009d1aafa8f91717c6f77800"
    );
    for pair in parents.windows(2) {
        let here = &pair[0]["context"];
        let proof = &pair[0]["decision"]["result"];
        let header: DecisionHeader = serde_json::from_value(proof["header"].clone()).unwrap();
        let hash = hex::decode(here["parent"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let child = trust
            .verify_child(
                hash,
                here["height"].as_u64().unwrap(),
                &header,
                proof["certificate"].as_str().unwrap(),
            )
            .unwrap();
        assert_eq!(hex::encode(child), pair[1]["context"]["parent"]);
    }
    assert_eq!(
        parents.last().unwrap()["context"]["parent"],
        "f89cafd7f0ea3ba11547d6eab01db72d25fd22453fa7355d29a0d5071dd74345"
    );
}

#[tokio::test]
async fn review_original_android_ring_on_certified_descendants() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ct1-android-review-window.json");
    let case: Value = serde_json::from_slice(&fs::read(fixture).unwrap()).unwrap();
    verify_history(&case);
    assert_eq!(number(&case["amount"]), AMOUNT);
    let predictions: Vec<_> = (0..=3).map(|i| project(&case, i)).collect();
    assert_eq!(predictions[0][0].0, FIRST_FEE);
    assert!(predictions[0][1..].iter().all(|p| p.0 == NEXT_FEE));
    assert!(predictions[1].iter().all(|p| *p == predictions[1][0]));

    let dir = env::temp_dir().join(format!(
        "botho-review-window-{}",
        hex::encode(rand::random::<[u8; 16]>())
    ));
    fs::create_dir(&dir).unwrap();
    let committee = case["committee"].to_string();
    let vectors: Value =
        serde_json::from_str(include_str!("../../../core/tests/slip10_mnemonic.json")).unwrap();
    let phrase = vectors[24]["phrase"].as_str().unwrap();
    let wallet =
        MobileWallet::with_ct1_journal(dir.to_str().unwrap().to_owned(), committee.clone())
            .unwrap();
    wallet
        .unlock_with_mnemonic(phrase.to_owned())
        .await
        .unwrap();

    for i in 0..case["parents"].as_array().unwrap().len() {
        let review = wallet
            .prepare_ct1_payment(
                request(&case, i, 0).to_string(),
                context(&case, i).to_string(),
                vec![],
            )
            .await
            .unwrap();
        let review: Value = serde_json::from_str(&review).unwrap();
        if i < predictions.len() {
            let expected = &predictions[i];
            let prefix = expected.iter().take_while(|p| **p == expected[0]).count();
            assert_eq!(
                number(&review["feeWindow"]["sameFeeThroughSpendHeight"]),
                230 + (i + prefix) as u64
            );
            assert_eq!(
                number(&review["feeWindow"]["projectedThroughSpendHeight"]),
                230 + i as u64 + REVIEW_BLOCKS
            );
            let next = expected.get(prefix).map(|p| p.0.to_string());
            assert_eq!(review["feeWindow"]["nextFeePicocredits"], json!(next));
        }
        let terms = &review["terms"];
        let observed = (
            number(&terms["feePicocredits"]),
            number(&terms["changePicocredits"]),
        );
        for (start, window) in predictions.iter().enumerate() {
            if let Some(projected) = i.checked_sub(start).and_then(|idx| window.get(idx)) {
                assert_eq!(observed, *projected);
            }
        }
        wallet
            .cancel_ct1_payment(review["approvalId"].as_str().unwrap().to_owned())
            .await
            .unwrap();
    }
    // A funding cap filters an offer. Even a cap covering both prices cannot
    // extend the existing exact approval to a different fee.
    let approve = |i, cap: u64| {
        let mut req = request(&case, i, 0);
        req["maxFeePicocredits"] = json!(cap.to_string());
        wallet.prepare_ct1_payment(req.to_string(), context(&case, i).to_string(), vec![])
    };
    assert!(approve(2, NEXT_FEE - 1)
        .await
        .unwrap_err()
        .to_string()
        .contains("maximum"));
    let first: Value = serde_json::from_str(&approve(0, NEXT_FEE).await.unwrap()).unwrap();
    let id = first["approvalId"].as_str().unwrap().to_owned();
    wallet.authorize_ct1_payment(id.clone()).await.unwrap();
    let proofs = |start: usize, end: usize| {
        (start..end)
            .map(|i| case["parents"][i]["decision"].to_string())
            .collect::<Vec<_>>()
    };
    let sign = |id, i, start| {
        wallet.sign_ct1_attempt(
            id,
            request(&case, i, 0).to_string(),
            context(&case, i).to_string(),
            vec![],
            committee.clone(),
            proofs(start, i),
        )
    };
    assert!(sign(id, 2, 0)
        .await
        .unwrap_err()
        .to_string()
        .contains("terms changed"));
    assert!(wallet.latest_ct1_payment().await.unwrap().is_none());

    let stable: Value = serde_json::from_str(&approve(1, NEXT_FEE).await.unwrap()).unwrap();
    assert_eq!(number(&stable["terms"]["feePicocredits"]), NEXT_FEE);
    let id = stable["approvalId"].as_str().unwrap().to_owned();
    wallet.authorize_ct1_payment(id.clone()).await.unwrap();
    let wire = sign(id.clone(), 2, 1).await.unwrap();
    let hash = hex::encode(bth_ct1_archive::transaction_id(&wire));
    assert!(sign(id, 2, 1)
        .await
        .unwrap_err()
        .to_string()
        .contains("settlement"));
    if let Some(output) = env::var_os("BOTHO_REVIEW_WIRE") {
        fs::write(PathBuf::from(output), &wire).unwrap();
    }
    wallet.lock().await;
    drop(wallet);
    let reopened = MobileWallet::with_ct1_recovery(dir.to_str().unwrap().to_owned()).unwrap();
    reopened
        .unlock_with_mnemonic(phrase.to_owned())
        .await
        .unwrap();
    let saved: Value =
        serde_json::from_str(&reopened.latest_ct1_payment().await.unwrap().unwrap()).unwrap();
    assert_eq!(saved["status"], "pending");
    assert_eq!(saved["receipt"]["txHash"], hash);
    assert_eq!(
        saved["receipt"]["parent"],
        case["parents"][2]["context"]["parent"]
    );
    // The old certified block contained no payment. It can prove exclusion
    // of our new offline wire and close its journal without any new vote.
    assert_eq!(case["parents"][2]["decision"]["result"]["batchBytes"], 4);
    assert!(!reopened
        .recover_ct1_attempt(hash, case["parents"][2]["decision"].to_string(), vec![0; 4])
        .await
        .unwrap());
    let saved: Value =
        serde_json::from_str(&reopened.latest_ct1_payment().await.unwrap().unwrap()).unwrap();
    assert_eq!(saved["status"], "excluded");
    drop(reopened);
    fs::remove_dir_all(dir).unwrap();
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/ct1-android-review-window.json")).unwrap()
}

fn prepare(
    request: &Value,
    context: &Value,
) -> anyhow::Result<bth_wasm_signer::ct1_payment::Payment> {
    let vectors: Value =
        serde_json::from_str(include_str!("../../../core/tests/slip10_mnemonic.json")).unwrap();
    bth_wasm_signer::ct1_payment::Payment::prepare(
        Network::Mainnet,
        vectors[24]["phrase"].as_str().unwrap(),
        &request.to_string(),
        &context.to_string(),
        &[],
    )
}

#[test]
fn sign_the_same_price_after_nine_certified_blocks_of_review() {
    let case = fixture();
    let funding = |i| prepare(&request(&case, i, 0), &context(&case, i)).unwrap();
    let mut approved = funding(1).authorize();
    let decisions = (1..10)
        .map(|i| case["parents"][i]["decision"].to_string())
        .collect();
    let wire = approved
        .sign_at(funding(10), &case["committee"].to_string(), decisions)
        .unwrap();
    assert!(!wire.is_empty());
    assert!(approved.pending());
}

// Shift the public training outputs to a modeled origin. Derive each future
// parent balance independently from the policy's cumulative issuance
// checkpoints.
#[test]
fn origins_halvings_and_old_node_tail_coverage() {
    let case = fixture();
    let policy = mainnet_policy_mirror();
    let epoch = ORIGIN_EPOCH_BLOCKS;
    let halving = policy.halving_interval;
    let tail = policy.tail_emission_start_height();
    for (origin, start) in [
        (0, epoch - 3),
        (halving - epoch, halving - 3),
        (halving, halving + 230),
        (tail, tail + 230),
        (tail, tail + epoch - 1),
    ] {
        let before = policy.cumulative_issuance_at(origin.saturating_sub(1));
        let last = origin + epoch - 1;
        let mut old = context(&case, 0);
        old["originEpoch"] = json!(origin / epoch);
        for record in old["records"].as_array_mut().unwrap() {
            record["createdAt"] = json!(record["createdAt"].as_u64().unwrap() + origin);
        }
        let mut req = request(&case, 0, 0);
        let mut prices = vec![];
        let mut first_windows = vec![];
        for i in 0..REVIEW_BLOCKS {
            let height = start + i;
            req["height"] = json!(height.to_string());
            old["height"] = json!(height);
            let issued = policy.cumulative_issuance_at(height.min(last)) - before;
            old["grossIssuance"] = json!(issued.to_string());
            let mut modern = old.clone();
            modern["totalMined"] = json!(policy.cumulative_issuance_at(height).to_string());
            let payment = prepare(&req, &modern).unwrap();
            let terms = serde_json::to_value(payment.terms()).unwrap();
            prices.push((
                number(&terms["feePicocredits"]),
                number(&terms["changePicocredits"]),
            ));
            if i == 0 {
                first_windows.push((payment.fee_window().unwrap(), REVIEW_BLOCKS));
                let old_coverage = if height + 1 >= tail && height < last {
                    1
                } else {
                    REVIEW_BLOCKS
                };
                first_windows.push((
                    prepare(&req, &old).unwrap().fee_window().unwrap(),
                    old_coverage,
                ));
            }
        }
        for (w, count) in first_windows {
            let observed = &prices[..count as usize];
            let prefix = observed.iter().take_while(|p| **p == observed[0]).count();
            assert_eq!(
                w.projected_through_spend_height,
                (start + count).to_string()
            );
            assert_eq!(
                w.same_fee_through_spend_height,
                (start + prefix as u64).to_string()
            );
            assert_eq!(
                w.next_fee_picocredits,
                observed.get(prefix).map(|p| p.0.to_string())
            );
        }
    }
}

#[test]
fn one_output_payment_becomes_unfundable() {
    let case = fixture();
    let mut req = request(&case, 0, 0);
    let exact_fee = FIRST_FEE - 250_000_000_000;
    req["amountPicocredits"] =
        json!((number(&case["records"][0]["amount"]) - exact_fee).to_string());
    let payment = prepare(&req, &context(&case, 0)).unwrap();
    let terms = serde_json::to_value(payment.terms()).unwrap();
    assert_eq!(number(&terms["feePicocredits"]), exact_fee);
    assert_eq!(number(&terms["changePicocredits"]), 0);
    let w = payment.fee_window().unwrap();
    assert_eq!(w.same_fee_through_spend_height, "231");
    assert_eq!(
        w.projected_through_spend_height,
        (230 + REVIEW_BLOCKS).to_string()
    );
    assert!(w.next_fee_picocredits.is_none());
    let ctx = context(&case, 1);
    req["height"] = json!(ctx["height"].to_string());
    req["parent"] = ctx["parent"].clone();
    let err = prepare(&req, &ctx)
        .err()
        .expect("next parent cannot fund amount");
    assert!(err.to_string().contains("insufficient"), "{err}");
}

#[test]
fn two_returning_receipts_from_a_closed_epoch() {
    let archive = include_bytes!(
        "../../../web/packages/wasm-signer/test/fixtures/ct1-payment-receipts.json.gz"
    );
    let fixture: Value =
        serde_json::from_reader(flate2::read::GzDecoder::new(&archive[..])).unwrap();
    let mut req = fixture["request"].clone();
    let mut ctx = fixture["context"].clone();
    assert_eq!(req["rings"].as_array().unwrap().len(), 2);
    let height = ctx["height"].as_u64().unwrap();
    assert!(height / ORIGIN_EPOCH_BLOCKS > ctx["originEpoch"].as_u64().unwrap());
    let payment = prepare(&req, &ctx).unwrap();
    let w = payment.fee_window().unwrap();
    assert_eq!(
        w.same_fee_through_spend_height,
        (height + REVIEW_BLOCKS).to_string()
    );
    assert_eq!(
        w.projected_through_spend_height,
        w.same_fee_through_spend_height
    );
    assert!(w.next_fee_picocredits.is_none());
    for h in height..height + REVIEW_BLOCKS {
        req["height"] = json!(h.to_string());
        ctx["height"] = json!(h);
        let repriced = prepare(&req, &ctx).unwrap();
        let terms = serde_json::to_value(repriced.terms()).unwrap();
        assert_eq!(terms["feePicocredits"], fixture["expectedFee"]);
        assert_eq!(terms["changePicocredits"], fixture["expectedChange"]);
    }
}
