//! Offline reader for the opt-in, first-epoch CT1 testnet rehearsal.
use bip39::{Language, Mnemonic};
use bth_account_keys::QuantumSafeAccountKey;
use bth_ct1_archive::VerifiedArchive;
use wasm_bindgen::prelude::*;
use zeroize::Zeroizing;

fn checkpoint(value: &str) -> Result<[u8; 32], JsError> {
    let mut digest = [0u8; 32];
    hex::decode_to_slice(value, &mut digest)
        .map_err(|_| JsError::new("expected a 64-character hex checkpoint"))?;
    Ok(digest)
}

fn check_size(bytes: &[u8]) -> Result<(), JsError> {
    if bytes.len() > VerifiedArchive::MAX_BLOCK_BYTES {
        return Err(JsError::new(
            "archive file exceeds the CT1 block size limit",
        ));
    }
    Ok(())
}

#[wasm_bindgen]
pub struct Ct1HistoryReader {
    archive: VerifiedArchive,
    expected_tip: [u8; 32],
}

/// Both checkpoint hashes must come from a source trusted by the caller.
#[wasm_bindgen(js_name = openCt1History)]
pub fn open_ct1_history(
    network: &str,
    funding: &[u8],
    funding_root: &str,
    expected_tip: &str,
) -> Result<Ct1HistoryReader, JsError> {
    if network != "testnet" {
        return Err(JsError::new(
            "CT1 rehearsal archives require a testnet wallet",
        ));
    }
    check_size(funding)?;
    let expected_tip = checkpoint(expected_tip)?;
    let archive =
        VerifiedArchive::open(funding, checkpoint(funding_root)?).map_err(|e| JsError::new(&e))?;
    Ok(Ct1HistoryReader {
        archive,
        expected_tip,
    })
}

#[wasm_bindgen]
impl Ct1HistoryReader {
    pub fn append(&mut self, block: &[u8]) -> Result<(), JsError> {
        if self.archive.tip() == self.expected_tip {
            return Err(JsError::new("the pinned CT1 tip has already been reached"));
        }
        check_size(block)?;
        self.archive.append(block).map_err(|e| JsError::new(&e))
    }

    /// The caller supplies the unlocked test wallet's mnemonic only after
    /// public replay.
    pub fn history(&self, phrase: String, subaddresses: &[u64]) -> Result<JsValue, JsError> {
        let phrase = Zeroizing::new(phrase);
        if self.archive.tip() != self.expected_tip {
            return Err(JsError::new(
                "the archive has not reached the pinned CT1 tip",
            ));
        }
        if !matches!(phrase.split_whitespace().count(), 12 | 24) {
            return Err(JsError::new("expected a 12- or 24-word recovery phrase"));
        }
        let mnemonic = Mnemonic::from_phrase(&phrase, Language::English)
            .map_err(|_| JsError::new("invalid BIP39 recovery phrase"))?;
        let legacy = QuantumSafeAccountKey::legacy_classical_from_mnemonic(mnemonic.phrase());
        let account = QuantumSafeAccountKey::from_bip39(mnemonic, "");
        let history = self
            .archive
            .wallet_history(
                &[account.classical(), &legacy],
                account.pq_kem_keypair(),
                subaddresses,
            )
            .map_err(|e| JsError::new(&e))?;
        serde_wasm_bindgen::to_value(&history).map_err(|e| JsError::new(&e.to_string()))
    }
}
