//! Prepare an exact CT1 payment locally. Only the prepared body can be signed.
//! The caller obtains the parent and committee from its trusted wallet state
//! and supplies the rings it selected locally, separately from the RPC reply.
use anyhow::{anyhow, ensure, Context as _, Result};
use bip39::{Language, Mnemonic};
use bth_account_keys::{
    AccountKey, PublicAddress, QuantumSafeAccountKey, CHANGE_SUBADDRESS_INDEX,
    DEFAULT_SUBADDRESS_INDEX,
};
use bth_address_codec::Network;
use bth_crypto_keys::{RistrettoPrivate, RistrettoPublic};
use bth_ct1_archive::{
    prepare_wallet_payment,
    wallet_funding::{chain_network, FundingContext, Plan, Selection, REVIEW_BLOCKS},
    PreparedWalletPayment, SettledRecord,
};
use bth_ct_opening_reference::{recover_spend, Opening, Output};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    parent: String,
    height: String,
    committee: String,
    recipient: String,
    amount_picocredits: String,
    max_fee_picocredits: Option<String>,
    rings: Vec<Selection>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Terms {
    recipient: String,
    amount_picocredits: String,
    fee_picocredits: String,
    change_picocredits: String,
    parent: String,
    height: String,
    last_spend_height: String,
    committee: String,
}

pub struct Payment {
    terms: Terms,
    body: PreparedWalletPayment,
    network: Network,
    plan: Plan,
    change_address: PublicAddress,
    height: u64,
    parent: [u8; 32],
    committee: [u8; 32],
}

impl Payment {
    /// Both numeric inputs and displayed monetary amounts stay exact across
    /// the JS and UniFFI boundaries.
    pub fn prepare(
        network: Network,
        phrase: &str,
        request: &str,
        context: &str,
        indices: &[u64],
    ) -> Result<Self> {
        ensure!(
            request.len() <= 256 * 1024 && context.len() <= 4 * 1024 * 1024,
            "funding request exceeds wallet limits"
        );
        let request: Request = serde_json::from_str(request)?;
        let context: FundingContext = serde_json::from_str(context)?;
        let parent = digest(&request.parent)?;
        let committee = digest(&request.committee)?;
        ensure!(
            committee == digest(&context.committee)?,
            "funding committee differs from wallet pin"
        );
        let (recipient, address_network) = bth_address_codec::decode_address(&request.recipient)
            .map_err(|e| anyhow!("invalid receiving address: {e}"))?;
        ensure!(
            address_network == network,
            "recipient belongs to another wallet network"
        );
        let height: u64 = request.height.parse()?;
        let amount: u64 = request.amount_picocredits.parse()?;
        let cap = request
            .max_fee_picocredits
            .as_deref()
            .map(str::parse::<u64>)
            .transpose()?;
        let plan = Plan::new(request.rings)?;
        ensure!(
            matches!(phrase.split_whitespace().count(), 12 | 24),
            "expected a 12- or 24-word recovery phrase"
        );
        let mnemonic = Mnemonic::from_phrase(phrase, Language::English)
            .map_err(|_| anyhow!("invalid BIP39 recovery phrase"))?;
        let legacy = QuantumSafeAccountKey::legacy_classical_from_mnemonic(mnemonic.phrase());
        let account = QuantumSafeAccountKey::from_bip39(mnemonic, "");
        let accounts = [account.classical(), &legacy];
        let mut indices = indices.to_vec();
        indices.extend([DEFAULT_SUBADDRESS_INDEX, CHANGE_SUBADDRESS_INDEX]);
        indices.sort_unstable();
        indices.dedup();
        let (anchor, records, inputs) =
            context.recover(parent, network, &plan, |record, kem, magic, genesis| {
                recover(record, kem, magic, genesis, &account, accounts, &indices)
            })?;
        ensure!(
            anchor.height == height,
            "funding height differs from reviewed parent"
        );
        let change_address = account.default_subaddress();
        let body = prepare_wallet_payment(
            anchor,
            &records,
            inputs,
            &recipient,
            amount,
            &change_address,
        )
        .map_err(anyhow::Error::msg)?;
        ensure!(
            cap.is_none_or(|limit| body.fee() <= limit),
            "confidential fee exceeds wallet maximum"
        );
        let terms = Terms {
            recipient: request.recipient,
            amount_picocredits: amount.to_string(),
            fee_picocredits: body.fee().to_string(),
            change_picocredits: body.change().to_string(),
            parent: hex::encode(parent),
            height: height.to_string(),
            last_spend_height: height
                .checked_add(REVIEW_BLOCKS)
                .context("payment review height overflow")?
                .to_string(),
            committee: request.committee,
        };
        Ok(Self {
            terms,
            body,
            network,
            plan,
            change_address,
            height,
            parent,
            committee,
        })
    }

