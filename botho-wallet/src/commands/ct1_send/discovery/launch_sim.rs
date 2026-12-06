//! First-epoch mining inventories before any confidential payment outputs
//! exist. Each draw uses the production selector. New rewards accrue to the
//! origin epoch until it closes. Repricing keeps the already selected ring
//! fixed.
use super::*;
use rand::{rngs::StdRng, SeedableRng};

const BTH: u64 = 1_000_000_000_000;
const REWARD: u64 = 50 * BTH;

/// Counterfactual ownership labels are for measurement only. The selector
/// receives its own inventory and the same public history in each case.
fn holder(portfolio: &str, minted: u64, rewards: u64) -> u64 {
    match portfolio {
        "all" => 0,
        "one_in_ten" => minted % 10,
        "half" | "one_in_twenty" if minted % 2 == 0 => 0,
        "half" | "one_in_twenty" => (minted % 20) / 2 + 1,
        "first_only" => u64::from(minted != 1),
        "middle_only" => u64::from(minted != rewards / 2),
        _ => unreachable!(),
    }
}

#[test]
#[ignore = "run the private launch inventory simulation with --nocapture"]
fn launch_inventory_reviews() {
    for height in [110u64, 200, 201, 210, 230, 250, 500, 1_000, 5_000, 17_500] {
        let rewards = height.min(ORIGIN_EPOCH_BLOCKS - 1);
        for (owner, buyer) in [
            ("all", 0),
            ("one_in_ten", 1),
            ("half", 0),
            ("one_in_twenty", 1),
            ("first_only", 0),
            ("middle_only", 0),
        ] {
            let mut history = History::default();
            let pool = history.epochs.entry(0).or_default();
            pool.issued = u128::from(rewards) * u128::from(REWARD);
            for minted in 1..=rewards {
                let mut id = [0; 32];
                id[..8].copy_from_slice(&minted.to_le_bytes());
                pool.members.push(Member {
                    id: (id, 0),
                    height: minted,
                    weight: 1_000_000,
                });
                if holder(owner, minted, rewards) == buyer {
                    history.owned.insert(id, (0, minted as usize - 1, REWARD));
                }
            }
            let anchor = LedgerAnchor {
                network: 0,
                genesis: [0; 32],
                tip: [1; 32],
                epoch: 0,
                height,
                gross_issuance: pool.issued,
            };
            let mut quoted = 0;
            let mut distinct_holders = 0;
            let mut largest_holder_members: usize = 0;
            let mut same = [0; 2];
            let mut fees = std::collections::BTreeSet::new();
            for seed in 0..128 {
                match history.choose(
                    anchor,
                    4 * BTH,
                    &FeeLimit { max_fee: None },
                    &mut StdRng::seed_from_u64(seed),
                ) {
                    Err(reason) => assert!(reason.to_string().starts_with("No same-epoch set")),
                    Ok(plan) => {
                        let heights: Vec<u64> = plan
                            .public()
                            .iter()
                            .map(|p| {
                                u64::from_le_bytes(p.binary().unwrap().0[..8].try_into().unwrap())
                            })
                            .collect();
                        assert_eq!(heights.len(), 20);
                        let mut counts = BTreeMap::new();
                        for &minted in &heights {
                            *counts.entry(holder(owner, minted, rewards)).or_insert(0) += 1;
                        }
                        distinct_holders += counts.len();
                        largest_holder_members += *counts.values().max().unwrap();
                        let oldest = *heights.iter().min().unwrap();
                        let fee = price(height, oldest);
                        fees.insert(fee);
                        quoted += 1;
                        for (idx, steps) in [2, 6].iter().enumerate() {
                            if price(height + steps, oldest) == fee {
                                same[idx] += 1;
                            }
                        }
                    }
                }
            }
            println!(
                "LAUNCH,{height},{owner},{quoted},{},{},{},{},{distinct_holders},{largest_holder_members}",
                same[0],
                same[1],
                fees.first().copied().unwrap_or(0),
                fees.last().copied().unwrap_or(0)
            );
        }
    }
}

/// All inputs in this experiment are 50 BTH mining rewards. Reuse the
/// production charge and change-output calculation for the 4 BTH invoice.
fn price(height: u64, oldest: u64) -> u64 {
    let anchor = LedgerAnchor {
        network: 0,
        genesis: [0; 32],
        tip: [1; 32],
        epoch: 0,
        height,
        gross_issuance: u128::from(height.min(ORIGIN_EPOCH_BLOCKS - 1)) * u128::from(REWARD),
    };
    let charge = wallet_input_charge(anchor, REWARD, 1_000_000, oldest).unwrap();
    wallet_quote(REWARD.into(), 4 * BTH, 1, charge.into())
        .unwrap()
        .0
}

#[test]
#[ignore = "scan fixed-ring fee changes during the opening reward epoch"]
fn opening_fee_boundaries() {
    for height in 201..=2_000 {
        let current = price(height, 1);
        let next = price(height + 1, 1);
        if next != current {
            println!("BOUNDARY,{height},{current},{next}");
        }
    }
}
