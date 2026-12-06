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

#[tokio::test]
async fn one_review_signs_once_after_a_certified_block() {
    let case: Value = serde_json::from_str(include_str!(
        "../../../web/packages/wasm-signer/test/fixtures/ct1-payment-reward.json"
    ))
    .unwrap();
    let decision =
        include_str!("../../../botho-wallet/tests/fixtures/ct1-portable/browser-decision.json");
    let committee =
        include_str!("../../../botho-wallet/tests/fixtures/ct1-portable/committee.json");
    let wallet = MobileWallet::new();
    wallet
        .unlock_with_mnemonic(format!("{}art", "abandon ".repeat(23)))
        .await
        .unwrap();
    let review: Value = serde_json::from_str(
        &wallet
            .prepare_ct1_payment(
                case["request"].to_string(),
                case["context"].to_string(),
                vec![],
            )
            .await
            .unwrap(),
    )
    .unwrap();
    let id = review["approvalId"].as_str().unwrap().to_owned();
    let mut request = case["request"].clone();
    let mut context = case["context"].clone();
    let parent = "3c01b34b25908ef8cca870470e27e91c1cbb91426d1f35a861aa2187e950efbb";
    request["height"] = "36".into();
    request["parent"] = parent.into();
    context["height"] = 36.into();
    context["parent"] = parent.into();
    context["grossIssuance"] = "1800000000000000".into();
    let responses = vec![format!(r#"{{"id":1,"jsonrpc":"2.0","result":{decision}}}"#)];
    let wire = wallet
        .approve_ct1_payment_at(
            id.clone(),
            request.to_string(),
            context.to_string(),
            vec![],
            committee.into(),
            responses,
        )
        .await
        .unwrap();
    assert!(!wire.is_empty());
    assert!(wallet.approve_ct1_payment(id).await.is_err());
}

#[tokio::test]
async fn pending_attempt_survives_uncertainty_and_retry_needs_certified_absence() {
    let mut case: Value = serde_json::from_str(include_str!(
        "../../../web/packages/wasm-signer/test/fixtures/ct1-payment-reward.json"
    ))
    .unwrap();
    let ring = &case["request"]["rings"][0];
    case["request"]["rings"][0]["spend"] = ring["ring"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| **o != ring["spend"])
        .unwrap()
        .clone();
    let decision =
        include_str!("../../../botho-wallet/tests/fixtures/ct1-portable/browser-decision.json");
    let committee =
        include_str!("../../../botho-wallet/tests/fixtures/ct1-portable/committee.json");
    let batch =
        include_bytes!("../../../botho-wallet/tests/fixtures/ct1-portable/browser-batch.bin");
    let reply = format!(r#"{{"jsonrpc":"2.0","id":1,"result":{decision}}}"#);
    let wallet = MobileWallet::new();
    wallet
        .unlock_with_mnemonic(format!("{}art", "abandon ".repeat(23)))
        .await
        .unwrap();
    let q = case["request"].to_string();
    let c = case["context"].to_string();
    let review: Value = serde_json::from_str(
        &wallet
            .prepare_ct1_payment(q.clone(), c.clone(), vec![])
            .await
            .unwrap(),
    )
    .unwrap();
    let id = review["approvalId"].as_str().unwrap().to_owned();
    wallet.authorize_ct1_payment(id.clone()).await.unwrap();
    let first = wallet
        .sign_ct1_attempt(
            id.clone(),
            q.clone(),
            c.clone(),
            vec![],
            committee.into(),
            vec![],
        )
        .await
        .unwrap();
    assert!(!first.is_empty());
    assert!(wallet.cancel_ct1_payment(id.clone()).await.is_err());
    assert!(wallet.prepare_ct1_payment(q, c, vec![]).await.is_err());
    assert!(wallet
        .settle_ct1_attempt(id.clone(), committee.into(), reply.clone(), vec![0; 4])
        .await
        .is_err());
    assert!(!wallet
        .settle_ct1_attempt(id.clone(), committee.into(), reply.clone(), batch.to_vec())
        .await
        .unwrap());
    let parent = "3c01b34b25908ef8cca870470e27e91c1cbb91426d1f35a861aa2187e950efbb";
    case["request"]["parent"] = parent.into();
    case["request"]["height"] = "36".into();
    case["context"]["parent"] = parent.into();
    case["context"]["height"] = 36.into();
    case["context"]["grossIssuance"] = "1800000000000000".into();
    let sign = || {
        wallet.sign_ct1_attempt(
            id.clone(),
            case["request"].to_string(),
            case["context"].to_string(),
            vec![],
            committee.into(),
            vec![reply.clone()],
        )
    };
    let (a, b) = tokio::join!(sign(), sign());
    assert!(
        matches!((a,b),(Ok(wire),Err(_))|(Err(_),Ok(wire)) if !wire.is_empty() && wire != first)
    );
}
