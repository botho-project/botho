//! Export the public fields needed to replay the private November endurance
//! draws.
use botho::{consensus::lottery_seed_v2, ledger::Ledger};
use serde_json::json;
use std::{
    env,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

#[test]
#[ignore = "requires a disposable copy of the archived November endurance ledger"]
fn export() {
    let path = env::var("BOTHO_AWARD_LEDGER").unwrap();
    let ledger = Ledger::open(Path::new(&path)).unwrap();
    let tip = ledger.get_block(7772).unwrap();
    assert_eq!(
        hex::encode(tip.hash()),
        "8dd3361c88bea2cffb12256de955cfe94bd84e2a47803c25b8b21d6e30f950f9"
    );
    let mut output = BufWriter::new(File::create(env::var("BOTHO_AWARD_TRACE").unwrap()).unwrap());
    let mut carry = 0_u128;
    let mut parent = None::<botho::block::BlockHeader>;
    for height in 0..=tip.height() {
        let block = ledger.get_block(height).unwrap();
        let summary = &block.lottery_summary;
        // For empty draws the stored seed may be zero. A counterfactual with
        // carry needs the real seed even when the original block paid nothing.
        let seed = if summary.lottery_seed != [0; 32] {
            summary.lottery_seed
        } else if let Some(header) = &parent {
            lottery_seed_v2(&header.pow_hash(), &header.prev_block_hash, height)
        } else {
            [0; 32]
        };
        carry += u128::from(summary.total_fees - summary.amount_burned)
            + u128::from(block.minting_tx.lottery_emission_share());
        carry = carry
            .checked_sub(u128::from(summary.pool_distributed))
            .unwrap();
        let transactions: Vec<_> = block
            .transactions
            .iter()
            .map(|tx| {
                let amounts: Vec<_> = tx.outputs.iter().map(|o| o.amount).collect();
                (hex::encode(tx.hash()), amounts)
            })
            .collect();
        let awards: Vec<_> = block
            .lottery_outputs
            .iter()
            .map(|o| (hex::encode(o.winner_utxo_id()), o.payout))
            .collect();
        assert_eq!(
            block.transactions.iter().map(|tx| tx.fee).sum::<u64>(),
            summary.total_fees
        );
        let row = json!({
            "height": height, "block": hex::encode(block.hash()), "seed": hex::encode(seed),
            "reward": block.minting_tx.reward, "emission": block.minting_tx.lottery_emission_share(),
            "fees": summary.total_fees, "burn": summary.amount_burned, "paid": summary.pool_distributed,
            "transactions": transactions, "awards": awards,
        });
        serde_json::to_writer(&mut output, &row).unwrap();
        writeln!(output).unwrap();
        parent = Some(block.header);
    }
    if tip.height() == ledger.get_tip().unwrap().height() {
        assert_eq!(carry, ledger.get_lottery_pool().unwrap());
    }
    output.flush().unwrap();
}
