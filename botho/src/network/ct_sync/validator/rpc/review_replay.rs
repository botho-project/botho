//! Independently inspect exact desktop/mobile review terms at archived parents.
use super::*;
use bth_transaction_types::Network;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires an isolated replica at the requested certified parent"]
fn archived_review_parent() {
    let dir = PathBuf::from(env::var_os("BOTHO_REVIEW_REPLAY").unwrap());
    let query: Value = serde_json::from_slice(&fs::read(dir.join("query.json")).unwrap()).unwrap();
    let ledger = ConfidentialLedger::open(&dir.join("replica"), Network::Mainnet).unwrap();
    let state = ledger.state().unwrap();
    let context = funding_context(query, &ledger).unwrap();
    assert_eq!(context["height"], state.height);
    assert_eq!(context["parent"], hex::encode(state.tip_hash));
    fs::write(
        dir.join(format!("context-{}.json", state.height)),
        serde_json::to_vec(&context).unwrap(),
    )
    .unwrap();
    if let Some(wire_path) = env::var_os("BOTHO_REVIEW_WIRE") {
        let wire = fs::read(wire_path).unwrap();
        let refs = bth_ct1_archive::settled_references(
            &wire,
            context["networkMagic"].as_u64().unwrap() as u32,
            hex::decode(context["genesis"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
            state.tip_hash,
            state.height,
        )
        .unwrap();
        let outpoints: Vec<_> = refs
            .iter()
            .map(|(id, index)| json!({"id":hex::encode(id),"index":index}))
            .collect();
        let actual = funding_context(
            json!({"parent":hex::encode(state.tip_hash),"outpoints":outpoints}),
            &ledger,
        )
        .unwrap();
        fs::write(
            dir.join("wire-context.json"),
            serde_json::to_vec(&actual).unwrap(),
        )
        .unwrap();
        let id = bth_ct1_archive::transaction_id(&wire);
        assert_eq!(
            ledger.submit_for_parent(state.tip_hash, wire).unwrap(),
            Some(id)
        );
        println!(
            "verified payment {} at parent {}",
            hex::encode(id),
            state.height
        );
    }
}

#[tokio::test]
#[ignore = "serves an isolated archived ledger for installed-wallet rehearsals"]
async fn serve_archived_wallet() {
    let dir = PathBuf::from(env::var_os("BOTHO_REVIEW_REPLAY").unwrap());
    let ledger = ConfidentialLedger::open(&dir.join("replica"), Network::Mainnet).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    fs::write(
        dir.join("wallet-rpc"),
        listener.local_addr().unwrap().to_string(),
    )
    .unwrap();
    serve(listener, Arc::new(ledger), false).await.unwrap();
}
