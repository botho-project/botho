//! File-backed wallet recovery against the inactive, proof-verified CT1
//! journal.
use super::*;
use botho_wallet::{EncryptedWallet, WalletKeys};
use bth_account_keys::{QuantumSafeAccountKey, ViewAccountKey, CHANGE_SUBADDRESS_INDEX};
use bth_address_codec::{decode_address, encode_address, Network};
use bth_ct_opening_reference::ViewScanner;
use std::{env, fs};

// Both phrases are published BIP39 test vectors, used only on the fixture
// ledger.
const SENDER: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
const RECEIVER: &str = "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title";
const PASSWORD: &str = "public fixture wallet";
const TRACKED: [u64; 3] = [0, 7, CHANGE_SUBADDRESS_INDEX];

fn publish_address(file: &Path, phrase: &str, index: u64) -> Fallible<String> {
    let wallet = WalletKeys::from_mnemonic(phrase)?;
    let mut encrypted = EncryptedWallet::encrypt(wallet.mnemonic_phrase(), PASSWORD)?;
    encrypted.network = "botho-testnet".into();
    encrypted.save(file)?;
    Ok(encode_address(
        &wallet.account_key().subaddress(index),
        Network::Testnet,
    )?)
}

fn restore(file: &Path) -> Fallible<WalletKeys> {
    let encrypted = EncryptedWallet::load(file)?;
    assert_eq!(encrypted.address_network()?, Network::Testnet);
    Ok(WalletKeys::from_mnemonic(&encrypted.decrypt(PASSWORD)?)?)
}

fn address(text: &str) -> Fallible<PublicAddress> {
    let (recipient, network) = decode_address(text)?;
    assert_eq!(network, Network::Testnet);
    Ok(recipient)
}

struct TrackedWallet<'a> {
    keys: &'a QuantumSafeAccountKey,
    scanner: ViewScanner<'a>,
}

