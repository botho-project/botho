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
    let mut spent = BTreeMap::new();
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
                if let Some(height) = ledger
                    .is_key_image_spent(KeyImage::from(&key).as_bytes())
                    .unwrap()
                {
                    spent.insert(id, height);
                }
                owners.insert(id, key);
                break;
            }
        }
    }
    let wallet = RehearsalWallet {
        owners,
        recipient: Wallet::fixture(2),
        out,
    };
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
            .filter(|r| {
                wallet.owners.contains_key(&r.block) && spent.contains_key(&r.block) == use_spent
            })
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
        results += &wallet.payment(label, &selected, &records, &ledger, use_spent);
    }

    results += &replay_spend(&wallet, &ledger, &rewards, &spent);
    fs::write(wallet.out.join("wallet.tsv"), results).unwrap();
}

struct RehearsalWallet {
    owners: BTreeMap<[u8; 32], RistrettoPrivate>,
    recipient: Wallet,
    out: PathBuf,
}
impl RehearsalWallet {
    fn payment(
        &self,
        label: &str,
        selected: &[CoinbaseRecord],
        records: &[CoinbaseRecord],
        current: &Ledger,
        use_spent: bool,
    ) -> String {
        let state = current.get_chain_state().unwrap();
        let anchor = LedgerAnchor {
            network: u32::from_le_bytes(current.network().magic_bytes()),
            genesis: Block::genesis_for_network(current.network()).hash(),
            height: state.height,
            tip: state.tip_hash,
            epoch: 0,
            gross_issuance: state.total_mined,
        };
        let count = selected.len();
        let selected_ids: BTreeSet<_> = selected.iter().map(|r| r.block).collect();
        let parent = from_rewards(anchor, records).unwrap();
        let prepared = prepare_payment(&parent, count, &self.recipient.address, |_, coin| {
            let r = &coin.record;
            Ok(selected_ids.contains(&r.block).then(|| {
                (
                    Opening {
                        amount: r.amount,
                        blinding: [0; 32],
                        memo: None,
                    },
                    self.owners[&r.block].clone(),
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
                &self.recipient.view,
                self.recipient.address.spend_public_key(),
                &self.recipient.kem,
            )
            .unwrap();
            assert_eq!(opening.memo, Some([0x72; 66]));
            received += u128::from(opening.amount);
        }
        assert_eq!(funded, received + u128::from(fee));
        let tx = sign_payment(&parent, prepared).unwrap();
        let public = coinbase::verify_coinbase_transfer(anchor, records, &tx).unwrap();
        assert_eq!(public.fee, fee);
        let expected: BTreeSet<_> = selected
            .iter()
            .map(|r| *KeyImage::from(&self.owners[&r.block]).as_bytes())
            .collect();
        assert_eq!(
            public.key_images.iter().copied().collect::<BTreeSet<_>>(),
            expected
        );
        let verified = current.verify_coinbase_funded_transfer(state.tip_hash, &tx);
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
        fs::write(self.out.join(format!("{label}.tx")), &tx).unwrap();
        let mut public_records = String::from("height\tblock\tminer_picocredits\n");
        for r in records {
            let hash = r
                .block
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            public_records += &format!("{}\t{hash}\t{}\n", r.height, r.amount);
        }
        fs::write(
            self.out.join(format!("{label}-rewards.tsv")),
            public_records,
        )
        .unwrap();
        format!(
            "{label}\t{count}\t{}\t{funded}\t{fee}\t{received}\t{}\n",
            records.len(),
            state.height
        )
    }
}

fn replay_spend(
    wallet: &RehearsalWallet,
    ledger: &Ledger,
    rewards: &[CoinbaseRecord],
    spent: &BTreeMap<[u8; 32], u64>,
) -> String {
    let chain = ledger.network();
    // Replay the actual public spend on a fresh chain and test both parents
    // with the same mining reward and decoys. Re-sign at the later parent.
    let (reward, spend_height) = rewards
        .iter()
        .find_map(|r| {
            let h = *spent.get(&r.block)?;
            (h > RING_SIZE as u64 + 10 && h > r.height + 10).then_some((r, h))
        })
        .expect("archived ordinary spend with mature decoys");
    let mut ring = vec![*reward];
    ring.extend(
        rewards
            .iter()
            .rev()
            .filter(|r| r.block != reward.block && r.height + 10 < spend_height)
            .take(RING_SIZE - 1)
            .copied(),
    );
    assert_eq!(ring.len(), RING_SIZE);
    let key_image = *KeyImage::from(&wallet.owners[&reward.block]).as_bytes();
    let spend_block = ledger.get_block(spend_height).unwrap();
    let public_tx = spend_block
        .transactions
        .iter()
        .find(|tx| tx.key_images().contains(&key_image))
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let base = env::var_os("CT_COINBASE_REPLAY")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().to_owned());
    let after = base.join("after");
    let before = base.join("before");
    fs::create_dir(&after).unwrap();
    fs::create_dir(&before).unwrap();
    let replay = std::sync::Arc::new(std::sync::RwLock::new(
        Ledger::open_for_network(&after, chain).unwrap(),
    ));
    let genesis = replay.read().unwrap().get_chain_state().unwrap();
    let mut controller = botho::block::difficulty::EmissionController::from_chain_state(
        genesis.difficulty,
        genesis.total_mined,
        genesis.total_fees_burned,
        genesis.total_tx,
        genesis.epoch_tx,
        genesis.epoch_emission,
        genesis.epoch_burns,
        genesis.current_reward,
    );
    for height in 1..spend_height {
        botho::node::commit_block_locked(
            &replay,
            &mut controller,
            &ledger.get_block(height).unwrap(),
        )
        .unwrap();
    }
    assert_eq!(
        replay.read().unwrap().get_chain_state().unwrap().tip_hash,
        spend_block.header.prev_block_hash
    );
    // The replay has a single writer and no transaction is open during the copy.
    fs::copy(after.join("data.mdb"), before.join("data.mdb")).unwrap();
    let prior = Ledger::open_read_only_for_network(&before, chain).unwrap();
    assert!(prior.is_key_image_spent(&key_image).unwrap().is_none());
    let mut result = wallet.payment("before-public-spend", &[*reward], &ring, &prior, false);
    botho::node::commit_block_locked(&replay, &mut controller, &spend_block).unwrap();
    let replay = replay.read().unwrap();
    assert_eq!(
        replay.get_chain_state().unwrap().tip_hash,
        spend_block.hash()
    );
    assert_eq!(
        replay.is_key_image_spent(&key_image).unwrap(),
        Some(spend_height)
    );
    result += &wallet.payment("after-public-spend", &[*reward], &ring, &replay, true);
    let hex = |word: [u8; 32]| word.iter().map(|b| format!("{b:02x}")).collect::<String>();
    fs::write(wallet.out.join("public-spend.tsv"), format!(
        "height\ttransaction\timage\treward\tbefore\tafter\n{spend_height}\t{}\t{}\t{}\t{}\t{}\n",
        hex(public_tx.hash()), hex(key_image), hex(reward.block), hex(spend_block.header.prev_block_hash), hex(spend_block.hash()),
    )).unwrap();
    result
}
