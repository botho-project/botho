//! Recover the mainnet-address supplier payment certified at height 18,114
//! on the private exercise chain. The fixture is reduced to its public proof.
#![cfg(all(feature = "ct1-recovery", feature = "mainnet"))]
use botho_mobile::MobileWallet;
use botho_wallet::storage::PrivateJournal;
use serde_json::{json, Value};

#[tokio::test]
async fn release_wallet_recovers_the_certified_supplier_payment() {
    let case: Value =
        serde_json::from_str(include_str!("fixtures/ct1-mainnet-supplier.json")).unwrap();
    let tx = case["tx"].as_str().unwrap();
    let batch = hex::decode(case["batch"].as_str().unwrap()).unwrap();
    let size = u32::from_le_bytes(batch[4..8].try_into().unwrap()) as usize;
    let dir = std::env::temp_dir().join(format!(
        "botho-app-read-{}",
        hex::encode(rand::random::<[u8; 16]>())
    ));
    std::fs::create_dir(&dir).unwrap();
    let wallet = MobileWallet::with_ct1_recovery(dir.to_str().unwrap().to_owned()).unwrap();
    let phrase =
        "ozone drill grab fiber curtain grace pudding thank cruise elder eight picnic".to_owned();
    let address = wallet.unlock_with_mnemonic(phrase.clone()).await.unwrap();
    // Match the account from the independent signed exercise packet.
    assert_eq!(
        address.spend_public_key,
        "ec193d0f9cc5237102fc0a7c6ae895da97d32b2677b538e1f04429a0ab7d5c25"
    );
    #[cfg(feature = "ct1-payment")]
    assert!(wallet
        .prepare_ct1_payment(String::new(), String::new(), vec![])
        .await
        .unwrap_err()
        .to_string()
        .contains("requires a trusted committee"));
    assert!(address.display.starts_with("botho://2/"));
    assert!(wallet.latest_ct1_payment().await.unwrap().is_none());
    let account = dir.join(format!("ct1-botho-mainnet-{}", address.spend_public_key));
    let receipt = json!({"network":"botho-mainnet","wallet":address.spend_public_key,
        "parent":case["parent"],"parentHeight":case["height"].as_u64().unwrap().to_string(),
        "committee":case["committeePin"],"txHash":tx});
    let pending = json!({"status":"pending","wire":hex::encode(&batch[8..8+size]),
        "committee":case["committee"].to_string(),"receipt":receipt});
    PrivateJournal::open(&account, false)
        .unwrap()
        .write("payment.json", &serde_json::to_vec(&pending).unwrap())
        .unwrap();
    assert!(wallet
        .send_transaction(address.display, 1)
        .await
        .unwrap_err()
        .to_string()
        .contains("previous payment attempt needs certified settlement"));
    wallet.lock().await;
    drop(wallet);
    let reopened = MobileWallet::with_ct1_recovery(dir.to_str().unwrap().to_owned()).unwrap();
    reopened.unlock_with_mnemonic(phrase).await.unwrap();
    let proof = json!({"id":1,"jsonrpc":"2.0","result":case["decision"]}).to_string();
    assert!(reopened
        .recover_ct1_attempt(tx.to_owned(), proof, batch)
        .await
        .unwrap());
    let actual: Value =
        serde_json::from_str(&reopened.latest_ct1_payment().await.unwrap().unwrap()).unwrap();
    assert_eq!(actual, json!({"receipt":receipt,"status":"confirmed"}));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "ct1-payment")]
#[tokio::test]
async fn mainnet_signer_rejects_the_testnet_reward_payment() {
    let case: Value = serde_json::from_str(include_str!(
        "../../../web/packages/wasm-signer/test/fixtures/ct1-payment-reward.json"
    ))
    .unwrap();
    let wallet = MobileWallet::new();
    wallet
        .unlock_with_mnemonic(format!("{}art", "abandon ".repeat(23)))
        .await
        .unwrap();
    let err = wallet
        .prepare_ct1_payment(
            case["request"].to_string(),
            case["context"].to_string(),
            vec![],
        )
        .await
        .unwrap_err();
    assert!(err
        .to_string()
        .contains("recipient belongs to another wallet network"));
}
