//! Customer checkout uses local ring selection, a bundled committee and the
//! same account journal as receipt recovery. JavaScript sees only public terms.
use super::{
    ct1_journal::{active, error},
    ct1_payment::reviewed,
    MobileResult, MobileWallet, WALLET_NETWORK,
};
use anyhow::{anyhow, ensure, Context, Result};
use botho_wallet::commands::ct1_send::Node;
use bth_ct1_archive::wallet_funding::{chain_network, Plan, MAX_CHECKOUT_ATTEMPTS, REVIEW_BLOCKS};
use bth_ct_certificate::{Committee, DecisionHeader};
use bth_wasm_signer::ct1_payment::FundingKeys;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

const PROFILE: &str = include_str!(concat!(env!("OUT_DIR"), "/ct-profile.json"));

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    rpc: String,
    committee: Value,
}

pub(super) struct Service {
    node: Node,
    trust: Committee,
    committee: String,
    pin: String,
}

#[derive(Deserialize)]
struct Tip {
    tip: String,
    height: u64,
}

pub(super) struct Draft {
    plan: Plan,
    recipient: String,
    amount: u64,
    original: Tip,
}

impl Service {
    fn open(profile: Profile) -> Result<Self> {
        let node = Node::connect(&profile.rpc, None)?;
        let committee = serde_json::to_string(&profile.committee)?;
        ensure!(
            committee.len() <= 64 * 1024,
            "committee exceeds wallet limit"
        );
        let trust = Committee::from_json(committee.as_bytes(), chain_network(WALLET_NETWORK))?;
        let pin = hex::encode(trust.digest);
        Ok(Self {
            node,
            trust,
            committee,
            pin,
        })
    }

    async fn tip(&self) -> Result<Tip> {
        self.node.call("node_getStatus", json!({})).await
    }

    async fn context(&self, draft: &Draft, tip: &Tip) -> Result<(String, String)> {
        let context: Value = self
            .node
            .call(
                "wallet_getFundingContext",
                json!({"parent":tip.tip, "outpoints":draft.plan.public()}),
            )
            .await?;
        ensure!(
            context["committee"].as_str() == Some(self.pin.as_str()),
            "funding committee differs from wallet configuration"
        );
        let request = json!({"parent":tip.tip,"height":tip.height.to_string(),
            "recipient":draft.recipient,"amountPicocredits":draft.amount.to_string(),
            "committee":self.pin,"rings":draft.plan.rings()});
        Ok((request.to_string(), context.to_string()))
    }

    async fn decisions(&self, original: &Tip, tip: &Tip) -> Result<Vec<String>> {
        let count = tip
            .height
            .checked_sub(original.height)
            .context("validator is behind the reviewed block")?;
        ensure!(
            count < REVIEW_BLOCKS,
            "Payment review expired. Review the current fee."
        );
        let mut parent: [u8; 32] = hex::decode(&original.tip)?
            .try_into()
            .map_err(|_| anyhow!("invalid parent"))?;
        let mut proofs = Vec::new();
        for height in original.height..tip.height {
            let proof: Value = self.node.call("wallet_getDecisionProof",
                json!({"parent":hex::encode(parent),"parentHeight":height,"committee":self.pin})).await?;
            ensure!(
                proof["status"] == "finalized",
                "The reviewed block's decision is pending."
            );
            let header: DecisionHeader = serde_json::from_value(proof["header"].clone())?;
            let cert = proof["certificate"]
                .as_str()
                .context("missing decision certificate")?;
            parent = self.trust.verify_child(parent, height, &header, cert)?;
            proofs.push(json!({"result":proof}).to_string());
        }
        ensure!(
            hex::encode(parent) == tip.tip,
            "validator tip differs from certified history"
        );
        Ok(proofs)
    }
}

impl MobileWallet {
    fn service(&self) -> Result<&Service> {
        self.checkout_service
            .as_ref()
            .context("no confidential payment service configured")
    }

    fn from_profile(directory: String, profile: Profile) -> Result<Self> {
        let service = Service::open(profile)?;
        let mut wallet = Self::with_ct1_journal(directory, service.committee.clone())?;
        wallet.checkout_service = Some(service);
        Ok(wallet)
    }
}

#[uniffi::export]
impl MobileWallet {
    /// Open the installation's journal and its build-selected public service.
    #[uniffi::constructor]
    pub fn for_app(directory: String) -> MobileResult<Self> {
        match serde_json::from_str::<Option<Profile>>(PROFILE).map_err(error)? {
            Some(profile) => Self::from_profile(directory, profile).map_err(error),
            None => Self::with_ct1_recovery(directory),
        }
    }

    pub fn confidential_checkout(&self) -> bool {
        self.checkout_service.is_some()
    }

