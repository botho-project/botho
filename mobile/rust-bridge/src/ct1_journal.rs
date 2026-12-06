//! Serialize approvals across wallet handles and retain the last signed
//! attempt in app-private storage until its exact child block is certified.
use super::{MobileResult, MobileWallet, MobileWalletError, WalletSession};
use anyhow::{ensure, Context, Result};
use botho_wallet::storage::PrivateJournal;
use bth_address_codec::Network;
use bth_wasm_signer::ct1_recovery::{verify_saved_attempt, AttemptReceipt};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const NAME: &str = "payment.json";
const LIMIT: usize = 384 * 1024;

pub(super) fn error(message: impl ToString) -> MobileWalletError {
    MobileWalletError::InternalError {
        message: message.to_string(),
    }
}

pub(super) fn active(session: &mut Option<WalletSession>) -> MobileResult<&mut WalletSession> {
    if session.as_ref().is_some_and(WalletSession::is_expired) {
        *session = None;
        return Err(MobileWalletError::SessionExpired);
    }
    let s = session.as_mut().ok_or(MobileWalletError::WalletLocked)?;
    s.touch();
    Ok(s)
}

pub(super) struct Store {
    root: PathBuf,
    #[cfg(feature = "ct1-payment")]
    committee: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    receipt: AttemptReceipt,
    #[serde(flatten)]
    state: State,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum State {
    Pending { wire: String, committee: String },
    Confirmed,
    Excluded,
}

impl Entry {
    fn status(&self) -> &'static str {
        match &self.state {
            State::Pending { .. } => "pending",
            State::Confirmed => "confirmed",
            State::Excluded => "excluded",
        }
    }

    fn public(&self) -> Result<String> {
        Ok(serde_json::to_string(&serde_json::json!({
            "status": self.status(), "receipt": &self.receipt
        }))?)
    }
}

pub(super) struct Journal {
    disk: PrivateJournal,
    wallet: String,
    network: Network,
}

impl Store {
    #[cfg(feature = "ct1-payment")]
    pub(super) fn signing_committee(&self) -> MobileResult<&str> {
        self.committee
            .as_deref()
            .ok_or_else(|| error("confidential signing requires a trusted committee"))
    }

    pub(super) fn open(&self, session: &WalletSession) -> Result<Journal> {
        let (addr, network) = bth_address_codec::decode_address(&session.address.display)
            .map_err(|_| anyhow::anyhow!("invalid wallet address"))?;
        let wallet = hex::encode(addr.spend_public_key().to_bytes());
        let path = self
            .root
            .join(format!("ct1-{}-{wallet}", network.chain_id()));
        Ok(Journal {
            disk: PrivateJournal::open(&path, true)?,
            wallet,
            network,
        })
    }
}

impl Journal {
    fn check(&self, r: &AttemptReceipt) -> Result<()> {
        ensure!(
            r.network == self.network.chain_id() && r.wallet == self.wallet,
            "receipt belongs to another account"
        );
        for hash in [&r.committee, &r.parent, &r.tx_hash] {
            hex::decode_to_slice(hash, &mut [0u8; 32]).context("invalid payment receipt hash")?;
        }
        r.parent_height.parse::<u64>()?;
        Ok(())
    }

    fn read(&self) -> Result<Option<Entry>> {
        let Some(bytes) = self.disk.read(NAME, LIMIT)? else {
            return Ok(None);
        };
        let entry: Entry = serde_json::from_slice(&bytes)?;
        self.check(&entry.receipt)?;
        Ok(Some(entry))
    }

    fn write(&self, entry: &Entry) -> Result<()> {
        let value = serde_json::to_vec(entry)?;
        ensure!(
            value.len() <= LIMIT,
            "payment receipt exceeds storage limit"
        );
        self.disk.write(NAME, &value)
    }

    pub(super) fn available(&self) -> Result<Option<String>> {
        let previous = self.read()?;
        if let Some(entry) = &previous {
            ensure!(
                !matches!(entry.state, State::Pending { .. }),
                "previous payment attempt needs certified settlement"
            );
        }
        Ok(previous.map(|e| e.receipt.tx_hash))
    }