    pub fn terms(&self) -> &Terms {
        &self.terms
    }

    /// Consume both local preparations. Each supplied certificate signs its
    /// parent, child hash and exact slot. No RPC-supplied header hash is
    /// trusted.
    pub fn approve_at(
        self,
        next: Self,
        committee_json: &str,
        decision_responses: Vec<String>,
    ) -> Result<Vec<u8>> {
        use bth_ct_certificate::{Committee, MAX_CERT};
        let steps = next
            .height
            .checked_sub(self.height)
            .context("payment parent precedes review")?;
        ensure!(steps < REVIEW_BLOCKS, "payment review expired");
        ensure!(
            self.network == next.network && self.committee == next.committee,
            "wallet network or committee changed"
        );
        ensure!(
            self.terms.recipient == next.terms.recipient
                && self.terms.amount_picocredits == next.terms.amount_picocredits
                && self.body.fee() == next.body.fee()
                && self.body.change() == next.body.change()
                && self.change_address == next.change_address,
            "reviewed payment terms changed"
        );
        ensure!(
            self.plan == next.plan && self.body.same_funding_records(&next.body),
            "reviewed funding changed"
        );
        ensure!(
            committee_json.len() <= 64 * 1024,
            "committee exceeds wallet limit"
        );
        ensure!(
            decision_responses.len() == steps as usize,
            "expected one finalized decision per block"
        );
        let committee =
            Committee::from_json(committee_json.as_bytes(), chain_network(self.network))?;
        ensure!(
            committee.digest == self.committee
                && (self.height > committee.anchor_height
                    || (self.height == committee.anchor_height && self.parent == committee.anchor)),
            "review outside pinned committee"
        );
        #[derive(Deserialize)]
        #[serde(tag = "status", rename_all = "camelCase")]
        enum Decision<'a> {
            Finalized {
                header: bth_ct_certificate::DecisionHeader,
                certificate: &'a str,
            },
        }
        #[derive(Deserialize)]
        struct RpcReply<'a> {
            #[serde(borrow)]
            result: Decision<'a>,
        }
        let mut parent = self.parent;
        for (i, response) in decision_responses.iter().enumerate() {
            ensure!(
                response.len() <= 2 * MAX_CERT + 4096,
                "payment decision exceeds limit"
            );
            // JavaScript Number cannot represent every nonce. Read the untouched JSON-RPC
            // body.
            let reply: RpcReply = serde_json::from_str(response)?;
            let Decision::Finalized {
                header,
                certificate,
            } = reply.result;
            parent =
                committee.verify_child(parent, self.height + i as u64, &header, certificate)?;
        }
        ensure!(
            parent == next.parent,
            "payment parent differs from certified chain"
        );
        next.approve().map_err(anyhow::Error::msg)
    }

    /// Consumes exactly the payment whose terms were displayed.
    pub fn approve(self) -> Result<Vec<u8>, String> {
        Ok(self.body.sign()?.wire)
    }
}

