//! Public, private-network settlement qualification from a frozen protocol 10
//! ledger.
use super::*;
use botho::{
    block::{calculate_block_reward, Block},
    ledger::{CandidateBlock, ConfidentialLedger, Ledger},
    pow,
};
use botho_wallet::{EncryptedWallet, WalletKeys};
use bth_transaction_types::Network;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn mine(l: &ConfidentialLedger, miner: &PublicAddress, vm: &pow::FastHasher) -> Block {
    let s = l.state().unwrap();
    let prior = l.block(s.height).unwrap();
    let mut b = Block::new_template(
        &prior,
        miner,
        s.difficulty,
        calculate_block_reward(s.height + 1, s.total_mined),
    );
    b.header.timestamp = s.tip_timestamp + 5;
    b.minting_tx.timestamp = b.header.timestamp;
    let nonce = (0u64..)
        .find(|n| {
            pow::pow_value(&vm.hash(&pow::pow_preimage(
                *n,
                &b.header.prev_block_hash,
                &b.header.minter_view_key,
                &b.header.minter_spend_key,
            ))) < b.header.difficulty
        })
        .unwrap();
    b.header.nonce = nonce;
    b.minting_tx.nonce = nonce;
    b
}
fn store_block(out: &Path, b: &CandidateBlock) {
    fs::write(
        out.join(format!("{}.ctblock", b.native.height())),
        b.encode().unwrap(),
    )
    .unwrap();
}
fn anchor(l: &ConfidentialLedger) -> LedgerAnchor {
    let s = l.state().unwrap();
    let n = Network::Mainnet;
    assert!(s.height < ORIGIN_EPOCH_BLOCKS);
    LedgerAnchor {
        network: u32::from_le_bytes(n.magic_bytes()),
        genesis: Block::genesis_for_network(n).hash(),
        height: s.height,
        tip: s.tip_hash,
        epoch: 0,
        gross_issuance: s.total_mined,
    }
}
fn reopen_wallet(path: &Path) -> WalletKeys {
    let encrypted = EncryptedWallet::load(path).unwrap();
    WalletKeys::from_mnemonic(&encrypted.decrypt("local settlement fixture").unwrap()).unwrap()
}
fn funded_ring(l: &ConfidentialLedger, id: [u8; 32], outputs: u32) -> Vec<settled::SettledRecord> {
    let mut rows = Vec::new();
    for i in 0..outputs {
        let o = l.output(id, i).unwrap();
        rows.push(settled::SettledRecord::Payment {
            txid: id,
            index: i,
            created: o.height,
            bytes: o.bytes,
        });
    }
    for h in 1..=19 {
        let b = l.block(h).unwrap();
        let o = b.minting_tx.to_tx_output();
        rows.push(settled::SettledRecord::Reward(coinbase::CoinbaseRecord {
            block: b.hash(),
            height: h,
            amount: o.amount,
            public_key: o.public_key,
            target_key: o.target_key,
        }));
    }
    rows
}

