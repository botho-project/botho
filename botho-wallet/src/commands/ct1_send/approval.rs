//! An in-memory approval for one payment made by this invocation. The caller
//! keeps the recipient, change address, input selection and rings fixed.
use super::*;
use botho::ledger::DecisionProof;

pub(super) const MAX_ATTEMPTS: u64 = 8;

pub(super) struct Approval {
    fee: u64,
    change: u64,
    last_spend_height: u64,
    // Every step after the parent shown to the user needs a signed child.
    verified_height: u64,
    verified_parent: [u8; 32],
}

impl Approval {
    pub(super) fn new(anchor: LedgerAnchor, fee: u64, change: u64) -> Result<Self> {
        Ok(Self {
            fee,
            change,
            last_spend_height: anchor
                .height
                .checked_add(MAX_ATTEMPTS)
                .context("payment approval height overflow")?,
            verified_height: anchor.height,
            verified_parent: anchor.tip,
        })
    }

    pub(super) fn last_spend_height(&self) -> u64 {
        self.last_spend_height
    }

    pub(super) fn check_terms(&self, height: u64, fee: u64, change: u64) -> Result<()> {
        ensure!(height >= self.verified_height && height < self.last_spend_height,
            "The payment approval expired or the validator is behind. Start a new payment to review current terms.");
        ensure!(fee == self.fee && change == self.change,
            "The quoted fee or change differs from the approved payment. Start a new payment to review current terms.");
        Ok(())
    }

    pub(super) async fn verify_parent(
        &mut self,
        node: &Node,
        trust: &WalletCommittee,
        anchor: LedgerAnchor,
        fee: u64,
        change: u64,
    ) -> Result<()> {
        self.check_terms(anchor.height, fee, change)?;
        while self.verified_height < anchor.height {
            let proof: DecisionProof = node
                .call(
                    "wallet_getDecisionProof",
                    json!({
                        "committee": hex::encode(trust.digest()),
                        "parent": hex::encode(self.verified_parent),
                        "parentHeight": self.verified_height,
                    }),
                )
                .await?;
            let DecisionProof::Finalized(proof) = proof else {
                bail!("The validator could not certify the new payment parent.");
            };
            let child = trust.verify(proof, self.verified_parent, self.verified_height)?;
            self.verified_height = child.height();
            self.verified_parent = child.hash();
        }
        ensure!(
            self.verified_parent == anchor.tip,
            "The payment parent differs from the certified chain reviewed for this approval."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_is_limited_to_exact_terms_and_its_displayed_spend_heights() {
        let approval = Approval {
            fee: 7,
            change: 31,
            last_spend_height: 108,
            verified_height: 100,
            verified_parent: [1; 32],
        };
        for parent in 100..108 {
            assert!(approval.check_terms(parent, 7, 31).is_ok());
        }
        for (parent, fee, change) in [(99, 7, 31), (108, 7, 31), (100, 8, 31), (100, 7, 30)] {
            assert!(approval.check_terms(parent, fee, change).is_err());
        }
    }
}
