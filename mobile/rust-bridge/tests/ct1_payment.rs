//! The native bindings sign only the payment retained by the unlocked wallet.
#![cfg(feature = "ct1-payment")]

use botho_mobile::MobileWallet;
use serde_json::Value;

#[tokio::test]
async fn approval_belongs_to_one_unlocked_session_and_one_payment() {
    let case: Value = serde_json::from_str(include_str!(
        "../../../web/packages/wasm-signer/test/fixtures/ct1-payment-reward.json"
    ))
    .unwrap();
    let wallet = MobileWallet::new();
    let phrase = format!("{}art", "abandon ".repeat(23));
    let prepare = || {
        wallet.prepare_ct1_payment(
            case["request"].to_string(),
            case["context"].to_string(),
            vec![],
        )
    };
    let id = |review: String| {
        serde_json::from_str::<Value>(&review).unwrap()["approvalId"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    assert!(prepare().await.is_err());
    wallet.unlock_with_mnemonic(phrase.clone()).await.unwrap();
    let replaced = id(prepare().await.unwrap());
    let cancelled = id(prepare().await.unwrap());
    assert!(wallet.approve_ct1_payment(replaced).await.is_err());
    wallet.cancel_ct1_payment(cancelled.clone()).await.unwrap();
    assert!(wallet.approve_ct1_payment(cancelled).await.is_err());

    let expired = id(prepare().await.unwrap());
    wallet.lock().await;
    wallet.unlock_with_mnemonic(phrase).await.unwrap();
    assert!(wallet.approve_ct1_payment(expired).await.is_err());
    let review: Value = serde_json::from_str(&prepare().await.unwrap()).unwrap();
    assert_eq!(review["terms"]["recipient"], case["request"]["recipient"]);
    assert_eq!(
        review["terms"]["amountPicocredits"],
        case["request"]["amountPicocredits"]
    );
    assert_eq!(review["terms"]["feePicocredits"], case["expectedFee"]);
    assert_eq!(review["terms"]["changePicocredits"], case["expectedChange"]);
    let id = review["approvalId"].as_str().unwrap().to_owned();
    let (a, b) = tokio::join!(
        wallet.approve_ct1_payment(id.clone()),
        wallet.approve_ct1_payment(id)
    );
    assert!(matches!((a,b), (Ok(wire), Err(_)) | (Err(_), Ok(wire)) if !wire.is_empty()));
}