#[test]
#[ignore = "mines a private confidential fork from retained validator checkpoints"]
fn settled_payments_survive_reopen_and_fund_new_blocks() {
    let db = PathBuf::from(env::var_os("CT_SETTLEMENT_SOURCE").unwrap());
    let dir = PathBuf::from(env::var_os("CT_SETTLEMENT_WORK").unwrap());
    let out = PathBuf::from(env::var_os("CT_SETTLEMENT_OUTPUT").unwrap());
    let funding = PathBuf::from(env::var_os("CT_COINBASE_PROOFS").unwrap());
    let n = Network::Mainnet;
    let source = Ledger::open_read_only_for_network(&db, n).unwrap();
    let initial = source.get_chain_state().unwrap();
    drop(source);
    let ledger_path = dir.join("candidate");
    let mut l = ConfidentialLedger::fork(&db, &ledger_path, n, initial.tip_hash).unwrap();
    assert_eq!(l.state().unwrap().height, 246);
    let payer = Wallet::fixture(2);
    let phrase = std::iter::repeat_n("abandon", 23)
        .chain(["art"])
        .collect::<Vec<_>>()
        .join(" ");
    let wallet_path = dir.join("recipient.wallet");
    EncryptedWallet::encrypt(&phrase, "local settlement fixture")
        .unwrap()
        .save(&wallet_path)
        .unwrap();
    let recipient = reopen_wallet(&wallet_path).pq_account_key().subaddress(7);
    let dataset = pow::FastHasher::new(pow::seed_key_for_height(247)).unwrap();
    let first = fs::read(funding.join("sixteen.tx")).unwrap();
    let mut txid = ConfidentialLedger::transaction_id(&first);
    let native = mine(&l, &payer.address, &dataset);
    let first_block = l.seal(native.clone(), vec![first.clone()]).unwrap();
    let ordinary = fs::read(funding.join("one.tx")).unwrap();
    let conflict = CandidateBlock {
        native: first_block.native.clone(),
        transfers: vec![first.clone(), ordinary],
    };
    assert!(l
        .apply(&conflict)
        .unwrap_err()
        .to_string()
        .contains("key image"));
    fs::write(out.join("conflict.ctblock"), conflict.encode().unwrap()).unwrap();
    assert!(l.output(txid, 0).is_err());
    assert_eq!(l.state().unwrap().tip_hash, initial.tip_hash);
    store_block(&out, &first_block);
    let results = std::thread::scope(|scope| {
        let a = scope.spawn(|| l.apply(&first_block));
        let b = scope.spawn(|| l.apply(&first_block));
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    drop(l);
    l = ConfidentialLedger::open(&ledger_path, n).unwrap();
    let early = funded_ring(&l, txid, 16);
    assert!(settled::from_records(anchor(&l), &early).is_err());
    let mut receipts =
        String::from("height\ttxid\tinputs\tinput_pico\tfee_pico\toutput_pico\tburn_pico\tpool\n");
    let mut last_total = 0u128;
    for i in 0..16 {
        let o = l.output(txid, i).unwrap();
        let c = Context {
            network: anchor(&l).network,
            genesis: anchor(&l).genesis,
            index: i,
            bridge_domains: &[],
        };
        let v = open(
            &c,
            &Output::decode(&o.bytes, &c).unwrap(),
            &payer.view,
            payer.address.spend_public_key(),
            &payer.kem,
        )
        .unwrap();
        last_total += u128::from(v.amount);
    }
    let display = |h: [u8; 32]| h.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(
        last_total + u128::from(first_block.native.lottery_summary.total_fees),
        800_000_000_000_000
    );
    receipts += &format!(
        "247\t{}\t16\t800000000000000\t{}\t{last_total}\t{}\t{}\n",
        display(txid),
        first_block.native.lottery_summary.total_fees,
        first_block.native.lottery_summary.amount_burned,
        l.lottery_pool().unwrap()
    );
    for generation in 1..=2 {
        for _ in 0..10 {
            let b = l
                .seal(mine(&l, &payer.address, &dataset), Vec::new())
                .unwrap();
            l.apply(&b).unwrap();
            store_block(&out, &b);
        }
        drop(l);
        l = ConfidentialLedger::open(&ledger_path, n).unwrap();
        let parent = settled::from_records(anchor(&l), &funded_ring(&l, txid, 16)).unwrap();
        let restored = reopen_wallet(&wallet_path).pq_account_key();
        let payee = if generation == 1 {
            &recipient
        } else {
            &payer.address
        };
        let payment = prepare_payment(&parent, 16, payee, |ctx, o| {
            let settled::SettledOutput::Payment(output) = o else {
                return Ok(None);
            };
            let recovered = if generation == 1 {
                recover_spend(ctx, output, &payer.view, &payer.spend, &payer.kem)
            } else {
                recover_spend(
                    ctx,
                    output,
                    restored.classical().view_private_key(),
                    &restored.classical().subaddress_spend_private(7),
                    restored.pq_kem_keypair(),
                )
            };
            recovered
                .map(Some)
                .map_err(|_| "failed to recover settled input".into())
        })
        .unwrap();
        let fee = payment.body.fee;
        let images: Vec<_> = payment.body.inputs.iter().map(|i| i.image).collect();
        let tx = sign_payment(&parent, payment).unwrap();
        txid = ConfidentialLedger::transaction_id(&tx);
        let b = l
            .seal(mine(&l, &payer.address, &dataset), vec![tx])
            .unwrap();
        l.apply(&b).unwrap();
        store_block(&out, &b);
        drop(l);
        l = ConfidentialLedger::open(&ledger_path, n).unwrap();
        let before = last_total;
        last_total = 0;
        for i in 0..16 {
            let o = l.output(txid, i).unwrap();
            let c = parent.terms.context(i as usize);
            let output = Output::decode(&o.bytes, &c).unwrap();
            let opening = if generation == 1 {
                let spend = restored.classical().subaddress_spend_private(7);
                recover_spend(
                    &c,
                    &output,
                    restored.classical().view_private_key(),
                    &spend,
                    restored.pq_kem_keypair(),
                )
                .unwrap()
                .0
            } else {
                open(
                    &c,
                    &output,
                    &payer.view,
                    payer.address.spend_public_key(),
                    &payer.kem,
                )
                .unwrap()
            };
            assert_eq!(opening.memo, Some([0x72; 66]));
            last_total += u128::from(opening.amount);
        }
        assert_eq!(before, last_total + u128::from(fee));
        assert_eq!(fee, b.native.lottery_summary.total_fees);
        for image in images {
            assert_eq!(l.spent_height(&image).unwrap(), Some(b.native.height()));
        }
        receipts += &format!(
            "{}\t{}\t16\t{before}\t{fee}\t{last_total}\t{}\t{}\n",
            b.native.height(),
            display(txid),
            b.native.lottery_summary.amount_burned,
            l.lottery_pool().unwrap()
        );
    }
    fs::write(out.join("payments.tsv"), receipts).unwrap();
}

#[test]
#[ignore = "replays a real ordinary spend against a conflicting confidential spend on a private fork"]
fn ordinary_and_confidential_spends_share_one_spent_set() {
    let db = PathBuf::from(env::var_os("CT_SETTLEMENT_SOURCE").unwrap());
    let before = PathBuf::from(env::var_os("CT_SETTLEMENT_BEFORE_SPEND").unwrap());
    let dir = PathBuf::from(env::var_os("CT_SETTLEMENT_WORK").unwrap());
    let out = PathBuf::from(env::var_os("CT_SETTLEMENT_OUTPUT").unwrap());
    let funding = PathBuf::from(env::var_os("CT_COINBASE_PROOFS").unwrap());
    let n = Network::Mainnet;
    let archive = Ledger::open_read_only_for_network(&db, n).unwrap();
    let historical = archive.get_block(54).unwrap();
    let before_hash = historical.header.prev_block_hash;
    let image = historical.transactions[0].key_images()[0];
    assert_eq!(archive.is_key_image_spent(&image).unwrap(), Some(54));
    drop(archive);
    let src = Ledger::open_read_only_for_network(&before, n).unwrap();
    assert_eq!(src.get_chain_state().unwrap().tip_hash, before_hash);
    assert_eq!(src.is_key_image_spent(&image).unwrap(), None);
    drop(src);
    let ledger_path = dir.join("competing-ledger");
    let l = ConfidentialLedger::fork(&before, &ledger_path, n, before_hash).unwrap();
    let transfer = fs::read(funding.join("before-public-spend.tx")).unwrap();
    let mut template = historical.clone();
    template.transactions.clear();
    let ct = l.seal(template, vec![transfer.clone()]).unwrap();
    let mut mixed = ct.clone();
    mixed.native.transactions = historical.transactions.clone();
    assert!(l
        .apply(&mixed)
        .unwrap_err()
        .to_string()
        .contains("key image"));
    fs::write(out.join("mixed.ctblock"), mixed.encode().unwrap()).unwrap();
    let prod_path = dir.join("production");
    fs::create_dir(&prod_path).unwrap();
    fs::copy(before.join("data.mdb"), prod_path.join("data.mdb")).unwrap();
    let prod = Ledger::open_for_network(&prod_path, n).unwrap();
    assert!(prod.add_block(&ct.native).is_err());
    assert_eq!(prod.get_chain_state().unwrap().tip_hash, before_hash);
    prod.add_block(&historical).unwrap();
    assert_eq!(prod.is_key_image_spent(&image).unwrap(), Some(54));
    assert_eq!(l.apply(&ct).unwrap(), ct.native.hash());
    store_block(&out, &ct);
    drop(l);
    let l = ConfidentialLedger::open(&ledger_path, n).unwrap();
    assert_eq!(l.spent_height(&image).unwrap(), Some(54));
    let vm = pow::FastHasher::new(pow::seed_key_for_height(55)).unwrap();
    let mut child = mine(&l, &Wallet::fixture(2).address, &vm);
    child.transactions = historical.transactions;
    let replay = l.seal(child, Vec::new()).unwrap();
    let error = l.apply(&replay).unwrap_err().to_string();
    assert!(error.contains("spent") && error.contains("54"), "{error}");
    fs::write(
        out.join("55-public-reuse.ctblock"),
        replay.encode().unwrap(),
    )
    .unwrap();
    assert_eq!(l.state().unwrap().tip_hash, ct.native.hash());
    assert_eq!(l.spent_height(&image).unwrap(), Some(54));
}
