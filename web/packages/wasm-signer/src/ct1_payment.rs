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
    wallet_funding::{FundingContext, Plan, Selection, REVIEW_BLOCKS},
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeeWindow {
    pub same_fee_through_spend_height: String,
    pub projected_through_spend_height: String,
    pub next_fee_picocredits: Option<String>,
}

mod settlement;
use crate::ct1_recovery::digest;
pub use crate::ct1_recovery::AttemptReceipt;
pub use settlement::Authorization;

pub struct Payment {
    scope: Scope,
    body: PreparedWalletPayment,
    anchor: bth_ct1_archive::LedgerAnchor,
    total_mined: Option<u128>,
}

struct Scope {
    terms: Terms,
    funding: [u8; 32],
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
        let total_mined = context.total_mined.as_deref().map(str::parse).transpose()?;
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
        let keys = FundingKeys::new(phrase, indices)?;
        let (anchor, records, inputs) =
            context.recover(parent, network, &plan, |record, kem, magic, genesis| {
                keys.recover(record, kem, magic, genesis)
            })?;
        ensure!(
            anchor.height == height,
            "funding height differs from reviewed parent"
        );
        let change_address = keys.account.default_subaddress();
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
        let scope = Scope {
            terms,
            funding: body
                .funding_commitment()
                .context("missing funding commitment")?,
            network,
            plan,
            change_address,
            height,
            parent,
            committee,
        };
        Ok(Self {
            scope,
            body,
            anchor,
            total_mined,
        })
    }

    /// How long the current fee and change hold on this fixed funding plan.
    /// The projection is local information and conveys no signing authority.
    pub fn fee_window(&self) -> Result<FeeWindow> {
        let fees = bth_ct1_archive::wallet_funding::review_fees(
            &self.body,
            self.anchor,
            self.total_mined,
        )?;
        let prefix = fees.iter().take_while(|fee| **fee == fees[0]).count();
        Ok(FeeWindow {
            same_fee_through_spend_height: (self.scope.height + prefix as u64).to_string(),
            projected_through_spend_height: (self.scope.height + fees.len() as u64).to_string(),
            next_fee_picocredits: fees
                .get(prefix)
                .and_then(|p| p.map(|(fee, _)| fee.to_string())),
        })
    }

    pub fn terms(&self) -> &Terms {
        &self.scope.terms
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
        self.authorize()
            .sign_at(next, committee_json, decision_responses)
    }

    /// Retain the terms of the customer's single approval. The original signing
    /// witness is discarded and each new attempt requires a freshly prepared
    /// body.
    pub fn authorize(self) -> Authorization {
        Authorization::new(self.scope)
    }

    /// Consumes exactly the payment whose terms were displayed.
    pub fn approve(self) -> Result<Vec<u8>, String> {
        Ok(self.body.sign()?.wire)
    }
}

/// Reuse the unlocked account's derived keys for the entire local funding scan.
pub struct FundingKeys {
    account: QuantumSafeAccountKey,
    legacy: AccountKey,
    indices: Vec<u64>,
}

impl FundingKeys {
    pub fn new(phrase: &str, indices: &[u64]) -> Result<Self> {
        ensure!(
            matches!(phrase.split_whitespace().count(), 12 | 24),
            "expected a 12- or 24-word recovery phrase"
        );
        let mnemonic = Mnemonic::from_phrase(phrase, Language::English)
            .map_err(|_| anyhow!("invalid BIP39 recovery phrase"))?;
        let legacy = QuantumSafeAccountKey::legacy_classical_from_mnemonic(mnemonic.phrase());
        let account = QuantumSafeAccountKey::from_bip39(mnemonic, "");
        let mut indices = indices.to_vec();
        indices.extend([DEFAULT_SUBADDRESS_INDEX, CHANGE_SUBADDRESS_INDEX]);
        indices.sort_unstable();
        indices.dedup();
        Ok(Self {
            account,
            legacy,
            indices,
        })
    }

    pub fn recover(
        &self,
        record: &SettledRecord,
        kem: Option<Vec<u8>>,
        network: u32,
        genesis: [u8; 32],
    ) -> Result<Option<(Opening, RistrettoPrivate)>> {
        recover(
            record,
            kem,
            network,
            genesis,
            &self.account,
            [self.account.classical(), &self.legacy],
            &self.indices,
        )
    }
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
    pub struct Ct1PaymentAuthorization(Authorization);

    #[wasm_bindgen]
    impl Ct1PaymentAuthorization {
        #[wasm_bindgen(js_name = signAt)]
        pub fn sign_at(
            &mut self,
            next: Ct1PreparedPayment,
            committee: &str,
            decisions: Vec<String>,
        ) -> Result<Vec<u8>, JsError> {
            self.0
                .sign_at(next.0, committee, decisions)
                .map_err(|e| JsError::new(&e.to_string()))
        }

        #[wasm_bindgen(js_name = pendingReceipt)]
        pub fn pending_receipt(&self) -> Result<JsValue, JsError> {
            let receipt = self
                .0
                .pending_receipt()
                .map_err(|e| JsError::new(&e.to_string()))?;
            serde_wasm_bindgen::to_value(&receipt).map_err(|e| JsError::new(&e.to_string()))
        }

        /// Returns true for certified inclusion, false for certified exclusion.
        pub fn settle(
            &mut self,
            committee: &str,
            decision: &str,
            batch: &[u8],
        ) -> Result<bool, JsError> {
            self.0
                .settle(committee, decision, batch)
                .map_err(|e| JsError::new(&e.to_string()))
        }
    }

    #[wasm_bindgen]
    impl Ct1PreparedPayment {
        pub fn authorize(self) -> Ct1PaymentAuthorization {
            Ct1PaymentAuthorization(self.0.authorize())
        }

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
