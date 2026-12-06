//! Replay the two measured wallet windows through the shipping ring matcher and
//! quote.
use super::*;
use crate::decoy_selection::{age_similarity_window, age_similarity_window_width};

fn choices<'a>(pool: &'a [Member], value: u64, birth: u64, tip: u64) -> Vec<Choice<'a>> {
    let real = pool
        .iter()
        .find(|m| m.height == birth && m.id.1 == 1)
        .unwrap();
    let age = tip - birth;
    (0..=age_similarity_window_width(age))
        .map(|offset| {
            let (low, high) = age_similarity_window(age, offset);
            let start = pool.partition_point(|m| tip - m.height > high);
            let end = pool.partition_point(|m| tip - m.height >= low);
            Choice {
                real,
                value,
                window: &pool[start..end],
            }
        })
        .collect()
}

#[test]
fn matched_return_invoice_on_every_observed_window_pair() {
    let case: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/operations/testnet-stress-evidence/2026-12-06-ct-matched-returns.json"
    )))
    .unwrap();
    let number = |v: &serde_json::Value, key: &str| v[key].as_u64().unwrap();
    let mut members = Vec::new();
    let extra: BTreeMap<_, _> = case["paymentOutputCounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r[0].as_u64().unwrap(), r[1].as_u64().unwrap()))
        .collect();
    for h in number(&case, "firstRewardHeight")..=number(&case, "lastRewardHeight") {
        let mut id = [0; 32];
        id[..8].copy_from_slice(&h.to_le_bytes());
        for i in 0..=extra.get(&h).copied().unwrap_or(0) {
            members.push(Member {
                id: (id, i as u32),
                height: h,
                weight: if i == 0 { 1_000_000 } else { 950_000 },
            });
        }
    }
    let wallets = &case["wallets"];
    let last_return = ["small", "large"]
        .map(|g| number(&wallets[g]["return"], "height"))
        .into_iter()
        .max()
        .unwrap();
    let mut rng = StdRng::seed_from_u64(0);
    for prices in case["prices"].as_array().unwrap() {
        let group = prices["group"].as_str().unwrap();
        let age = number(prices, "age");
        let tip = last_return + age;
        let at = LedgerAnchor {
            network: u32::from_le_bytes(*b"BTHM"),
            genesis: [0; 32],
            tip: [0; 32],
            epoch: 0,
            height: tip,
            gross_issuance: case["grossIssuancePico"].as_str().unwrap().parse().unwrap(),
        };
        let n = &wallets[group];
        let face = number(&n["principal"], "amount");
        let a = choices(&members, face, number(&n["principal"], "height"), tip);
        let b = choices(
            &members,
            number(&n["return"], "amount"),
            number(&n["return"], "height"),
            tip,
        );
        let single_fee = 500_000_000_000 + prices["surcharges"][0].as_u64().unwrap();
        let cent = BTH / 100;
        let amount = ((face - single_fee - 1) / cent + 1) * cent;
        let mut counts = [0usize; 4];
        for &first in &a {
            assert!(!matches!(
                quote_choices(&[first], at, amount, None, &mut rng).unwrap(),
                FundingQuote::Funded(_)
            ));
            for &second in &b {
                counts[0] += 1;
                for (i, choice) in [first, second].iter().enumerate() {
                    let found = disjoint_decoys(&[*choice], &mut rng).is_some();
                    assert_eq!(
                        found,
                        choice.window.len() >= bth_ct1_archive::MIN_FUNDING_RECORDS
                    );
                    counts[i + 1] += usize::from(found);
                }
                let reals = [first.real.id, second.real.id];
                let [left, right] = [first, second].map(|choice| {
                    choice
                        .window
                        .iter()
                        .map(|m| m.id)
                        .filter(|id| !reals.contains(id))
                        .collect::<BTreeSet<_>>()
                });
                let needed = bth_ct1_archive::MIN_FUNDING_RECORDS - 1;
                let eligible = left.len() >= needed
                    && right.len() >= needed
                    && left.union(&right).count() >= 2 * needed;
                let quote = quote_choices(&[first, second], at, amount, None, &mut rng).unwrap();
                let funded = match quote {
                    FundingQuote::Funded(plan) => {
                        assert_eq!(plan.public.len(), 2 * (needed + 1));
                        true
                    }
                    FundingQuote::MissingDecoys => false,
                    _ => panic!("The two receipts cover this invoice at the installed price"),
                };
                assert_eq!(funded, eligible);
                counts[3] += usize::from(funded);
            }
        }
        let csv = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/research/generated/ct-return-inventory-capacity.csv"
        ));
        let prefix = format!("{group},{age},installed,");
        let row = csv
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap();
        let expected: Vec<usize> = row.split(',').take(4).map(|n| n.parse().unwrap()).collect();
        assert_eq!(counts.as_slice(), expected);
    }
}
