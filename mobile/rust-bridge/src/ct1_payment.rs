//! One prepared payment per unlocked session. Locking the wallet or replacing
//! the session drops its pending approval.
use super::{
    ct1_journal::{active, error, Journal, Store},
    MobileResult, MobileWallet, MobileWalletError, WalletSession,
};
use bth_wasm_signer::ct1_payment::{Authorization, Payment};

impl Store {
    fn reviewed(&self, session: &WalletSession) -> MobileResult<Journal> {
        let journal = self.open(session).map_err(error)?;
        journal
            .guard(&session.previous_ct1_attempt)
            .map_err(error)?;
        Ok(journal)
    }

    fn check_committee(&self, supplied: &str) -> MobileResult<()> {
        if supplied.len() > 64 * 1024
            || serde_json::from_str::<serde_json::Value>(supplied).map_err(error)?
                != serde_json::from_str::<serde_json::Value>(self.signing_committee()?)
                    .map_err(error)?
        {
            return Err(error("committee differs from wallet configuration"));
        }
        Ok(())
    }
}

fn sign_recorded(
    journal: &Journal,
    auth: &mut Authorization,
    next: Payment,
    store: &Store,
    decisions: Vec<String>,
) -> MobileResult<(Vec<u8>, String)> {
    let wire = auth
        .sign_at(next, store.signing_committee()?, decisions)
        .map_err(error)?;
    let id = journal
        .publish(
            auth.pending_receipt().map_err(error)?,
            &wire,
            store.signing_committee()?,
        )
        .map_err(error)?;
    Ok((wire, id))
}

fn take_payment(session: &mut WalletSession, approval_id: &str) -> MobileResult<Payment> {
    match &session.payment {
        Some((id, _)) if id == approval_id => {}
        _ => return Err(error("No matching confidential payment approval")),
    }
    Ok(session
        .payment
        .take()
        .ok_or_else(|| error("Missing confidential payment"))?
        .1)
}

fn prepare(
    session: &WalletSession,
    request: &str,
    funding_context: &str,
    subaddresses: &[u64],
) -> MobileResult<Payment> {
    let (_, network) = bth_address_codec::decode_address(&session.address.display)
        .map_err(|_| MobileWalletError::InvalidAddress)?;
    Payment::prepare(
        network,
        &session.mnemonic,
        request,
        funding_context,
        subaddresses,
    )
    .map_err(error)
}

fn authorization<'a>(
    session: &'a mut WalletSession,
    id: &str,
) -> MobileResult<&'a mut bth_wasm_signer::ct1_payment::Authorization> {
    session
        .authorization
        .as_mut()
        .filter(|(expected, _)| expected == id)
        .map(|(_, a)| a)
        .ok_or_else(|| error("No matching confidential payment authorization"))
}

pub(super) fn reviewed(
    session: &mut WalletSession,
    store: Option<&Store>,
    request: &str,
    funding_context: &str,
    subaddresses: &[u64],
) -> MobileResult<(String, String)> {
    if session
        .authorization
        .as_ref()
        .is_some_and(|(_, a)| a.pending())
    {
        return Err(error("Previous payment attempt needs certified settlement"));
    }
    if let Some(store) = store {
        store.signing_committee()?;
        session.previous_ct1_attempt = store
            .open(session)
            .and_then(|j| j.available())
            .map_err(error)?;
    }
    session.authorization = None;
    session.payment = None;
    session.checkout = None;
    let payment = prepare(session, request, funding_context, subaddresses)?;
    let id = hex::encode(rand::random::<[u8; 32]>());
    let window = payment.fee_window().map_err(error)?;
    let review = serde_json::to_string(
        &serde_json::json!({"approvalId": id, "terms": payment.terms(), "feeWindow":window}),
    )
    .map_err(error)?;
    session.payment = Some((id.clone(), payment));
    Ok((id, review))
}