    #[cfg(feature = "ct1-payment")]
    pub(super) fn guard(&self, previous: &Option<String>) -> Result<()> {
        ensure!(
            self.available()? == *previous,
            "wallet payment changed since review"
        );
        Ok(())
    }

    #[cfg(feature = "ct1-payment")]
    pub(super) fn publish(
        &self,
        receipt: AttemptReceipt,
        wire: &[u8],
        committee: &str,
    ) -> Result<String> {
        self.check(&receipt)?;
        let id = receipt.tx_hash.clone();
        self.write(&Entry {
            receipt,
            state: State::Pending {
                wire: hex::encode(wire),
                committee: committee.to_owned(),
            },
        })?;
        Ok(id)
    }

    pub(super) fn settle(&self, id: &str, decision: &str, batch: &[u8]) -> Result<bool> {
        let mut entry = self.read()?.context("no saved payment attempt")?;
        ensure!(
            entry.receipt.tx_hash == id,
            "saved attempt differs from requested payment"
        );
        match &entry.state {
            State::Pending { wire, committee } => {
                let included = verify_saved_attempt(
                    self.network,
                    &self.wallet,
                    &serde_json::to_string(&entry.receipt)?,
                    &hex::decode(wire)?,
                    committee,
                    decision,
                    batch,
                )?;
                entry.state = if included {
                    State::Confirmed
                } else {
                    State::Excluded
                };
                self.write(&entry)?;
                Ok(included)
            }
            State::Confirmed => Ok(true),
            State::Excluded => Ok(false),
        }
    }
}

impl MobileWallet {
    fn with_receipts(directory: String, _signing_committee: Option<String>) -> MobileResult<Self> {
        let root = PathBuf::from(directory).canonicalize().map_err(error)?;
        if !root.is_dir() {
            return Err(error("expected app data directory"));
        }
        Ok(Self {
            ct1_store: Some(Store {
                root,
                #[cfg(feature = "ct1-payment")]
                committee: _signing_committee,
            }),
            ..Self::new()
        })
    }
}

#[uniffi::export]
impl MobileWallet {
    /// Use the application's permanent, private data directory and trusted
    /// committee configuration. Reopen this directory after each restart.
    #[uniffi::constructor]
    pub fn with_ct1_journal(directory: String, committee_json: String) -> MobileResult<Self> {
        if committee_json.len() > 64 * 1024 {
            return Err(error("committee exceeds wallet limit"));
        }
        serde_json::from_str::<serde_json::Value>(&committee_json).map_err(error)?;
        Self::with_receipts(directory, Some(committee_json))
    }

    /// Open this installation's receipts. The original signing committee is
    /// retained with each pending wire and authenticates its terminal decision.
    #[uniffi::constructor]
    pub fn with_ct1_recovery(directory: String) -> MobileResult<Self> {
        Self::with_receipts(directory, None)
    }

