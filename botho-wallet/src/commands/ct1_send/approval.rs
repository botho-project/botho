//! An in-memory approval for one payment made by this invocation. The caller
//! keeps the recipient, change address, input selection and rings fixed.
use super::*;
use botho::ledger::DecisionProof;

use bth_ct1_archive::wallet_funding::REVIEW_BLOCKS;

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
                .checked_add(REVIEW_BLOCKS)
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
        let anchor = LedgerAnchor {
            network: u32::from_le_bytes(*b"BTHM"),
            genesis: [0; 32],
            tip: [1; 32],
            height: 100,
            epoch: 0,
            gross_issuance: 0,
        };
        let approval = Approval::new(anchor, 7, 31).unwrap();
        assert_eq!(approval.last_spend_height(), 120);
        for parent in 100..120 {
            assert!(approval.check_terms(parent, 7, 31).is_ok());
        }
        for (parent, fee, change) in [(99, 7, 31), (120, 7, 31), (115, 8, 31), (115, 7, 30)] {
            assert!(approval.check_terms(parent, fee, change).is_err());
        }
    }

    // Two consecutive quorum decisions observed while the sender read the fee
    // for the sixteen-input, ten-second case in the 35b08c36 rehearsal.
    #[tokio::test]
    async fn approval_follows_the_pinned_chain_from_the_reviewed_parent() {
        const REVIEWED: &str = "8d64f146138031f96e0705091c8d220dc9a07e7a57bac7b79d7d308b9e7786cd";
        const NEXT: &str = "8100b475a466c5cbfdf44306ffb286f97a2a1b04c5e3c623f9549cb6f4fcf978";
        const LAST: &str = "724df7c976044ab35ec4db1df1f6bb4e93ba35d31a7fbc95860753a8de70c91e";
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ct1-approval");
        let trust = WalletCommittee::load(
            &dir.join("committee.json"),
            bth_transaction_types::Network::Mainnet,
        )
        .unwrap();
        let proofs: Vec<Value> =
            serde_json::from_slice(&std::fs::read(dir.join("decisions.json")).unwrap()).unwrap();
        let committee = hex::encode(trust.digest());
        let url = crate::rpc_pool::tests::rpc_fixture(move |request| {
            let params = &request["params"];
            assert_eq!(request["method"], "wallet_getDecisionProof");
            assert_eq!(params["committee"], committee);
            match (params["parentHeight"].as_u64(), params["parent"].as_str()) {
                (Some(17_009), Some(REVIEWED)) => proofs[0].clone(),
                (Some(17_010), Some(NEXT)) => proofs[1].clone(),
                _ => json!({"status": "pending"}),
            }
        })
        .await;
        let node = Node {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            url: reqwest::Url::parse(&url).unwrap(),
        };
        let original = LedgerAnchor {
            network: u32::from_le_bytes(*b"BTHM"),
            genesis: decode(bth_address_codec::Network::Mainnet.genesis_hash()).unwrap(),
            tip: decode(REVIEWED).unwrap(),
            height: 17_009,
            epoch: 0,
            gross_issuance: 850_450_000_000_000_000,
        };
        let agreed = LedgerAnchor {
            height: 17_011,
            tip: decode(LAST).unwrap(),
            ..original
        };
        let fee = 7_298_534_883_328;
        let change = 18_701_465_116_671;
        let mut approval = Approval::new(original, fee, change).unwrap();
        approval
            .verify_parent(&node, &trust, agreed, fee, change)
            .await
            .unwrap();
        assert_eq!(approval.verified_parent, agreed.tip);
        let conflicting = LedgerAnchor {
            tip: original.tip,
            ..agreed
        };
        assert!(approval
            .verify_parent(&node, &trust, conflicting, fee, change)
            .await
            .is_err());
        let pending = LedgerAnchor {
            height: agreed.height + 1,
            ..agreed
        };
        assert!(approval
            .verify_parent(&node, &trust, pending, fee, change)
            .await
            .is_err());
        assert_eq!(approval.verified_height, agreed.height);
    }
}
