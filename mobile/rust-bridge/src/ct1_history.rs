//! Opt-in first-epoch testnet receipts. The verified public archive holds no
//! wallet keys.
use super::{MobileResult, MobileWallet, MobileWalletError};
use bth_wasm_signer::ct1_receipts::PinnedHistory;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(uniffi::Object)]
pub struct Ct1TestnetArchive {
    history: Mutex<PinnedHistory>,
}

fn archive_error(message: String) -> MobileWalletError {
    MobileWalletError::InternalError { message }
}

impl Ct1TestnetArchive {
    fn reader(&self) -> MobileResult<MutexGuard<'_, PinnedHistory>> {
        self.history
            .lock()
            .map_err(|_| archive_error("CT1 archive reader unavailable".into()))
    }
}

#[uniffi::export]
impl Ct1TestnetArchive {
    /// The caller obtains the funding and final block hashes independently of
    /// the supplied files.
    #[uniffi::constructor]
    pub fn open(
        funding: Vec<u8>,
        funding_root: String,
        expected_tip: String,
    ) -> MobileResult<Arc<Self>> {
        let reader = PinnedHistory::open("testnet", &funding, &funding_root, &expected_tip)
            .map_err(archive_error)?;
        Ok(Arc::new(Self {
            history: Mutex::new(reader),
        }))
    }

    pub fn append(&self, block: Vec<u8>) -> MobileResult<()> {
        self.reader()?.append(&block).map_err(archive_error)
    }
}

#[uniffi::export]
impl MobileWallet {
    /// Read the pinned archive with the current unlocked testnet wallet.
    /// Amounts are decimal picocredit strings in the same JSON receipt
    /// format as the standalone wallet.
    pub async fn ct1_archive_history(
        &self,
        archive: Arc<Ct1TestnetArchive>,
        subaddresses: Vec<u64>,
    ) -> MobileResult<String> {
        let (phrase, address, _) = self.unlocked_identity().await?;
        let (_, network) = bth_address_codec::decode_address(&address)
            .map_err(|_| MobileWalletError::InvalidAddress)?;
        if network != bth_address_codec::Network::Testnet {
            return Err(archive_error(
                "CT1 rehearsal archives require a testnet wallet".into(),
            ));
        }
        let history = archive
            .reader()?
            .history(&phrase, &subaddresses)
            .map_err(archive_error)?;
        serde_json::to_string(&history).map_err(|e| archive_error(e.to_string()))
    }
}