    /// Last payment for the unlocked account. Does not return signed bytes.
    pub async fn latest_ct1_payment(&self) -> MobileResult<Option<String>> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        let store = self
            .ct1_store
            .as_ref()
            .ok_or_else(|| error("wallet has no payment journal"))?;
        store
            .open(session)
            .and_then(|j| j.read())
            .and_then(|e| e.map(|e| e.public()).transpose())
            .map_err(error)
    }

    /// Retrieve the certified decision from the application’s configured wallet
    /// RPC endpoint and refresh one receipt. No wallet file lock is held
    /// across a network request.
    #[uniffi::method(async_runtime = "tokio")]
    pub async fn refresh_ct1_payment(
        &self,
        tx_hash: String,
        wallet_rpc_url: String,
    ) -> MobileResult<String> {
        use serde_json::{json, Value};
        let entry = {
            let mut state = self.session.lock().await;
            let session = active(&mut state)?;
            let store = self
                .ct1_store
                .as_ref()
                .ok_or_else(|| error("wallet has no payment journal"))?;
            let entry = store
                .open(session)
                .and_then(|j| j.read())
                .map_err(error)?
                .ok_or_else(|| error("no saved payment attempt"))?;
            if entry.receipt.tx_hash != tx_hash {
                return Err(error("wallet payment changed"));
            }
            #[cfg(feature = "ct1-payment")]
            let live = session
                .authorization
                .as_ref()
                .is_some_and(|(_, a)| a.pending_receipt().is_ok_and(|r| r.tx_hash == tx_hash));
            #[cfg(not(feature = "ct1-payment"))]
            let live = false;
            if entry.status() != "pending" && !live {
                return Ok(entry.status().into());
            }
            entry.receipt
        };
        let rpc = super::NodeRpc::at_endpoint(wallet_rpc_url);
        let height: u64 = entry.parent_height.parse().map_err(error)?;
        let raw = rpc
            .bounded_response(
                "wallet_getDecisionProof",
                json!({
                    "parent": entry.parent, "committee": entry.committee, "parentHeight": height
                }),
                1024 * 1024,
            )
            .await
            .map_err(error)?;
        let response: Value = serde_json::from_str(&raw).map_err(error)?;
        let proof = &response["result"];
        match proof["status"].as_str() {
            Some("pending") => {
                // An overlapping refresh or account switch could have changed
                // the latest payment while the RPC was in flight.
                let mut state = self.session.lock().await;
                let session = active(&mut state)?;
                let store = self
                    .ct1_store
                    .as_ref()
                    .ok_or_else(|| error("wallet has no payment journal"))?;
                let current = store
                    .open(session)
                    .and_then(|j| j.read())
                    .map_err(error)?
                    .filter(|e| e.receipt.tx_hash == tx_hash)
                    .ok_or_else(|| error("wallet payment changed"))?;
                return Ok(current.status().into());
            }
            Some("finalized") => {}
            _ => return Err(error("invalid payment decision")),
        }
        let bytes = proof["batchBytes"]
            .as_u64()
            .filter(|v| (4..=40 * 1024 * 1024).contains(v))
            .ok_or_else(|| error("invalid payment batch size"))? as usize;
        let child = height
            .checked_add(1)
            .ok_or_else(|| error("payment child height overflows"))?;
        let mut batch = vec![0u8; bytes];
        for (i, dest) in batch.chunks_mut(32768).enumerate() {
            let page = rpc
                .bounded_response(
                    "wallet_getDecisionPage",
                    json!({
                        "committee": entry.committee, "height": child, "offset": i * 32768
                    }),
                    2 * dest.len() + 1024,
                )
                .await
                .map_err(error)?;
            let page: Value = serde_json::from_str(&page).map_err(error)?;
            hex::decode_to_slice(
                page["result"]
                    .as_str()
                    .ok_or_else(|| error("invalid payment page"))?,
                dest,
            )
            .map_err(error)?;
        }
        let included = self.recover_ct1_attempt(tx_hash, raw, batch).await?;
        Ok(if included { "confirmed" } else { "excluded" }.into())
    }

    /// Reconcile the saved payment in a newly unlocked process. Both proof
    /// and batch come from the original parent recorded in latest_ct1_payment.
    pub async fn recover_ct1_attempt(
        &self,
        tx_hash: String,
        decision_response: String,
        batch: Vec<u8>,
    ) -> MobileResult<bool> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        let store = self
            .ct1_store
            .as_ref()
            .ok_or_else(|| error("wallet has no payment journal"))?;
        let journal = store.open(session).map_err(error)?;
        let verdict = journal
            .settle(&tx_hash, &decision_response, &batch)
            .map_err(error)?;
        #[cfg(feature = "ct1-payment")]
        if let Some((_, auth)) = session.authorization.as_mut() {
            if auth.pending_receipt().is_ok_and(|r| r.tx_hash == tx_hash) {
                auth.settle(store.signing_committee()?, &decision_response, &batch)
                    .map_err(error)?;
            }
        }
        Ok(verdict)
    }
}
