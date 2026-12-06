//! Counterfactual wallet inventories on a common synthetic public history.
use super::*;
use rand::{rngs::StdRng, SeedableRng};
use std::io::{BufWriter, Write};

mod epochs;
mod matched_returns;
mod ring_composition;

const BTH: u64 = 1_000_000_000_000;
const TIP: u64 = 17_290;
const ISSUED: u128 = 863_950 * BTH as u128;

fn denominations(wealth: u64, inventory: &str) -> Vec<u64> {
    match inventory {
        "one_output" => vec![wealth * BTH],
        "ten_equal" => vec![wealth * BTH / 10; 10],
        "ten_bth_outputs" => vec![10 * BTH; (wealth / 10) as usize],
        "reserve_and_change" => {
            let mut notes = vec![8 * BTH / 10; 10];
            notes.push((wealth - 8) * BTH);
            notes
        }
        _ => unreachable!(),
    }
}

// Encode height and transaction ordinal in fixture IDs. The reward has ordinal
// zero. All wallets see the same 100 potential receipts and background traffic.
fn history(notes: &[u64], extra_payments: u32) -> (History, BTreeMap<Id, u64>) {
    let mut funds = History::default();
    let pool = funds.epochs.entry(0).or_default();
    pool.issued = ISSUED;
    let mut values = BTreeMap::new();
    let mut receipt = 0;
    for height in 15_280u64..17_280 {
        let mut hash = [0u8; 32];
        hash[..8].copy_from_slice(&height.to_le_bytes());
        let has_receipt = (16_480..16_680).contains(&height) && height % 2 == 0;
        pool.members.push(Member {
            id: (hash, 0),
            height,
            weight: 1_000_000,
        });
        let transactions = extra_payments + u32::from(has_receipt);
        for tx in 1..=transactions {
            hash[8..12].copy_from_slice(&tx.to_le_bytes());
            if has_receipt && tx == transactions {
                if let Some(&value) = notes.get(receipt) {
                    funds.owned.insert(hash, (0, pool.members.len(), value));
                    values.insert((hash, 0), value);
                }
                receipt += 1;
            }
            for index in 0..2 {
                pool.members.push(Member {
                    id: (hash, index),
                    height,
                    weight: 950_000,
                });
            }
        }
    }
    assert_eq!(receipt, 100);
    assert_eq!(notes.len(), values.len());
    (funds, values)
}

fn price(plan: &Plan, at: LedgerAnchor, values: &BTreeMap<Id, u64>, amount: u64) -> (u64, u64) {
    let mut principal = 0u128;
    let mut charges = 0u128;
    for ring in &plan.rings {
        let value = values[&ring.spend.binary().unwrap()];
        let members = ring
            .ring
            .iter()
            .map(|p| p.binary().unwrap())
            .collect::<Vec<_>>();
        let oldest = members
            .iter()
            .map(|(id, _)| u64::from_le_bytes(id[..8].try_into().unwrap()))
            .min()
            .unwrap();
        let weight = if members.iter().any(|(id, _)| id[8..12] == [0; 4]) {
            1_000_000
        } else {
            950_000
        };
        charges += u128::from(wallet_input_charge(at, value, weight, oldest).unwrap());
        principal += u128::from(value);
    }
    let (fee, change) = wallet_quote(principal, amount, plan.rings.len(), charges).unwrap();
    assert_eq!(
        principal,
        u128::from(amount) + u128::from(change) + u128::from(fee)
    );
    assert_eq!(plan.public.len(), plan.rings.len() * 20);
    (fee, change)
}

#[test]
#[ignore = "writes the wallet selection study to BOTHO_CT_WALLET_CAP_CSV"]
fn capped_wallet_inventories() {
    let path = std::env::var_os("BOTHO_CT_WALLET_CAP_CSV").expect("set BOTHO_CT_WALLET_CAP_CSV");
    let mut f = BufWriter::new(std::fs::File::create(path).unwrap());
    writeln!(f,"extra_payments_per_block,wealth_bth,inventory,amount_pico,seed,cap_pico,original_inputs,original_fee_pico,original_passed,candidate_inputs,candidate_fee_pico,candidate_change_pico").unwrap();
    let at = LedgerAnchor {
        network: 0,
        genesis: [0; 32],
        tip: [1; 32],
        height: TIP,
        epoch: 0,
        gross_issuance: ISSUED,
    };
    for traffic in [0, 3] {
        for wealth in [100, 1000] {
            for inventory in [
                "one_output",
                "ten_equal",
                "ten_bth_outputs",
                "reserve_and_change",
            ] {
                let notes = denominations(wealth, inventory);
                assert_eq!(notes.iter().sum::<u64>(), wealth * BTH);
                let (funds, values) = history(&notes, traffic);
                for amount in [BTH / 2, BTH, 5 * BTH, 10 * BTH, 50 * BTH] {
                    for seed in 0..8 {
                        let select = |cap| {
                            funds
                                .choose(
                                    at,
                                    amount,
                                    &FeeLimit { max_fee: cap },
                                    &mut StdRng::seed_from_u64(seed),
                                )
                                .map_err(|e| {
                                    let message = e.to_string();
                                    assert!(
                                        message.starts_with("No same-epoch set")
                                            || message.contains("exceeds --max-fee"),
                                        "{message}"
                                    );
                                })
                                .ok()
                                .map(|plan| {
                                    let (fee, change) = price(&plan, at, &values, amount);
                                    (plan.rings.len(), fee, change)
                                })
                        };
                        let original = select(None);
                        let (n0, f0, _) = original.unwrap_or_default();
                        for cap in BTreeSet::from([51 * BTH / 100, BTH, amount / 10]) {
                            let passed = original.is_some() && f0 <= cap;
                            let candidate = select(Some(cap));
                            let (n1, f1, c1) = candidate.unwrap_or_default();
                            assert!(f1 <= cap);
                            if passed {
                                assert_eq!(candidate, original);
                            }
                            writeln!(f,"{traffic},{wealth},{inventory},{amount},{seed},{cap},{n0},{f0},{passed},{n1},{f1},{c1}").unwrap();
                        }
                    }
                }
            }
        }
    }
    f.flush().unwrap();
}
