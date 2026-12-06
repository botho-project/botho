//! Read-only reconciliation of a locally saved CT1 payment.
use anyhow::{ensure, Context, Result};
use bth_address_codec::Network;
use bth_ct1_archive::chain_network;
use bth_ct_certificate::{batch, Committee, DecisionHeader, MAX_CERT};
use serde::{Deserialize, Serialize};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

type Hash = [u8; 32];

#[derive(Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Decision<'a> {
    Finalized {
        header: DecisionHeader,
        certificate: &'a str,
        native_root: Hash,
        batch_bytes: usize,
    },
}

pub(crate) fn finalized(raw: &str) -> Result<Decision<'_>> {
    #[derive(Deserialize)]
    struct Reply<'a> {
        #[serde(borrow)]
        result: Decision<'a>,
    }
    ensure!(
        raw.len() <= 2 * MAX_CERT + 4096,
        "payment decision exceeds limit"
    );
    Ok(serde_json::from_str::<Reply>(raw)?.result)
}

/// Public coordinates of a signed attempt. Keep this receipt and its exact wire
/// together until the certified child has decided the payment.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttemptReceipt {
    pub(crate) network: String,
    pub(crate) wallet: String,
    pub(crate) committee: String,
    pub(crate) parent: String,
    pub(crate) parent_height: String,
    pub(crate) tx_hash: String,
}

pub(crate) fn pinned_committee(network: Network, pin: Hash, json: &str) -> Result<Committee> {
    ensure!(json.len() <= 64 * 1024, "committee exceeds wallet limit");
    let trust = Committee::from_json(json.as_bytes(), chain_network(network))?;
    ensure!(trust.digest == pin, "committee differs from wallet pin");
    Ok(trust)
}

pub(crate) fn verify_attempt(
    trust: &Committee,
    id: Hash,
    parent: Hash,
    height: u64,
    raw: &str,
    stored: &[u8],
) -> Result<(bool, Hash, u64)> {
    let Decision::Finalized {
        header,
        certificate,
        native_root,
        batch_bytes,
    } = finalized(raw)?;
    let child = trust.verify_child(parent, height, &header, certificate)?;
    let included = batch::contains_certified(
        header.tx_root,
        native_root,
        batch_bytes,
        stored,
        id,
        bth_ct1_archive::transaction_id,
    )?;
    Ok((included, child, header.height))
}

/// Read-only recovery. The caller supplies its local wallet identity, committee
/// configuration, and the exact record committed before handing bytes to RPC.
pub fn verify_saved_attempt(
    network: Network,
    wallet: &str,
    receipt_json: &str,
    wire: &[u8],
    committee: &str,
    raw: &str,
    stored: &[u8],
) -> Result<bool> {
    ensure!(receipt_json.len() <= 1024, "payment receipt exceeds limit");
    let receipt: AttemptReceipt = serde_json::from_str(receipt_json)?;
    ensure!(
        receipt.network == network.chain_id() && digest(wallet)? == digest(&receipt.wallet)?,
        "receipt belongs to another wallet or network"
    );
    ensure!(wire.len() <= batch::MAX_TX, "payment exceeds wire limit");
    let id = bth_ct1_archive::transaction_id(wire);
    ensure!(
        id == digest(&receipt.tx_hash)?,
        "saved wire differs from payment receipt"
    );
    let parent = digest(&receipt.parent)?;
    let height = receipt.parent_height.parse()?;
    // Bind the decision lookup to the original network, policy and single
    // inclusion height in the signed wire before accepting even an exclusion.
    bth_ct1_archive::settled_references(
        wire,
        bth_ct1_archive::network_magic(network),
        digest(network.genesis_hash())?,
        parent,
        height,
    )
    .map_err(anyhow::Error::msg)?;
    let trust = pinned_committee(network, digest(&receipt.committee)?, committee)?;
    Ok(verify_attempt(&trust, id, parent, height, raw, stored)?.0)
}

pub(crate) fn digest(value: &str) -> Result<[u8; 32]> {
    let mut hash = [0; 32];
    hex::decode_to_slice(value, &mut hash).context("expected a 32-byte hash")?;
    Ok(hash)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(js_name = verifySavedCt1Attempt)]
pub fn verify_saved_ct1_attempt(
    network: &str,
    wallet: &str,
    receipt: &str,
    wire: &[u8],
    committee: &str,
    decision: &str,
    batch: &[u8],
) -> Result<bool, JsError> {
    let network =
        Network::from_chain_id(network).ok_or_else(|| JsError::new("unknown wallet network"))?;
    verify_saved_attempt(network, wallet, receipt, wire, committee, decision, batch)
        .map_err(|e| JsError::new(&e.to_string()))
}
