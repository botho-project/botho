//! Keep one approval through a certified exclusion. An acceptance receipt or
//! transport error never releases a second signature.
use super::*;
use crate::ct1_recovery::{finalized, pinned_committee, verify_attempt, Decision};
use bth_ct_certificate::Committee;

type Hash = [u8; 32];

impl Payment {
    /// Sign the displayed parent after checking the application's pinned
    /// committee. Return the public coordinates for durable publication.
    pub fn approve_recorded(self, committee: &str) -> Result<(Vec<u8>, AttemptReceipt)> {
        self.scope.committee(committee)?;
        let wire = self.body.sign().map_err(anyhow::Error::msg)?.wire;
        let id = bth_ct1_archive::transaction_id(&wire);
        let receipt = self.scope.receipt(id, self.scope.parent, self.scope.height);
        Ok((wire, receipt))
    }
}

impl Scope {
    fn receipt(&self, id: Hash, parent: Hash, height: u64) -> AttemptReceipt {
        AttemptReceipt {
            network: self.network.chain_id().to_owned(),
            wallet: hex::encode(self.change_address.spend_public_key().to_bytes()),
            committee: hex::encode(self.committee),
            parent: hex::encode(parent),
            parent_height: height.to_string(),
            tx_hash: hex::encode(id),
        }
    }

    fn committee(&self, json: &str) -> Result<Committee> {
        let c = pinned_committee(self.network, self.committee, json)?;
        ensure!(
            self.height > c.anchor_height
                || (self.height == c.anchor_height && self.parent == c.anchor),
            "review outside pinned committee"
        );
        Ok(c)
    }

    fn check(&self, next: &Scope) -> Result<u64> {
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
                && self.terms.fee_picocredits == next.terms.fee_picocredits
                && self.terms.change_picocredits == next.terms.change_picocredits
                && self.change_address == next.change_address,
            "reviewed payment terms changed"
        );
        ensure!(
            self.plan == next.plan && self.funding == next.funding,
            "reviewed funding changed"
        );
        Ok(steps)
    }
}

#[derive(Clone, Copy)]
enum State {
    Ready,
    Pending { id: Hash, parent: Hash, height: u64 },
    Excluded { child: Hash, height: u64 },
    Confirmed,
}

pub struct Authorization {
    original: Scope,
    state: State,
}
impl Authorization {
    pub(super) fn new(original: Scope) -> Self {
        Self {
            original,
            state: State::Ready,
        }
    }

    pub fn pending(&self) -> bool {
        matches!(self.state, State::Pending { .. })
    }

    pub fn pending_receipt(&self) -> Result<AttemptReceipt> {
        let State::Pending { id, parent, height } = self.state else {
            anyhow::bail!("no pending payment attempt")
        };
        Ok(self.original.receipt(id, parent, height))
    }

    pub fn sign_at(
        &mut self,
        next: Payment,
        committee: &str,
        responses: Vec<String>,
    ) -> Result<Vec<u8>> {
        match self.state {
            State::Pending { .. } => {
                anyhow::bail!("previous payment attempt needs certified settlement")
            }
            State::Confirmed => anyhow::bail!("payment already confirmed"),
            State::Excluded { height, .. } => ensure!(
                next.scope.height >= height,
                "payment parent precedes certified exclusion"
            ),
            State::Ready => {}
        }
        let steps = self.original.check(&next.scope)?;
        ensure!(
            responses.len() == steps as usize,
            "expected one finalized decision per block"
        );
        let trust = self.original.committee(committee)?;
        let mut parent = self.original.parent;
        for (i, raw) in responses.iter().enumerate() {
            let Decision::Finalized {
                header,
                certificate,
                ..
            } = finalized(raw)?;
            let previous_height = self.original.height + i as u64;
            parent = trust.verify_child(parent, previous_height, &header, certificate)?;
            if let State::Excluded { child, height } = self.state {
                ensure!(
                    header.height != height || parent == child,
                    "parent chain differs from certified exclusion"
                );
            }
        }
        ensure!(
            parent == next.scope.parent,
            "payment parent differs from certified chain"
        );
        let height = next.scope.height;
        let wire = next.approve().map_err(anyhow::Error::msg)?;
        self.state = State::Pending {
            id: bth_ct1_archive::transaction_id(&wire),
            parent,
            height,
        };
        Ok(wire)
    }

    pub fn settle(&mut self, committee: &str, raw: &str, stored: &[u8]) -> Result<bool> {
        let State::Pending { id, parent, height } = self.state else {
            anyhow::bail!("no pending payment attempt")
        };
        let trust = self.original.committee(committee)?;
        let (included, child, height) = verify_attempt(&trust, id, parent, height, raw, stored)?;
        self.state = if included {
            State::Confirmed
        } else {
            State::Excluded { child, height }
        };
        Ok(included)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bth_ct_certificate::batch;

    #[test]
    fn certified_inclusion_closes_the_review() {
        const CASE: &str = include_str!("../../test/fixtures/ct1-payment-reward.json");
        const COMMITTEE: &str =
            include_str!("../../../../../botho-wallet/tests/fixtures/ct1-portable/committee.json");
        const DECISION: &str = include_str!(
            "../../../../../botho-wallet/tests/fixtures/ct1-portable/browser-decision.json"
        );
        const BATCH: &[u8] = include_bytes!(
            "../../../../../botho-wallet/tests/fixtures/ct1-portable/browser-batch.bin"
        );
        let case: serde_json::Value = serde_json::from_str(CASE).unwrap();
        let phrase = format!("{}art", "abandon ".repeat(23));
        let prepare = || {
            Payment::prepare(
                Network::Testnet,
                &phrase,
                &case["request"].to_string(),
                &case["context"].to_string(),
                &[],
            )
            .unwrap()
        };
        let mut auth = prepare().authorize();
        // The original rehearsal payment occupies the one certified batch entry.
        let mut input = BATCH;
        assert_eq!(batch::uint(&mut input).unwrap(), 1);
        let wire = batch::blob(&mut input, batch::MAX_TX).unwrap();
        auth.state = State::Pending {
            id: bth_ct1_archive::transaction_id(wire),
            parent: auth.original.parent,
            height: auth.original.height,
        };
        let response = format!(r#"{{"jsonrpc":"2.0","id":1,"result":{DECISION}}}"#);
        assert!(auth.settle(COMMITTEE, &response, BATCH).unwrap());
        assert!(auth
            .sign_at(prepare(), COMMITTEE, vec![])
            .unwrap_err()
            .to_string()
            .contains("already confirmed"));
    }
}