fn digest(value: &str) -> Result<[u8; 32]> {
    let mut hash = [0; 32];
    hex::decode_to_slice(value, &mut hash).context("expected a 32-byte hash")?;
    Ok(hash)
}

fn recover(
    record: &SettledRecord,
    ciphertext: Option<Vec<u8>>,
    network: u32,
    genesis: [u8; 32],
    account: &QuantumSafeAccountKey,
    accounts: [&AccountKey; 2],
    indices: &[u64],
) -> Result<Option<(Opening, RistrettoPrivate)>> {
    let kem = account.pq_kem_keypair();
    match record {
        SettledRecord::Reward(r) => {
            let output = bth_transaction_clsag::TxOutput {
                amount: r.amount,
                public_key: r.public_key,
                target_key: r.target_key,
                kem_ciphertext: ciphertext,
                cluster_tags: bth_transaction_types::ClusterTagVector::empty(),
                e_memo: None,
            };
            for a in accounts {
                for &index in indices {
                    if let Some(key) = output.recover_spend_key_for(a, kem, index, 0) {
                        if RistrettoPublic::from(&key).to_bytes() == r.target_key {
                            return Ok(Some((
                                Opening {
                                    amount: r.amount,
                                    blinding: [0; 32],
                                    memo: None,
                                },
                                key,
                            )));
                        }
                    }
                }
            }
        }
        SettledRecord::Payment { index, bytes, .. } => {
            let domain = bth_ct_opening_reference::Context {
                network,
                genesis,
                index: *index,
                bridge_domains: &[],
            };
            let output = Output::decode(bytes, &domain)
                .map_err(|e| anyhow!("invalid confidential output: {e:?}"))?;
            for a in accounts {
                let view = bth_account_keys::ViewAccountKey::from(a);
                let scanner = bth_ct_opening_reference::ViewScanner::new(&view, kem, indices);
                if let Some((index, _)) = scanner
                    .scan(&domain, &output)
                    .map_err(|e| anyhow!("invalid confidential opening: {e:?}"))?
                {
                    return recover_spend(
                        &domain,
                        &output,
                        a.view_private_key(),
                        &a.subaddress_spend_private(index),
                        kem,
                    )
                    .map(Some)
                    .map_err(|e| anyhow!("invalid confidential spend key: {e:?}"));
                }
            }
        }
    }
    Ok(None)
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;
    use wasm_bindgen::prelude::*;
    use zeroize::Zeroizing;

    #[wasm_bindgen]
    pub struct Ct1PreparedPayment(Payment);

    #[wasm_bindgen(js_name = prepareCt1Payment)]
    pub fn prepare_ct1_payment(
        network: &str,
        phrase: String,
        request: &str,
        context: &str,
        subaddresses: &[u64],
    ) -> Result<Ct1PreparedPayment, JsError> {
        let phrase = Zeroizing::new(phrase);
        let network = Network::from_chain_id(network)
            .ok_or_else(|| JsError::new("unknown wallet network"))?;
        Payment::prepare(network, &phrase, request, context, subaddresses)
            .map(Ct1PreparedPayment)
            .map_err(|e| JsError::new(&e.to_string()))
    }

    #[wasm_bindgen]
    impl Ct1PreparedPayment {
        pub fn terms(&self) -> Result<JsValue, JsError> {
            serde_wasm_bindgen::to_value(self.0.terms()).map_err(|e| JsError::new(&e.to_string()))
        }
        #[wasm_bindgen(js_name = approveAt)]
        pub fn approve_at(
            self,
            refreshed: Ct1PreparedPayment,
            committee_json: &str,
            decision_responses: Vec<String>,
        ) -> Result<Vec<u8>, JsError> {
            self.0
                .approve_at(refreshed.0, committee_json, decision_responses)
                .map_err(|e| JsError::new(&e.to_string()))
        }
        pub fn approve(self) -> Result<Vec<u8>, JsError> {
            self.0.approve().map_err(|e| JsError::new(&e))
        }
    }
}
