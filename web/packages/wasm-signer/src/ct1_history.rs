//! WebAssembly interface to the offline, first-epoch CT1 testnet reader.
use crate::ct1_receipts::PinnedHistory;
use wasm_bindgen::prelude::*;
use zeroize::Zeroizing;

#[wasm_bindgen]
pub struct Ct1HistoryReader {
    history: PinnedHistory,
}

/// Both checkpoint hashes must come from a source trusted by the caller.
#[wasm_bindgen(js_name = openCt1History)]
pub fn open_ct1_history(
    network: &str,
    funding: &[u8],
    funding_root: &str,
    expected_tip: &str,
) -> Result<Ct1HistoryReader, JsError> {
    let history = PinnedHistory::open(network, funding, funding_root, expected_tip)
        .map_err(|e| JsError::new(&e))?;
    Ok(Ct1HistoryReader { history })
}

#[wasm_bindgen]
impl Ct1HistoryReader {
    pub fn append(&mut self, block: &[u8]) -> Result<(), JsError> {
        self.history.append(block).map_err(|e| JsError::new(&e))
    }

    /// Supply the unlocked test wallet's mnemonic after replaying the public
    /// archive.
    pub fn history(&self, phrase: String, subaddresses: &[u64]) -> Result<JsValue, JsError> {
        let phrase = Zeroizing::new(phrase);
        let receipt = self
            .history
            .history(&phrase, subaddresses)
            .map_err(|e| JsError::new(&e))?;
        serde_wasm_bindgen::to_value(&receipt).map_err(|e| JsError::new(&e.to_string()))
    }
}
