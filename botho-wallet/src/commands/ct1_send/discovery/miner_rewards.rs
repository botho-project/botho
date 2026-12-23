//! Wallet discovery and signing at the lottery emission boundaries.
use super::*;
use botho::block::{calculate_block_reward, Block, MintingTx};
use bth_address_codec::Network;
use bth_ct_opening_reference::{open, Context as OutputContext, Output};
use rand::{rngs::StdRng, SeedableRng};

const BTH: u64 = 1_000_000_000_000;
const PAYER: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PAYEE: &str = "ozone drill grab fiber curtain grace pudding thank cruise elder eight picnic";

// The two public RPCs serialize different values for the same reward outpoint.
fn reward_record(id: [u8; 32], mint: &MintingTx, amount: u64) -> Value {
    json!({"kind":"reward", "id":hex::encode(id), "index":0, "createdAt":mint.block_height,
        "amount":amount.to_string(), "publicKey":hex::encode(mint.public_key),
        "targetKey":hex::encode(mint.target_key), "kemCiphertext":mint.kem_ciphertext.as_ref().map(hex::encode)})
}

fn scan_mint(
    history: &mut History,
    id: [u8; 32],
    mint: &MintingTx,
    keys: &WalletKeys,
    scanner: &WalletScanner<'_>,
) -> Result<()> {
    let page = Page {
        height: mint.block_height,
        offset: 0,
        block: hex::encode(id),
        parent: hex::encode(mint.prev_block_hash),
        next_offset: None,
        records: vec![serde_json::from_value(reward_record(
            id,
            mint,
            mint.reward,
        ))?],
        key_images: Vec::new(),
    };
    history.scan_page(
        page,
        id,
        funding::network_magic(Network::Mainnet),
        decode(Network::Mainnet.genesis_hash())?,
        keys,
        scanner,
    )
}

#[test]
fn gross_epoch_issuance_and_owned_payout_follow_each_halving() -> Result<()> {
    let keys = WalletKeys::from_mnemonic(PAYER)?;
    let scanner = WalletScanner::new(&keys);
    let halving = botho::monetary::mainnet_policy().halving_interval;
    for (height, share_bps) in [
        (halving - 1, 0),
        (halving, 1000),
        (halving * 2, 2000),
        (halving * 3, 3000),
        (halving * 4, 4000),
        (halving * 5, 5000),
        (halving * 6, 5000),
    ] {
        let gross = calculate_block_reward(height, 611_009_950 * u128::from(BTH));
        let payout = gross - (u128::from(gross) * share_bps / 10_000) as u64;
        let mint = MintingTx::new(height, gross, &keys.pq_public_address(), [0; 32], 1, 0);
        let mut history = History::default();
        scan_mint(&mut history, [1; 32], &mint, &keys, &scanner)?;
        assert_eq!(mint.to_tx_output().amount, payout);
        assert_eq!(
            history.epochs[&(height / ORIGIN_EPOCH_BLOCKS)].issued,
            u128::from(gross)
        );
        assert_eq!(
            history.owned.values().map(|r| r.2).collect::<Vec<_>>(),
            [payout]
        );
    }
    Ok(())
}

#[test]
fn automatically_selected_mining_rewards_fund_a_post_halving_payment() -> Result<()> {
    let payer = WalletKeys::from_mnemonic(PAYER)?;
    let payee = WalletKeys::from_mnemonic(PAYEE)?;
    let scanner = WalletScanner::new(&payer);
    let network = Network::Mainnet;
    let first = botho::monetary::mainnet_policy().halving_interval;
    let mut block = Block::genesis_for_network(funding::chain_network(network));
    // Start the fixture at the first halving. Proof verification below uses the
    // actual output of each native mint as its funding context.
    block.header.height = first - 1;
    let mut history = History::default();
    let mut funding = BTreeMap::new();
    let mut gross_issuance = 0u128;
    for offset in 0..340 {
        let height = first + offset;
        let recipient = if matches!(offset, 32 | 72) {
            &payer
        } else {
            &payee
        };
        let reward = calculate_block_reward(height, gross_issuance);
        gross_issuance += u128::from(reward);
        block = Block::new_template(&block, &recipient.pq_public_address(), 1, reward);
        let id = block.hash();
        let mint = &block.minting_tx;
        scan_mint(&mut history, id, mint, &payer, &scanner)?;
        funding.insert((id, 0), reward_record(id, mint, mint.to_tx_output().amount));
    }
    let epoch = first / ORIGIN_EPOCH_BLOCKS;
    assert_eq!(history.epochs[&epoch].issued, gross_issuance);
    assert_eq!(history.owned.len(), 2);
    let anchor = LedgerAnchor {
        height: block.height(),
        tip: block.hash(),
        genesis: decode(network.genesis_hash())?,
        network: funding::network_magic(network),
        epoch,
        gross_issuance,
    };
    let amount = 23 * BTH;
    let plan = history.choose(
        anchor,
        amount,
        &FeeLimit { max_fee: None },
        &mut StdRng::seed_from_u64(42),
    )?;
    let records = plan
        .public
        .iter()
        .map(|o| Ok(funding[&o.binary()?].clone()))
        .collect::<Result<Vec<_>>>()?;
    let context: funding::Context = serde_json::from_value(json!({
        "committee":hex::encode([0;32]), "networkMagic":anchor.network, "genesis":network.genesis_hash(),
        "parent":hex::encode(anchor.tip), "height":anchor.height, "originEpoch":epoch,
        "grossIssuance":gross_issuance.to_string(), "records":records,
    }))?;
    let (anchor, records, inputs) =
        context.recover(anchor.tip, network, &plan, &payer, &scanner)?;
    let signed = bth_ct1_archive::sign_wallet_payment(
        anchor,
        &records,
        inputs,
        &payee.pq_public_address(),
        amount,
        &payer.pq_public_address(),
    )
    .map_err(anyhow::Error::msg)?;
    assert_eq!(plan.rings.len(), 2);
    let verified = bth_ct1_archive::verify_settled_transfer(anchor, &records, &signed.wire)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(verified.fee, signed.fee);
    assert_eq!(verified.key_images.len(), 2);
    assert_eq!(verified.encrypted_outputs.len(), 2);
    for (index, (wallet, expected)) in [(&payee, amount), (&payer, signed.change)]
        .into_iter()
        .enumerate()
    {
        let ctx = OutputContext {
            network: anchor.network,
            genesis: anchor.genesis,
            index: index as u32,
            bridge_domains: &[],
        };
        let output =
            Output::decode(&verified.encrypted_outputs[index], &ctx).expect("verified output");
        let opening = open(
            &ctx,
            &output,
            wallet.account_key().view_private_key(),
            wallet.pq_public_address().spend_public_key(),
            wallet.pq_account_key().pq_kem_keypair(),
        )
        .expect("wallet opens its destination output");
        assert_eq!(opening.amount, expected);
    }
    assert_eq!(amount + signed.fee + signed.change, 45 * BTH);
    eprintln!(
        "height={} inputs={} paid={amount} fee={} change={} gross_issuance={gross_issuance}",
        anchor.height,
        plan.rings.len(),
        signed.fee,
        signed.change
    );
    Ok(())
}