#[uniffi::export]
impl MobileWallet {
    /// Return exact public review terms and a session-local approval ID.
    pub async fn prepare_ct1_payment(
        &self,
        request: String,
        funding_context: String,
        subaddresses: Vec<u64>,
    ) -> MobileResult<String> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        reviewed(
            session,
            self.ct1_store.as_ref(),
            &request,
            &funding_context,
            &subaddresses,
        )
        .map(|(_, review)| review)
    }

    /// Consume the displayed approval. The caller submits the returned bytes
    /// only to the reviewed committee at the reviewed parent.
    pub async fn approve_ct1_payment(&self, approval_id: String) -> MobileResult<Vec<u8>> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        let payment = take_payment(session, &approval_id)?;
        if let Some(store) = &self.ct1_store {
            let journal = store.reviewed(session)?;
            let (wire, receipt) = payment
                .approve_recorded(store.signing_committee()?)
                .map_err(error)?;
            session.previous_ct1_attempt = Some(
                journal
                    .publish(receipt, &wire, store.signing_committee()?)
                    .map_err(error)?,
            );
            return Ok(wire);
        }
        drop(state);
        payment.approve().map_err(error)
    }

    /// Consume the reviewed session handle and sign at the certified parent.
    /// The wallet supplies the refreshed local request and only public ring
    /// records come from RPC.
    pub async fn approve_ct1_payment_at(
        &self,
        approval_id: String,
        request: String,
        funding_context: String,
        subaddresses: Vec<u64>,
        committee_json: String,
        decision_responses: Vec<String>,
    ) -> MobileResult<Vec<u8>> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        let original = take_payment(session, &approval_id)?;
        let next = prepare(session, &request, &funding_context, &subaddresses)?;
        if let Some(store) = &self.ct1_store {
            store.check_committee(&committee_json)?;
            let journal = store.reviewed(session)?;
            let (wire, id) = sign_recorded(
                &journal,
                &mut original.authorize(),
                next,
                store,
                decision_responses,
            )?;
            session.previous_ct1_attempt = Some(id);
            return Ok(wire);
        }
        drop(state);
        original
            .approve_at(next, &committee_json, decision_responses)
            .map_err(error)
    }

    /// Call once on the customer's approval. Only the reviewed terms are kept.
    pub async fn authorize_ct1_payment(&self, approval_id: String) -> MobileResult<()> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        let payment = take_payment(session, &approval_id)?;
        session.authorization = Some((approval_id, payment.authorize()));
        Ok(())
    }

    pub async fn sign_ct1_attempt(
        &self,
        approval_id: String,
        request: String,
        funding_context: String,
        subaddresses: Vec<u64>,
        committee_json: String,
        decision_responses: Vec<String>,
    ) -> MobileResult<Vec<u8>> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        if authorization(session, &approval_id)?.pending() {
            return Err(error("Previous payment attempt needs certified settlement"));
        }
        let next = prepare(session, &request, &funding_context, &subaddresses)?;
        if let Some(store) = &self.ct1_store {
            store.check_committee(&committee_json)?;
            let journal = store.reviewed(session)?;
            let auth = authorization(session, &approval_id)?;
            let result = sign_recorded(&journal, auth, next, store, decision_responses);
            // A failed write may already have renamed the file. Close this
            // authorization and consult the durable record on the next review.
            if result.is_err() && auth.pending() {
                session.authorization = None;
            }
            let (wire, id) = result?;
            session.previous_ct1_attempt = Some(id);
            return Ok(wire);
        }
        authorization(session, &approval_id)?
            .sign_at(next, &committee_json, decision_responses)
            .map_err(error)
    }

    /// Returns true for inclusion, false for exclusion. Errors preserve the
    /// pending attempt.
    pub async fn settle_ct1_attempt(
        &self,
        approval_id: String,
        committee_json: String,
        decision_response: String,
        batch: Vec<u8>,
    ) -> MobileResult<bool> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        if let Some(store) = &self.ct1_store {
            store.check_committee(&committee_json)?;
            let id = authorization(session, &approval_id)?
                .pending_receipt()
                .map_err(error)?
                .tx_hash;
            store
                .open(session)
                .and_then(|j| j.settle(&id, &decision_response, &batch))
                .map_err(error)?;
        }
        authorization(session, &approval_id)?
            .settle(&committee_json, &decision_response, &batch)
            .map_err(error)
    }

    pub async fn cancel_ct1_payment(&self, approval_id: String) -> MobileResult<()> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        if let Ok(auth) = authorization(session, &approval_id) {
            if auth.pending() {
                return Err(error("Previous payment attempt needs certified settlement"));
            }
            session.authorization = None;
        }
        if session
            .payment
            .as_ref()
            .is_some_and(|(id, _)| *id == approval_id)
        {
            session.payment = None;
        }
        Ok(())
    }
}
