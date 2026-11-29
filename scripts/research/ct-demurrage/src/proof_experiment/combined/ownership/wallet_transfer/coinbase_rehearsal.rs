use super::{
    coinbase::{from_rewards, CoinbaseRecord},
    *,
};
use botho::{block::Block, ledger::Ledger, wallet::Wallet as NodeWallet};
use bth_transaction_types::Network;
use std::{collections::BTreeMap, env, fs, path::PathBuf};

/// Reconstruct public test-vector mining wallets on a retained private
/// rehearsal. Only ciphertext, public outpoints, amounts and key images leave
/// this process.
#[test]
#[ignore = "uses a retained private mining rehearsal and writes public proofs"]
fn private_ledger_coinbase_payments() {
    let data = PathBuf::from(env::var_os("CT_COINBASE_LEDGER").unwrap());
    let out = PathBuf::from(env::var_os("CT_COINBASE_RESULTS").unwrap());
    let chain = Network::Mainnet;
    let ledger = Ledger::open_read_only_for_network(&data, chain).unwrap();
    let state = ledger.get_chain_state().unwrap();
    assert!(state.height < ORIGIN_EPOCH_BLOCKS);
    let anchor = LedgerAnchor {
        network: u32::from_le_bytes(chain.magic_bytes()),
        genesis: Block::genesis_for_network(chain).hash(),
        height: state.height,
        tip: state.tip_hash,
        epoch: 0,
        gross_issuance: state.total_mined,
    };
    // Published BIP39 test vectors used by the private desktop-wallet campaign.
    let wallets = [
        ("abandon", 23, "art"),
        ("abandon", 11, "about"),
        ("zoo", 23, "vote"),
    ]
    .map(|(word, count, end)| {
        let mut words = vec![word; count];
        words.push(end);
        NodeWallet::from_mnemonic(&words.join(" ")).unwrap()
    });
    let mut rewards = Vec::new();
    let mut owners = BTreeMap::new();
    let mut spent = BTreeSet::new();
    for h in 1..=state.height - 10 {
        let b = ledger.get_block(h).unwrap();
        let output = b.minting_tx.to_tx_output();
        let id = b.hash();
        rewards.push(CoinbaseRecord {
            block: id,
            height: h,
            amount: output.amount,
            public_key: output.public_key,
            target_key: output.target_key,
        });
        for wallet in &wallets {
            if let Some(index) = wallet.scan_output(&output, 0) {
                let key = wallet.recover_output_spend_key(&output, index, 0).unwrap();
                assert_eq!(RistrettoPublic::from(&key).to_bytes(), output.target_key);
                if ledger
                    .is_key_image_spent(KeyImage::from(&key).as_bytes())
                    .unwrap()
                    .is_some()
                {
                    spent.insert(id);
                }
                owners.insert(id, key);
                break;
            }
        }
    }
    let recipient = Wallet::fixture(2);
    let mut results =
        String::from("case\tinputs\tunique_rewards\tfunded\tfee\treceived\tparent_height\n");
    for (label, count, use_spent) in [
        ("one", 1, false),
        ("four", 4, false),
        ("sixteen", 16, false),
        ("spent", 1, true),
    ] {
        let selected: Vec<_> = rewards
            .iter()
            .filter(|r| owners.contains_key(&r.block) && spent.contains(&r.block) == use_spent)
            .take(count)
            .copied()
            .collect();
        assert_eq!(selected.len(), count, "available owned rewards for {label}");
        let selected_ids: BTreeSet<_> = selected.iter().map(|r| r.block).collect();
        let mut records = selected.clone();
        records.extend(
            rewards
                .iter()
                .rev()
                .filter(|r| !selected_ids.contains(&r.block))
                .take(RING_SIZE - 1)
                .copied(),
        );
        let parent = from_rewards(anchor, &records).unwrap();
        let prepared = prepare_payment(&parent, count, &recipient.address, |_, coin| {
            let r = &coin.record;
            Ok(selected_ids.contains(&r.block).then(|| {
                (
                    Opening {
                        amount: r.amount,
                        blinding: [0; 32],
                        memo: None,
                    },
                    owners[&r.block].clone(),
                )
            }))
        })
        .unwrap();
        let funded: u128 = selected.iter().map(|r| u128::from(r.amount)).sum();
        let fee = prepared.body.fee;
        let mut received = 0u128;
        for (index, output) in prepared.body.outputs.iter().enumerate() {
            let opening = open(
                &parent.terms.context(index),
                output,
                &recipient.view,
                recipient.address.spend_public_key(),
                &recipient.kem,
            )
            .unwrap();
            assert_eq!(opening.memo, Some([0x72; 66]));
            received += u128::from(opening.amount);
        }
        assert_eq!(funded, received + u128::from(fee));
        let tx = sign_payment(&parent, prepared).unwrap();
        let public = coinbase::verify_coinbase_transfer(anchor, &records, &tx).unwrap();
        assert_eq!(public.fee, fee);
        let expected: BTreeSet<_> = selected
            .iter()
            .map(|r| *KeyImage::from(&owners[&r.block]).as_bytes())
            .collect();
        assert_eq!(
            public.key_images.iter().copied().collect::<BTreeSet<_>>(),
            expected
        );
        let verified = ledger.verify_coinbase_funded_transfer(state.tip_hash, &tx);
        if use_spent {
            assert!(verified
                .err()
                .unwrap()
                .to_string()
                .contains("key image already spent"));
        } else {
            let report = verified.unwrap();
            assert_eq!((report.inputs, report.outputs), (count, count));
            assert_eq!(report.fee_picocredits, fee.to_string());
        }
        fs::write(out.join(format!("{label}.tx")), &tx).unwrap();
        let mut public_records = String::from("height\tblock\tminer_picocredits\n");
        for r in &records {
            let hash = r
                .block
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            public_records += &format!("{}\t{hash}\t{}\n", r.height, r.amount);
        }
        fs::write(out.join(format!("{label}-rewards.tsv")), public_records).unwrap();
        results += &format!(
            "{label}\t{count}\t{}\t{funded}\t{fee}\t{received}\t{}\n",
            records.len(),
            state.height
        );
    }
    fs::write(out.join("wallet.tsv"), results).unwrap();
}
