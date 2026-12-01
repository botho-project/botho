//! Inactive ordinary CT1 output interoperability for a restored standalone
//! wallet.
#![cfg(feature = "pq")]

#[path = "../../scripts/research/ct-opening/tests/support/wallet_records.rs"]
mod wallet_records;

use botho_wallet::{EncryptedWallet, WalletKeys};
use bth_account_keys::{ViewAccountKey, CHANGE_SUBADDRESS_INDEX};
use bth_address_codec::{encode_address, Network};
use bth_crypto_keys::RistrettoPublic;
use bth_ct_opening_reference::{recover_spend, Output, ViewScanner};
use std::path::Path;
use wallet_records::{ctx, records, Payment};

fn check_receiving(browser: bool) {
    let wallet = WalletKeys::generate().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wallet");
    let mut encrypted = EncryptedWallet::encrypt(wallet.mnemonic_phrase(), "ct1-test").unwrap();
    encrypted.network = "botho-testnet".into();
    encrypted.save(&file).unwrap();
    let phrase = EncryptedWallet::load(&file)
        .unwrap()
        .decrypt("ct1-test")
        .unwrap();
    let restored = WalletKeys::from_mnemonic(&phrase).unwrap();
    let keys = restored.pq_account_key();
    let view = ViewAccountKey::from(restored.account_key());
    let tracked = [0, CHANGE_SUBADDRESS_INDEX, 7];
    let scanner = ViewScanner::new(&view, keys.pq_kem_keypair(), &tracked);
    let other = WalletKeys::generate().unwrap();
    let mut raw_memo = [0; 66];
    raw_memo[..2].copy_from_slice(&[2, 0]);
    for (i, byte) in raw_memo[2..].iter_mut().enumerate() {
        *byte = (i * 31) as u8;
    }

    let addresses = [
        wallet.public_address_string(Network::Testnet).unwrap(),
        encode_address(&wallet.account_key().change_subaddress(), Network::Testnet).unwrap(),
        encode_address(&wallet.account_key().subaddress(7), Network::Testnet).unwrap(),
        encode_address(&wallet.account_key().subaddress(8), Network::Testnet).unwrap(),
        other.public_address_string(Network::Testnet).unwrap(),
    ];
    let amounts = [0, (1 << 53) + 1, u64::MAX, 400, 500];
    let payments: Vec<_> = addresses
        .into_iter()
        .enumerate()
        .map(|(i, address)| Payment {
            address,
            index: i as u32 + 2,
            amount: amounts[i],
            memo: (i == 2).then_some(raw_memo),
        })
        .collect();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let wires = records(&payments, browser, &root);
    for (i, (wire, payment)) in wires.iter().zip(&payments).enumerate() {
        let context = ctx(payment.index);
        let output = Output::decode(wire, &context).unwrap();
        let found = scanner.scan(&context, &output).unwrap();
        if i >= tracked.len() {
            assert!(found.is_none());
            continue;
        }
        let (index, opening) = found.unwrap();
        assert_eq!(index, tracked[i]);
        assert_eq!(opening.amount, payment.amount);
        assert!(opening.memo == payment.memo);
        let (spend_opening, key) = recover_spend(
            &context,
            &output,
            restored.account_key().view_private_key(),
            &restored.account_key().subaddress_spend_private(index),
            keys.pq_kem_keypair(),
        )
        .unwrap();
        assert!(spend_opening == opening);
        assert_eq!(
            &RistrettoPublic::from(&key).to_bytes(),
            output.ring_member().target_key.as_bytes()
        );
        let mut other_chain = ctx(payment.index);
        other_chain.genesis[0] ^= 1;
        assert!(scanner.scan(&other_chain, &output).is_err());
    }
}

#[test]
fn restored_wallet_scans_and_recovers_ordinary_records() {
    check_receiving(false);
}

#[test]
#[ignore = "requires the CT1 web_vectors WASM package and Chromium"]
fn restored_wallet_scans_browser_records() {
    check_receiving(true);
}

#[path = "../../scripts/research/ct-opening/tests/support/portable_profile.rs"]
mod profile;

#[test]
#[ignore = "requires CT1_RECORD_DIR for cross-runtime fixture exchange"]
fn exchange_portable_wallet_records() {
    use std::{
        fs,
        io::{ErrorKind, Write},
    };

    let dir =
        std::path::PathBuf::from(std::env::var_os("CT1_RECORD_DIR").expect("set CT1_RECORD_DIR"));
    let wallet = WalletKeys::from_mnemonic(&profile::phrase()).unwrap();
    let keys = wallet.pq_account_key();
    let account = wallet.account_key();
    let view = ViewAccountKey::from(account);
    let scanner = ViewScanner::new(
        &view,
        keys.pq_kem_keypair(),
        &[0, CHANGE_SUBADDRESS_INDEX, profile::SUBADDRESS],
    );
    let ctx = ctx(profile::INDEX);
    let uri = encode_address(&account.subaddress(profile::SUBADDRESS), Network::Testnet).unwrap();
    let (recipient, network) = bth_address_codec::decode_address(&uri).unwrap();
    assert_eq!(network, Network::Testnet);
    let (out, _) = bth_ct_opening_reference::seal(
        &ctx,
        &recipient,
        profile::AMOUNT,
        Some(profile::memo()),
        &[],
    )
    .unwrap();
    let mut staged = tempfile::NamedTempFile::new_in(&dir).unwrap();
    staged.write_all(&out.encode()).unwrap();
    if let Err(err) = staged.persist_noclobber(dir.join("standalone.ct1")) {
        assert_eq!(
            err.error.kind(),
            ErrorKind::AlreadyExists,
            "publishing the wallet fixture"
        );
    }
    let mut count = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "ct1") {
            continue;
        }
        let out = Output::decode(&fs::read(path).unwrap(), &ctx).unwrap();
        let (index, opened) = scanner.scan(&ctx, &out).unwrap().unwrap();
        assert_eq!(index, profile::SUBADDRESS);
        assert_eq!(opened.amount, profile::AMOUNT);
        assert!(opened.memo == Some(profile::memo()));
        let (verified, key) = recover_spend(
            &ctx,
            &out,
            account.view_private_key(),
            &account.subaddress_spend_private(index),
            keys.pq_kem_keypair(),
        )
        .unwrap();
        assert!(opened == verified);
        assert_eq!(
            &RistrettoPublic::from(&key).to_bytes(),
            out.ring_member().target_key.as_bytes()
        );
        count += 1;
    }
    println!("Recovered {count} portable wallet records.");
    assert!(count > 0);
}
