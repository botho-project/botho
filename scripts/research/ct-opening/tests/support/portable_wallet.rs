// Public BIP39 interoperability vector. The output travels between test
// runtimes.
use bip39::{Language, Mnemonic, Seed};
use bth_account_keys::{AccountKey, ViewAccountKey, CHANGE_SUBADDRESS_INDEX};
use bth_core::slip10::Slip10KeyGenerator;
use bth_crypto_keys::RistrettoPublic;
use bth_crypto_pq::{derive_pq_keys_from_seed, PqKeyMaterial};
use bth_ct_opening_reference::{recover_spend, seal, Output, ViewScanner};

#[path = "context.rs"]
mod context;

#[path = "portable_profile.rs"]
mod profile;
use profile::{memo, phrase, AMOUNT, INDEX, SUBADDRESS};

fn keys() -> (AccountKey, PqKeyMaterial) {
    let mnemonic = Mnemonic::from_phrase(&phrase(), Language::English).unwrap();
    let seed = Seed::new(&mnemonic, "");
    let pq = derive_pq_keys_from_seed(seed.as_bytes().try_into().unwrap());
    let account = AccountKey::from(mnemonic.derive_slip10_key(0)).with_pq_public_keys(
        pq.kem_keypair.public_key().as_bytes().to_vec(),
        pq.sig_keypair.public_key().as_bytes().to_vec(),
    );
    (account, pq)
}

pub fn emit() -> Vec<u8> {
    let (account, _) = keys();
    let (out, _) = seal(
        &context::ctx(INDEX),
        &account.subaddress(SUBADDRESS),
        AMOUNT,
        Some(memo()),
        &[],
    )
    .unwrap();
    out.encode()
}

pub fn receive(raw: &[u8]) {
    let (account, pq) = keys();
    let ctx = context::ctx(INDEX);
    let out = Output::decode(raw, &ctx).unwrap();
    assert_eq!(out.encode(), raw);
    let view = ViewAccountKey::from(&account);
    let scan = ViewScanner::new(
        &view,
        &pq.kem_keypair,
        &[0, CHANGE_SUBADDRESS_INDEX, SUBADDRESS],
    );
    let (index, opening) = scan.scan(&ctx, &out).unwrap().unwrap();
    assert_eq!(index, SUBADDRESS);
    assert_eq!(opening.amount, AMOUNT);
    assert!(opening.memo == Some(memo()));
    let (checked, signing_key) = recover_spend(
        &ctx,
        &out,
        account.view_private_key(),
        &account.subaddress_spend_private(index),
        &pq.kem_keypair,
    )
    .unwrap();
    assert!(checked == opening);
    assert_eq!(
        &RistrettoPublic::from(&signing_key).to_bytes(),
        out.ring_member().target_key.as_bytes()
    );
}
