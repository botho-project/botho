use super::*;
use bth_account_keys::{AccountKey, ViewAccountKey};
use bth_address_codec::Network;
use bth_ct_opening_reference::{Output, ViewScanner};
use bth_transaction_clsag::MemoPayload;
use rand_core::SeedableRng;
use sha2::{Digest, Sha256};
use std::path::Path;

#[path = "../../../../../../scripts/research/ct-opening/tests/support/wallet_records.rs"]
mod wallet_records;
use wallet_records::{ctx, records, Payment};

fn reserve_keys() -> ReserveKeys {
    let dir = tempfile::tempdir().unwrap();
    let mut rng = rand::rngs::StdRng::from_seed([0x47; 32]);
    let account = AccountKey::random(&mut rng);
    let view = dir.path().join("view");
    let spend = dir.path().join("spend");
    let pq = dir.path().join("pq");
    std::fs::write(&view, hex::encode(account.view_private_key().to_bytes())).unwrap();
    std::fs::write(&spend, hex::encode(account.spend_private_key().to_bytes())).unwrap();
    std::fs::write(&pq, hex::encode([0x73; 64])).unwrap();
    ReserveKeys::load(view.to_str(), spend.to_str(), pq.to_str())
        .unwrap()
        .unwrap()
}

async fn check_order_receipts(browser: bool) {
    let (watcher, db) = setup(0);
    let reserve = reserve_keys();
    let address = reserve.public_address_uri(Network::Testnet).unwrap();
    let view = ViewAccountKey::from(reserve.account());
    let scanner = ViewScanner::new(&view, reserve.kem_keypair().unwrap(), &[0]);
    let order = awaiting_order(&db, 1_000_000_000_000);
    let pending = awaiting_order(&db, 2_000_000_000_000);
    let mut other_kind = MemoPayload::unused();
    other_kind.data[..2].copy_from_slice(&[1, 0]);
    let mut unknown = [0x76; 64];
    unknown[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let memos = [
        Some(MemoPayload::destination_bytes(&order.memo.unwrap()).data),
        Some(other_kind.data),
        None,
        Some(MemoPayload::destination_bytes(&unknown).data),
    ];
    let payments: Vec<_> = memos
        .into_iter()
        .enumerate()
        .map(|(i, memo)| Payment {
            address: address.clone(),
            index: i as u32,
            amount: order.amount,
            memo,
        })
        .collect();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let wires = records(&payments, browser, &root);
    let mut deposits = Vec::new();
    for (p, wire) in payments.iter().zip(wires) {
        let context = ctx(p.index);
        let output = Output::decode(&wire, &context).unwrap();
        let (index, opening) = scanner.scan(&context, &output).unwrap().unwrap();
        assert_eq!(index, 0);
        assert_eq!(opening.amount, p.amount);
        assert!(opening.memo == p.memo);
        assert!(output.tags().is_empty());
        // The local transport identifies each fixture delivery by its record digest.
        deposits.push(BthDeposit {
            tx_hash: hex::encode(Sha256::digest(wire)),
            amount: opening.amount,
            memo: opening.destination_memo().copied(),
            cluster_factor: FACTOR_SCALE,
        });
    }
    let confirmed = deposits[0].tx_hash.clone();
    let chain = MockBthClient::new();
    chain.push_block(deposits.clone());
    watcher.scan_once(&chain).await.unwrap();
    chain.push_block(deposits);
    watcher.scan_once(&chain).await.unwrap();

    let stored = db.get_order(&order.id).unwrap().unwrap();
    assert_eq!(stored.status, OrderStatus::DepositConfirmed);
    assert_eq!(stored.source_tx.as_deref(), Some(confirmed.as_str()));
    assert_eq!(stored.amount, order.amount);
    assert_eq!(
        db.get_order(&pending.id).unwrap().unwrap().status,
        OrderStatus::AwaitingDeposit
    );
    assert_eq!(db.count_audit_action("deposit_confirmed").unwrap(), 1);
    assert_eq!(db.count_audit_action("deposit_unmatched").unwrap(), 4);
    assert_eq!(db.count_audit_action("deposit_unknown_order").unwrap(), 2);
}

#[tokio::test]
async fn bridge_matches_opened_ordinary_records() {
    check_order_receipts(false).await;
}

#[tokio::test]
#[ignore = "requires the CT1 web_vectors WASM package and Chromium"]
async fn bridge_matches_opened_browser_records() {
    check_order_receipts(true).await;
}