    pub fn confidential_receipt_endpoint(&self) -> Option<String> {
        self.checkout_service
            .as_ref()
            .map(|s| s.node.endpoint().into())
    }

    /// Select funds on the phone, then display the locally validated price.
    #[uniffi::method(async_runtime = "tokio")]
    pub async fn review_confidential_checkout(
        &self,
        recipient: String,
        amount: u64,
    ) -> MobileResult<String> {
        let service = self.service().map_err(error)?;
        let (_, network) = bth_address_codec::decode_address(&recipient).map_err(error)?;
        if network != WALLET_NETWORK || amount == 0 {
            return Err(error(
                "Enter a positive amount and a recipient on this wallet's network.",
            ));
        }
        let (keys, generation) = {
            let mut state = self.session.lock().await;
            let session = active(&mut state)?;
            let store = self
                .ct1_store
                .as_ref()
                .ok_or_else(|| error("missing payment journal"))?;
            store
                .open(session)
                .and_then(|j| j.available())
                .map_err(error)?;
            (
                FundingKeys::new(&session.mnemonic, &[]).map_err(error)?,
                session.payments.clone(),
            )
        };
        let plan = service
            .node
            .discover_funding(WALLET_NETWORK, amount, None, |r, kem, magic, genesis| {
                Ok(keys
                    .recover(r, kem, magic, genesis)?
                    .map(|(o, k)| (o.amount, k)))
            })
            .await
            .map_err(error)?;
        let mut draft = Draft {
            plan,
            recipient,
            amount,
            original: service.tip().await.map_err(error)?,
        };
        for _ in 0..MAX_CHECKOUT_ATTEMPTS {
            let result = service.context(&draft, &draft.original).await;
            let tip = service.tip().await.map_err(error)?;
            if tip.tip != draft.original.tip {
                draft.original = tip;
                continue;
            }
            let (request, context) = result.map_err(error)?;
            let mut state = self.session.lock().await;
            let session = active(&mut state)?;
            if !Arc::ptr_eq(&session.payments, &generation) {
                return Err(error("Wallet changed during funding discovery."));
            }
            let (id, review) = reviewed(session, self.ct1_store.as_ref(), &request, &context, &[])?;
            session.checkout = Some((id, Arc::new(draft)));
            return Ok(review);
        }
        Err(error(
            "The validator advanced before returning a funding quote.",
        ))
    }

    /// Consume exactly one approval. Retry an excluded wire only after its
    /// certified batch has resolved the saved attempt.
    #[uniffi::method(async_runtime = "tokio")]
    pub async fn submit_confidential_checkout(&self, approval_id: String) -> MobileResult<String> {
        let service = self.service().map_err(error)?;
        let draft = {
            let mut state = self.session.lock().await;
            let session = active(&mut state)?;
            let (id, draft) = session
                .checkout
                .as_ref()
                .ok_or_else(|| error("No payment to approve."))?;
            if id != &approval_id {
                return Err(error("Payment review changed."));
            }
            Arc::clone(draft)
        };
        self.authorize_ct1_payment(approval_id.clone()).await?;
        for _ in 0..MAX_CHECKOUT_ATTEMPTS {
            let tip = service.tip().await.map_err(error)?;
            let proofs = service
                .decisions(&draft.original, &tip)
                .await
                .map_err(error)?;
            let context = service.context(&draft, &tip).await;
            if service.tip().await.map_err(error)?.tip != tip.tip {
                continue;
            }
            let (request, context) = context.map_err(error)?;
            let wire = self
                .sign_ct1_attempt(
                    approval_id.clone(),
                    request,
                    context,
                    vec![],
                    service.committee.clone(),
                    proofs,
                )
                .await?;
            let id = hex::encode(bth_ct1_archive::transaction_id(&wire));
            // An ambiguous acknowledgement can still mean the validator accepted
            // the wire. The durable record governs both success and retry.
            let acknowledgement = service
                .node
                .call::<Value>(
                    "wallet_submitAtParent",
                    json!({"parent":tip.tip,"committee":service.pin,"tx_hex":hex::encode(wire)}),
                )
                .await;
            if let Ok(response) = acknowledgement {
                if response["status"] == "accepted"
                    && response["txHash"].as_str() != Some(id.as_str())
                {
                    return Err(error(
                        "Validator returned a different payment hash. Check the saved payment.",
                    ));
                }
            }
            let mut status = "pending".to_string();
            for _ in 0..12 {
                match self
                    .refresh_ct1_payment(id.clone(), service.node.endpoint().to_string())
                    .await
                {
                    Ok(next) => status = next,
                    Err(_) => break,
                }
                if status != "pending" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            if status != "excluded" {
                return Ok(json!({"txHash":id,"status":status}).to_string());
            }
        }
        Err(error(
            "The payment was excluded throughout its approval window.",
        ))
    }
}
