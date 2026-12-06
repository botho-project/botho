//! Durable handoff between a send and a later status check. A process lock
//! serializes publication. The OS releases it if a wallet process exits.
use super::*;
#[cfg(test)]
use std::fs;

#[derive(Deserialize, Serialize, PartialEq, Eq, Debug)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum Decision {
    Unresolved,
    Confirmed { height: u64, block: String },
    Expired { height: u64, block: String },
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) tx_hash: String,
    pub(super) committee: String,
    pub(super) parent: String,
    pub(super) parent_height: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) proof_required: bool,
    pub(super) decision: Decision,
}

impl Receipt {
    pub(super) fn show(&self) {
        match &self.decision {
            Decision::Unresolved => println!("Inclusion unresolved: {}", self.tx_hash),
            Decision::Confirmed { height, block } => {
                println!("Confirmed {} at height {height} in {block}", self.tx_hash)
            }
            Decision::Expired { height, block } => {
                println!("Expired {} at height {height} in {block}", self.tx_hash)
            }
        }
        println!("Committee: {}", self.committee);
        println!("Payment parent: {} ({})", self.parent, self.parent_height);
    }
}

pub(super) struct Journal(crate::storage::PrivateJournal);

impl Journal {
    pub(super) fn open(wallet: &Path, create: bool) -> Result<Self> {
        let mut dir = wallet.canonicalize()?.into_os_string();
        dir.push(".ct1");
        Ok(Self(crate::storage::PrivateJournal::open(
            Path::new(&dir),
            create,
        )?))
    }

    fn read(&self, name: &str) -> Result<Option<Receipt>> {
        let Some(contents) = self.0.read(name, 4096)? else {
            return Ok(None);
        };
        let receipt: Receipt = serde_json::from_slice(&contents)?;
        for id in [&receipt.tx_hash, &receipt.committee, &receipt.parent] {
            decode(id)?;
        }
        if let Decision::Confirmed { height, block } | Decision::Expired { height, block } =
            &receipt.decision
        {
            decode(block)?;
            ensure!(
                Some(*height) == receipt.parent_height.checked_add(1),
                "invalid stored decision height"
            );
        }
        Ok(Some(receipt))
    }

    pub(super) fn latest(&self) -> Result<Option<Receipt>> {
        self.read("latest.json")
    }

    pub(super) fn find(&self, id: Option<&str>) -> Result<Receipt> {
        let latest = self
            .latest()?
            .context("no confidential payment receipt for this wallet")?;
        let Some(id) = id else { return Ok(latest) };
        let id = hex::encode(decode(id)?);
        if latest.tx_hash == id {
            return Ok(latest);
        }
        let archived = self
            .read(&format!("{id}.json"))?
            .context("no saved receipt for that transaction")?;
        ensure!(
            archived.tx_hash == id && archived.decision != Decision::Unresolved,
            "invalid archived receipt"
        );
        Ok(archived)
    }

    pub(super) fn ensure_resolved(&self) -> Result<Option<Receipt>> {
        let latest = self.latest()?;
        if let Some(r) = &latest {
            ensure!(r.decision!=Decision::Unresolved, "Inclusion is unresolved for {}. Run ct1-status with the trusted committee RPC before sending again",r.tx_hash);
        }
        Ok(latest)
    }

    pub(super) fn begin(&self, receipt: &Receipt) -> Result<()> {
        if let Some(previous) = self.ensure_resolved()? {
            self.write(&format!("{}.json", previous.tx_hash), &previous)?;
        }
        self.save(receipt)
    }

    pub(super) fn save(&self, receipt: &Receipt) -> Result<()> {
        self.write("latest.json", receipt)
    }

    fn write(&self, name: &str, receipt: &Receipt) -> Result<()> {
        self.0.write(name, &serde_json::to_vec(receipt)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(n: u8) -> Receipt {
        Receipt {
            tx_hash: hex::encode([n; 32]),
            committee: hex::encode([7; 32]),
            parent: hex::encode([9; 32]),
            parent_height: 10,
            proof_required: false,
            decision: Decision::Unresolved,
        }
    }

    #[test]
    fn unresolved_attempt_survives_reopen_and_excludes_another_writer() {
        let tmp = tempfile::tempdir().unwrap();
        let wallet = tmp.path().join("account");
        fs::write(&wallet, []).unwrap();
        let first = Journal::open(&wallet, true).unwrap();
        first.begin(&attempt(1)).unwrap();
        assert!(Journal::open(&wallet, true).is_err());
        #[cfg(unix)]
        {
            let alias = tmp.path().join("wallet-link");
            std::os::unix::fs::symlink(&wallet, &alias).unwrap();
            assert!(Journal::open(&alias, true).is_err());
        }
        drop(first);
        let recovered = Journal::open(&wallet, false).unwrap();
        assert_eq!(recovered.find(None).unwrap().tx_hash, attempt(1).tx_hash);
        assert!(recovered.begin(&attempt(2)).is_err());
        let mut done = attempt(1);
        done.decision = Decision::Confirmed {
            height: 11,
            block: hex::encode([3; 32]),
        };
        recovered.save(&done).unwrap();
        recovered.begin(&attempt(2)).unwrap();
        assert_eq!(
            recovered.find(Some(&done.tx_hash)).unwrap().decision,
            done.decision
        );
        assert_eq!(recovered.find(None).unwrap().tx_hash, attempt(2).tx_hash);
        assert!(recovered.find(Some("../other")).is_err());
    }

    #[test]
    fn partial_or_inconsistent_receipt_keeps_a_new_proof_from_being_staged() {
        let tmp = tempfile::tempdir().unwrap();
        let wallet = tmp.path().join("account");
        fs::write(&wallet, []).unwrap();
        let journal = Journal::open(&wallet, true).unwrap();
        journal.0.write("latest.json", b"{").unwrap();
        assert!(journal.begin(&attempt(1)).is_err());
        let mut invalid = attempt(1);
        invalid.decision = Decision::Expired {
            height: 9,
            block: hex::encode([3; 32]),
        };
        journal.save(&invalid).unwrap();
        assert!(journal.ensure_resolved().is_err());
    }
}
