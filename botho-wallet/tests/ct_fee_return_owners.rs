//! Recover native ticket and award spend keys only for the four public
//! rehearsal wallets.
use anyhow::{ensure, Context, Result};
use botho_wallet::{transaction::OwnedUtxo, WalletKeys};
use serde_json::json;
use std::{
    collections::BTreeMap,
    env,
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::PathBuf,
};

#[test]
#[ignore = "requires replayed public test tickets and fixture account openings"]
fn native_fee_return_owners() -> Result<()> {
    let dir = PathBuf::from(env::var("BOTHO_FEE_RETURN_DIR")?);
    let roles = ["payer", "bulk", "customer", "fresh"];
    let accounts = roles
        .iter()
        .map(|role| {
            WalletKeys::from_mnemonic(&env::var(format!(
                "BOTHO_TEST_WALLET_{}",
                role.to_uppercase()
            ))?)
        })
        .collect::<Result<Vec<_>>>()?;
    let rows: BTreeMap<String, OwnedUtxo> =
        serde_json::from_reader(BufReader::new(File::open(dir.join("tickets.json"))?))?;
    let mut owners = BTreeMap::new();
    for (id, row) in rows {
        let mut point = row.tx_hash.to_vec();
        let index = if row.coinbase { 0 } else { row.output_index };
        point.extend_from_slice(&index.to_le_bytes());
        ensure!(hex::encode(point) == id, "ticket location mismatch");
        let mut found = None;
        for (role, account) in roles.iter().zip(&accounts) {
            if row.recover_spend_key(account).is_some() {
                ensure!(
                    found.replace(*role).is_none(),
                    "one output opened by two fixtures"
                );
            }
        }
        let kind = if row.lottery {
            "award"
        } else if row.coinbase {
            "reward"
        } else {
            "nativePayment"
        };
        // The original chain may contain native funds outside the four tested
        // wallets. Report their weight separately instead of assigning it.
        owners.insert(id,json!({"owner":found.unwrap_or("unmatched"),"kind":kind,"height":row.created_at,"amount":row.amount}));
    }
    ensure!(!owners.is_empty());
    let mut file = BufWriter::new(File::create(dir.join("owners.json")).context("owner report")?);
    serde_json::to_writer(&mut file, &owners)?;
    file.flush()?;
    Ok(())
}
