//! One prepared payment per unlocked session. Locking the wallet or replacing
//! the session drops its pending approval.
use super::{MobileResult, MobileWallet, MobileWalletError, WalletSession};
use bth_wasm_signer::ct1_payment::Payment;

fn error(message: impl ToString) -> MobileWalletError {
    MobileWalletError::InternalError {
        message: message.to_string(),
    }
}

fn active(session: &mut Option<WalletSession>) -> MobileResult<&mut WalletSession> {
    if session.as_ref().is_some_and(WalletSession::is_expired) {
        *session = None;
        return Err(MobileWalletError::SessionExpired);
    }
    let s = session.as_mut().ok_or(MobileWalletError::WalletLocked)?;
    s.touch();
    Ok(s)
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
        session.payment = None;
        let (_, network) = bth_address_codec::decode_address(&session.address.display)
            .map_err(|_| MobileWalletError::InvalidAddress)?;
        let payment = Payment::prepare(
            network,
            &session.mnemonic,
            &request,
            &funding_context,
            &subaddresses,
        )
        .map_err(error)?;
        let id = hex::encode(rand::random::<[u8; 32]>());
        let review =
            serde_json::to_string(&serde_json::json!({"approvalId": id, "terms": payment.terms()}))
                .map_err(error)?;
        session.payment = Some((id, payment));
        Ok(review)
    }

    /// Consume the displayed approval. The caller submits the returned bytes
    /// only to the reviewed committee at the reviewed parent.
    pub async fn approve_ct1_payment(&self, approval_id: String) -> MobileResult<Vec<u8>> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
        let payment = take_payment(session, &approval_id)?;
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
        let (_, network) = bth_address_codec::decode_address(&session.address.display)
            .map_err(|_| MobileWalletError::InvalidAddress)?;
        let next = Payment::prepare(
            network,
            &session.mnemonic,
            &request,
            &funding_context,
            &subaddresses,
        )
        .map_err(error)?;
        drop(state);
        original
            .approve_at(next, &committee_json, decision_responses)
            .map_err(error)
    }

    pub async fn cancel_ct1_payment(&self, approval_id: String) -> MobileResult<()> {
        let mut state = self.session.lock().await;
        let session = active(&mut state)?;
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
