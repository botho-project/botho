use super::*;
use std::{env, fs};

// The five owners are public test identities. Only their aggregate balances
// are exported. The validator never uses an opening or a spend key.
pub(super) fn balances(parent: &Parent) -> Fallible<[u128; 5]> {
    let mut result = [0; 5];
    let owners: Vec<_> = (1..=5).map(Wallet::fixture).collect();
    for ((_, index), record) in &parent.coins {
        let mut found = false;
        for (owner, wallet) in owners.iter().enumerate() {
            match recover_spend(
                &context(*index as usize),
                &record.output,
                &wallet.view,
                &wallet.spend,
                &wallet.kem,
            ) {
                Ok((opening, key)) => {
                    if found {
                        return Err("ambiguous fixture owner".into());
                    }
                    found = true;
                    if !parent.spent.contains(KeyImage::from(&key).as_bytes()) {
                        result[owner] += u128::from(opening.amount);
                    }
                }
                Err(bth_ct_opening_reference::Error::InvalidOpening) => {}
                Err(_) => return Err("invalid fixture opening".into()),
            }
        }
        if !found {
            return Err("fixture output has no owner".into());
        }
    }
    Ok(result)
}

#[test]
fn chained_payments_survive_reopen_and_disconnect() -> Fallible<()> {
    let dir = tempfile::tempdir()?;
    let journal = Journal::open(dir.path())?;
    let mut parent = journal.initialize(&bank())?;
    let anchor = parent.id;
    let original = balances(&parent)?;
    let first = signed_for(&parent, 2, 1, 2)?;
    let first_id = transaction_id(&first);
    let fee1 = wire::unpack(&first, &parent)?.0.fee;
    assert!(journal.append(&mut parent, &[&first, &first]).is_err());
    assert_eq!(journal.restore(&anchor)?.id, anchor);
    journal.append(&mut parent, &[&first])?;
    assert!(signed_for(&parent, 2, 2, 4).is_err());
    for _ in 0..10 {
        journal.append(&mut parent, &[])?;
    }
    drop(journal);
    let journal = Journal::open(dir.path())?;
    let mut parent = journal.restore(&anchor)?;
    let before = balances(&parent)?;
    let spend = signed_for(&parent, 2, 2, 4)?;
    let body = checked_body(&parent, &spend)?.0;
    for index in 0..2 {
        assert!(body
            .inputs
            .iter()
            .any(|i| i.refs.contains(&(first_id, index))));
    }
    let pre_spend_tip = parent.id;
    let mut stale = journal.restore(&anchor)?;
    journal.append(&mut parent, &[&spend])?;
    assert!(journal.append(&mut stale, &[]).is_err());
    assert!(journal.disconnect(&pre_spend_tip).is_err());
    let accepted = journal.restore(&anchor)?;
    assert_eq!(accepted.spent.len(), 4);
    let after = balances(&accepted)?;
    assert_eq!(after[1], 0);
    assert_eq!(after[3] + u128::from(body.fee), before[1]);
    assert_eq!(
        original.iter().sum::<u128>(),
        after.iter().sum::<u128>() + u128::from(fee1) + u128::from(body.fee)
    );
    journal.disconnect(&accepted.id)?;
    let restored = journal.restore(&anchor)?;
    assert_eq!((restored.id, balances(&restored)?), (pre_spend_tip, before));
    assert_eq!(restored.spent.len(), 2);
    Ok(())
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Each invocation opens the store in a separate process. The external trial
/// alternates prover/validator systems and supplies only public transfer bytes.
#[test]
#[ignore = "private cross-platform journal trial"]
fn chained_payment_files() -> Fallible<()> {
    let dir = std::path::PathBuf::from(env::var("CT_CHAIN_DIR")?);
    let snapshot = fs::read(dir.join("funding.bin"))?;
    let anchor = Parent::from_snapshot(&snapshot, HEIGHT)?.id;
    let db = dir.join("db");
    fs::create_dir_all(&db)?;
    let journal = Journal::open(&db)?;
    let mode = env::var("CT_CHAIN_OP")?;
    let mut parent = if mode == "init" {
        journal.initialize(&snapshot)?
    } else {
        journal.restore(&anchor)?
    };
    let file = dir.join("transfer.bin");
    match mode.as_str() {
        "init" | "inspect" => {}
        "wait" => {
            for _ in 0..10 {
                journal.append(&mut parent, &[])?;
            }
        }
        "send" => {
            let from = env::var("CT_FROM")?.parse()?;
            let to = env::var("CT_TO")?.parse()?;
            let count = env::var("CT_COUNT")?.parse()?;
            let tx = signed_for(&parent, count, from, to)?;
            let fee = checked_body(&parent, &tx)?.0.fee;
            println!(
                "GENERATED tx={} bytes={} fee={fee}",
                hex(&transaction_id(&tx)),
                tx.len()
            );
            fs::write(file, tx)?;
        }
        "append" => {
            let tx = fs::read(file)?;
            journal.append(&mut parent, &[&tx])?;
        }
        "repeat" => {
            let tx = fs::read(file)?;
            let err = journal.append(&mut parent, &[&tx, &tx]).unwrap_err();
            assert_eq!(err.to_string(), "repeated spend in block");
            assert_eq!(journal.restore(&anchor)?.id, parent.id);
        }
        "interrupt" | "commit_then_exit" => {
            let tx = fs::read(file)?;
            let bytes = block_bytes(&parent, &[&tx])?;
            let delta = Delta::verify(&parent, &bytes)?;
            let mut writer = journal.env.write_txn()?;
            journal.stage(&mut writer, &parent, &bytes, &delta)?;
            if mode == "commit_then_exit" {
                writer.commit()?;
                std::process::exit(74);
            }
            // Deliberately exit with both records written and the LMDB
            // transaction uncommitted, without running Rust destructors.
            std::process::exit(73);
        }
        "disconnect" => {
            journal.disconnect(&parent.id)?;
            parent = journal.restore(&anchor)?;
        }
        _ => return Err("unknown journal operation".into()),
    }
    let amounts = balances(&parent)?;
    println!(
        "CHAIN tip={} next={} records={} spent={} balances={},{},{},{},{}",
        hex(&parent.id),
        parent.height,
        parent.coins.len(),
        parent.spent.len(),
        amounts[0],
        amounts[1],
        amounts[2],
        amounts[3],
        amounts[4]
    );
    Ok(())
}
