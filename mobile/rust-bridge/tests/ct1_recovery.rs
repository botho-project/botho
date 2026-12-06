//! Recover a previously journaled payment in the normal mobile release.
#![cfg(all(feature = "ct1-recovery", not(feature = "mainnet")))]
use botho_mobile::MobileWallet;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn ordinary_build_recovers_original_payment_after_a_partial_page() {
    let committee =
        include_str!("../../../botho-wallet/tests/fixtures/ct1-portable/committee.json");
    let decision: Value = serde_json::from_str(include_str!(
        "../../../botho-wallet/tests/fixtures/ct1-portable/browser-decision.json"
    ))
    .unwrap();
    let batch =
        include_bytes!("../../../botho-wallet/tests/fixtures/ct1-portable/browser-batch.bin");
    let case: Value = serde_json::from_str(include_str!(
        "../../../web/packages/wasm-signer/test/fixtures/ct1-payment-reward.json"
    ))
    .unwrap();
    let request = &case["request"];
    let wire_size = u32::from_le_bytes(batch[4..8].try_into().unwrap()) as usize;
    let wire = &batch[8..8 + wire_size];
    let tx = "925c113748f20c95b4223887b52f8a8a4c2f79dcb9af7f6da54f701628099281";
    let dir = std::env::temp_dir().join(format!(
        "botho-mobile-read-{}",
        hex::encode(rand::random::<[u8; 16]>())
    ));
    std::fs::create_dir(&dir).unwrap();
    let wallet = MobileWallet::with_ct1_recovery(dir.to_str().unwrap().into()).unwrap();
    let addr = wallet
        .unlock_with_mnemonic(format!("{}art", "abandon ".repeat(23)))
        .await
        .unwrap();
    assert!(wallet.latest_ct1_payment().await.unwrap().is_none());
    let account = dir.join(format!("ct1-botho-testnet-{}", addr.spend_public_key));
    let disk = botho_wallet::storage::PrivateJournal::open(&account, false).unwrap();
    let receipt = json!({"network":"botho-testnet","wallet":addr.spend_public_key,"txHash":tx,
        "parent":request["parent"],"parentHeight":request["height"],"committee":request["committee"]});
    disk.write("payment.json", &serde_json::to_vec(&json!({"status":"pending","receipt":receipt,"wire":hex::encode(wire),"committee":committee})).unwrap()).unwrap();
    drop(disk);
    assert!(wallet
        .send_transaction("unused".into(), 1)
        .await
        .unwrap_err()
        .to_string()
        .contains("previous payment attempt needs certified settlement"));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let finalized = json!({"result":decision});
        for (method, reply) in [
            (
                "wallet_getDecisionProof",
                json!({"result":{"status":"pending"}}),
            ),
            ("wallet_getDecisionProof", finalized.clone()),
            (
                "wallet_getDecisionPage",
                json!({"result":hex::encode(&batch[..4])}),
            ),
            ("wallet_getDecisionProof", finalized),
            (
                "wallet_getDecisionPage",
                json!({"result":hex::encode(batch)}),
            ),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut text = Vec::new();
            let mut buffer = [0u8; 1024];
            // Read the small request through the complete JSON object.
            let body = loop {
                let n = stream.read(&mut buffer).await.unwrap();
                assert!(n != 0 && text.len() < 4096);
                text.extend_from_slice(&buffer[..n]);
                if let Some(pos) = text.windows(4).position(|b| b == b"\r\n\r\n") {
                    if let Ok(body) = serde_json::from_slice::<Value>(&text[pos + 4..]) {
                        break body;
                    }
                }
            };
            assert_eq!(body["method"], method);
            let params = &body["params"];
            if method == "wallet_getDecisionProof" {
                assert_eq!(params["parentHeight"], 35);
            } else {
                assert_eq!(params["height"], 36);
                assert_eq!(params["offset"], 0);
            }
            let bytes = reply.to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                bytes.len(),
                bytes
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    assert_eq!(
        wallet
            .refresh_ct1_payment(tx.into(), url.clone())
            .await
            .unwrap(),
        "pending"
    );
    assert!(wallet
        .refresh_ct1_payment(tx.into(), url.clone())
        .await
        .is_err());
    assert_eq!(
        wallet
            .refresh_ct1_payment(tx.into(), url.clone())
            .await
            .unwrap(),
        "confirmed"
    );
    server.await.unwrap();
    assert_eq!(
        wallet.refresh_ct1_payment(tx.into(), url).await.unwrap(),
        "confirmed"
    );
    let saved: Value =
        serde_json::from_slice(&std::fs::read(account.join("payment.json")).unwrap()).unwrap();
    assert_eq!(saved, json!({"status":"confirmed","receipt":receipt}));
    std::fs::remove_dir_all(dir).unwrap();
}
