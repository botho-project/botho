#[cfg(target_arch = "wasm32")]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn send_fixture() -> Vec<u8> {
    support::check_fixed();
    support::emit()
}
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn receive_fixture(wire: &[u8]) {
    support::check_fresh(wire);
}

/// Create an ordinary output for a test wallet's published address at the
/// interop fixture genesis.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn send_wallet_record(
    address: &str,
    index: u32,
    amount: u64,
    memo: &[u8],
) -> Result<Vec<u8>, JsError> {
    let (recipient, network) = bth_address_codec::decode_address(address)
        .map_err(|_| JsError::new("invalid test wallet address"))?;
    if network != bth_address_codec::Network::Testnet {
        return Err(JsError::new("expected testnet address"));
    }
    let memo = if memo.is_empty() {
        None
    } else {
        Some(
            memo.try_into()
                .map_err(|_| JsError::new("expected a 66-byte typed memo"))?,
        )
    };
    let (output, _) =
        bth_ct_opening_reference::seal(&support::ctx(index), &recipient, amount, memo, &[])
            .map_err(|_| JsError::new("could not seal CT1 fixture output"))?;
    Ok(output.encode())
}

#[cfg(target_arch = "wasm32")]
#[path = "../tests/support/portable_wallet.rs"]
mod portable_wallet;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn receive_portable_wallet_record(raw: &[u8]) {
    portable_wallet::receive(raw);
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn send_portable_wallet_record() -> Vec<u8> {
    portable_wallet::emit()
}
