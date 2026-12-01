// Shared by the native wallet and bridge consumer acceptance tests.
#[path = "context.rs"]
mod context;
pub use context::ctx;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

pub struct Payment {
    pub address: String,
    pub index: u32,
    pub amount: u64,
    pub memo: Option<[u8; 66]>,
}

pub fn records(payments: &[Payment], browser: bool, workspace: &Path) -> Vec<Vec<u8>> {
    if !browser {
        return payments
            .iter()
            .map(|p| {
                let (address, network) = bth_address_codec::decode_address(&p.address).unwrap();
                assert_eq!(network, bth_address_codec::Network::Testnet);
                bth_ct_opening_reference::seal(&ctx(p.index), &address, p.amount, p.memo, &[])
                    .unwrap()
                    .0
                    .encode()
            })
            .collect();
    }
    let public_requests: Vec<_> = payments
        .iter()
        .map(|p| {
            serde_json::json!({
                "address": p.address, "index": p.index, "amount": p.amount.to_string(),
                "memo": p.memo.map(hex::encode).unwrap_or_default()
            })
        })
        .collect();
    let mut child = Command::new("node")
        .arg(workspace.join("scripts/research/ct-opening/tests/browser-wallet.cjs"))
        .arg(
            std::env::var_os("CT1_BROWSER_DIST")
                .expect("set CT1_BROWSER_DIST to the wasm-bindgen web package"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        input
            .write_all(&serde_json::to_vec(&public_requests).unwrap())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "browser fixture generation failed");
    let wires: Vec<String> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(wires.len(), payments.len());
    wires
        .into_iter()
        .map(|hex| hex::decode(hex).unwrap())
        .collect()
}
