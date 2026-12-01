//! Offline reader shared by the opt-in browser and mobile testnet wallets.
use bip39::{Language, Mnemonic};
use bth_account_keys::QuantumSafeAccountKey;
use bth_ct1_archive::{VerifiedArchive, WalletHistory};

pub struct PinnedHistory {
    archive: VerifiedArchive,
    expected_tip: [u8; 32],
}

fn checkpoint(value: &str) -> Result<[u8; 32], String> {
    let mut digest = [0u8; 32];
    hex::decode_to_slice(value, &mut digest)
        .map_err(|_| "expected a 64-character hex checkpoint")?;
    Ok(digest)
}

fn check_size(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > VerifiedArchive::MAX_BLOCK_BYTES {
        Err("archive file exceeds the CT1 block size limit".into())
    } else {
        Ok(())
    }
}

impl PinnedHistory {
    /// Both hashes are supplied independently of the archive.
    pub fn open(
        network: &str,
        funding: &[u8],
        funding_root: &str,
        tip: &str,
    ) -> Result<Self, String> {
        if network != "testnet" {
            return Err("CT1 rehearsal archives require a testnet wallet".into());
        }
        check_size(funding)?;
        let expected_tip = checkpoint(tip)?;
        let archive = VerifiedArchive::open(funding, checkpoint(funding_root)?)?;
        Ok(Self {
            archive,
            expected_tip,
        })
    }

    pub fn append(&mut self, block: &[u8]) -> Result<(), String> {
        if self.archive.tip() == self.expected_tip {
            return Err("the pinned CT1 tip has already been reached".into());
        }
        check_size(block)?;
        self.archive.append(block)
    }

    pub fn history(&self, phrase: &str, subaddresses: &[u64]) -> Result<WalletHistory, String> {
        if self.archive.tip() != self.expected_tip {
            return Err("the archive has not reached the pinned CT1 tip".into());
        }
        if !matches!(phrase.split_whitespace().count(), 12 | 24) {
            return Err("expected a 12- or 24-word recovery phrase".into());
        }
        let mnemonic = Mnemonic::from_phrase(phrase, Language::English)
            .map_err(|_| "invalid BIP39 recovery phrase")?;
        let legacy = QuantumSafeAccountKey::legacy_classical_from_mnemonic(mnemonic.phrase());
        let account = QuantumSafeAccountKey::from_bip39(mnemonic, "");
        self.archive.wallet_history(
            &[account.classical(), &legacy],
            account.pq_kem_keypair(),
            subaddresses,
        )
    }
}