impl TrackedWallet<'_> {
    fn recover(
        &self,
        ctx: &Context<'_>,
        output: &Output,
    ) -> Result<Option<(u64, Opening, RistrettoPrivate)>, String> {
        let Some((index, opening)) = self
            .scanner
            .scan(ctx, output)
            .map_err(|_| "view scan failed")?
        else {
            return Ok(None);
        };
        let account = self.keys.classical();
        let (verified, key) = recover_spend(
            ctx,
            output,
            account.view_private_key(),
            &account.subaddress_spend_private(index),
            self.keys.pq_kem_keypair(),
        )
        .map_err(|_| "spend key recovery failed")?;
        if verified != opening {
            return Err("view and spend openings differ".into());
        }
        Ok(Some((index, opening, key)))
    }

    fn receipts(&self, parent: &Parent) -> Fallible<Vec<Receipt>> {
        let mut result = Vec::new();
        for (&id, record) in &parent.coins {
            if let Some((index, opening, key)) =
                self.recover(&context(id.1 as usize), &record.output)?
            {
                assert!(opening.memo == Some([0x72; 66]));
                let image = *KeyImage::from(&key).as_bytes();
                result.push(Receipt {
                    id,
                    index,
                    amount: opening.amount,
                    image,
                    spent: parent.spent.contains(&image),
                });
            }
        }
        Ok(result)
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Receipt {
    id: Outpoint,
    index: u64,
    amount: u64,
    image: [u8; 32],
    spent: bool,
}

fn total(receipts: &[Receipt]) -> u128 {
    receipts
        .iter()
        .filter(|r| !r.spent)
        .map(|r| u128::from(r.amount))
        .sum()
}

#[test]
fn restored_standalone_wallet_spends_two_subaddresses() -> Fallible<()> {
    let dir = tempfile::tempdir()?;
    let sender_file = dir.path().join("sender.wallet");
    let receiver_file = dir.path().join("receiver.wallet");
    let numbered_address = publish_address(&sender_file, SENDER, 7)?;
    let default_address = restore(&sender_file)?.public_address_string(Network::Testnet)?;
    let change_address = publish_address(&receiver_file, RECEIVER, CHANGE_SUBADDRESS_INDEX)?;
    let funding = bank();
    let db = dir.path().join("journal");
    fs::create_dir(&db)?;
    let journal = Journal::open(&db)?;
    let mut parent = journal.initialize(&funding)?;
    let anchor = parent.id;
    let mut deposits = Vec::new();
    for uri in [default_address, numbered_address] {
        let payment = prepare_for(&parent, 1, &Wallet::fixture(1), &address(&uri)?)?;
        let tx = sign_payment(&parent, payment)?;
        deposits.push((transaction_id(&tx), 0));
        journal.append(&mut parent, &[&tx])?;
    }
    for _ in 0..10 {
        journal.append(&mut parent, &[])?;
    }
    let checkpoint = parent.id;
    drop(parent);
    drop(journal);

    let journal = Journal::open(&db)?;
    let mut parent = journal.restore(&anchor)?;
    assert_eq!(parent.id, checkpoint);
    let keys = restore(&sender_file)?.pq_account_key();
    let view = ViewAccountKey::from(keys.classical());
    let payer = TrackedWallet {
        keys: &keys,
        scanner: ViewScanner::new(&view, keys.pq_kem_keypair(), &TRACKED),
    };
    let before = payer.receipts(&parent)?;
    assert_eq!(before.len(), 2);
    for (id, index) in deposits.iter().zip([0, 7]) {
        assert!(before
            .iter()
            .any(|r| r.id == *id && r.index == index && !r.spent && r.amount > 0));
    }
    let receiver_keys = restore(&receiver_file)?.pq_account_key();
    let receiver_view = ViewAccountKey::from(receiver_keys.classical());
    let payee = TrackedWallet {
        keys: &receiver_keys,
        scanner: ViewScanner::new(&receiver_view, receiver_keys.pq_kem_keypair(), &TRACKED),
    };
    assert!(payee.receipts(&parent)?.is_empty());
    let payment = prepare_payment(&parent, 2, &address(&change_address)?, |ctx, out| {
        Ok(payer
            .recover(ctx, out)?
            .map(|(_, opening, key)| (opening, key)))
    })?;
    let tx = sign_payment(&parent, payment)?;
    let body = checked_body(&parent, &tx)?.0;
    let expected_images: BTreeSet<_> = before.iter().map(|r| r.image).collect();
    assert_eq!(
        body.inputs.iter().map(|i| i.image).collect::<BTreeSet<_>>(),
        expected_images
    );
    journal.append(&mut parent, &[&tx])?;
    let accepted = journal.restore(&anchor)?;
    let after = payer.receipts(&accepted)?;
    assert_eq!(after.len(), 2);
    assert!(after.iter().all(|r| r.spent));
    let received = payee.receipts(&accepted)?;
    assert_eq!(received.len(), 2);
    for (i, r) in received.iter().enumerate() {
        assert_eq!(r.id, (transaction_id(&tx), i as u32));
        assert_eq!(r.index, CHANGE_SUBADDRESS_INDEX);
        assert!(!r.spent && r.amount > 0);
    }
    assert_eq!(total(&before), total(&received) + u128::from(body.fee));
    journal.disconnect(&accepted.id)?;
    let mut rolled_back = journal.restore(&anchor)?;
    assert_eq!(rolled_back.id, checkpoint);
    assert_eq!(payer.receipts(&rolled_back)?, before);
    assert!(payee.receipts(&rolled_back)?.is_empty());
    journal.append(&mut rolled_back, &[&tx])?;
    let replayed = journal.restore(&anchor)?;
    assert_eq!(replayed.id, accepted.id);
    assert_eq!(payer.receipts(&replayed)?, after);
    assert_eq!(payee.receipts(&replayed)?, received);

    if let Some(dir) = env::var_os("CT_RESTORED_WALLET_EXPORT") {
        let dir = std::path::PathBuf::from(dir);
        fs::create_dir(&dir)?;
        fs::write(dir.join("funding.bin"), funding)?;
        let reader = journal.env.read_txn()?;
        for row in journal.blocks.iter(&reader)? {
            let (height, bytes) = row?;
            fs::write(dir.join(format!("{height}.block")), bytes)?;
        }
        fs::write(dir.join("tip.hex"), trials::hex(&replayed.id))?;
    }
    println!(
        "RESTORED_WALLET start={} fee={} received={} spent_inputs={} blocks={} tip={}",
        total(&before),
        body.fee,
        total(&received),
        expected_images.len(),
        replayed.height - HEIGHT,
        trials::hex(&replayed.id)
    );
    Ok(())
}

/// Produce a CT1 payment to the exact numbered address issued by the old PQ
/// wallet.
#[test]
fn verified_archive_includes_a_previously_issued_customer_address() -> Fallible<()> {
    use super::super::archive::VerifiedArchive;
    let owner = WalletKeys::from_mnemonic(SENDER)?;
    let legacy = QuantumSafeAccountKey::legacy_classical_from_mnemonic(SENDER);
    let account = owner.account_key();
    let address = legacy.subaddress(7).with_pq_keys(
        account.kem_public_key().to_vec(),
        account.dsa_public_key().to_vec(),
    );
    let issued = encode_address(&address, Network::Testnet)?;
    // Digest from the upstream-generated historical-receive-outputs.json fixture.
    assert_eq!(
        trials::hex(&hash(&[issued.as_bytes()])),
        "fba318a45d64de11ca8ce03491c2ce1a13c919cddaf28e226513653274e20108",
    );
    let funding = bank();
    let parent = Parent::from_snapshot(&funding, HEIGHT)?;
    let tx = sign_payment(
        &parent,
        prepare_for(&parent, 1, &Wallet::fixture(1), &address)?,
    )?;
    let (body, _) = checked_body(&parent, &tx)?;
    let keys = owner.pq_account_key();
    let (opening, spend_key) = recover_spend(
        &context(0),
        &body.outputs[0],
        legacy.view_private_key(),
        &legacy.subaddress_spend_private(7),
        keys.pq_kem_keypair(),
    )
    .map_err(|_| "historical spend key")?;
    let block = block_bytes(&parent, &[&tx])?;
    let mut archive = VerifiedArchive::open(&funding, parent.id)?;
    archive.append(&block)?;
    assert!(!archive.is_spent(KeyImage::from(&spend_key).as_bytes()));
    let tip = archive.tip();
    let count = archive.outputs().count();
    assert!(archive.append(&block).is_err());
    assert_eq!((archive.tip(), archive.outputs().count()), (tip, count));
    if let Some(dir) = env::var_os("CT_HISTORICAL_ARCHIVE_EXPORT") {
        let dir = std::path::PathBuf::from(dir);
        fs::create_dir(&dir)?;
        fs::write(dir.join("funding.bin"), funding)?;
        fs::write(dir.join(format!("{HEIGHT}.block")), block)?;
        fs::write(dir.join("funding.hex"), trials::hex(&parent.id))?;
        fs::write(dir.join("tip.hex"), trials::hex(&tip))?;
        fs::write(dir.join("amount.txt"), opening.amount.to_string())?;
        fs::write(dir.join("txid.hex"), trials::hex(&transaction_id(&tx)))?;
    }
    Ok(())
}
