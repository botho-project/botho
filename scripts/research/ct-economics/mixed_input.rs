//! Integer comparison for #2052. These are candidate weights, outside
//! consensus.
use super::reference::Origins;
use bth_cluster_tax::{
    amount_matched_ring_floor_factor, spend_demurrage_charge_with_exit_rate, ClusterFactorCurve,
    RingFloorInput, BLOCKS_PER_YEAR_5S, SETTLEMENT_HORIZON_BLOCKS,
};

const BTH: u64 = 1_000_000_000_000;
const ISSUANCE: u64 = 10_000_000 * BTH;

#[derive(Clone, Copy)]
struct Input {
    amount: u64,
    wealth: u64,
    factor: u64,
}

fn weighted_factor(inputs: &[Input], weight: impl Fn(u64) -> u64) -> u64 {
    let mut numerator = 0u128;
    let mut denominator = 0u128;
    for input in inputs {
        let w = u128::from(weight(input.amount));
        numerator += w * u128::from(input.factor);
        denominator += w;
    }
    (numerator / denominator).try_into().unwrap()
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

// One exact share per visible class, in lowest terms. Here the two
// classes are the ring maximum for a domestic epoch and background.
fn declared_split(inputs: &[Input], domestic: u64, background: u64) -> u64 {
    let class_total = |factor| {
        inputs
            .iter()
            .filter(|i| i.factor == factor)
            .map(|i| i.amount)
            .sum::<u64>()
    };
    let d = class_total(domestic);
    let b = class_total(background);
    let divisor = gcd(d, b);
    let (d, b) = (u128::from(d / divisor), u128::from(b / divisor));
    ((d * u128::from(domestic) + b * u128::from(background)) / (d + b))
        .try_into()
        .unwrap()
}

fn factors(inputs: &[Input], domestic: u64, background: u64) -> [u64; 6] {
    // All twenty members have the same origin class in a ring. This holds
    // member selection constant while comparing how the inputs combine.
    let members: Vec<_> = inputs
        .iter()
        .map(|i| [(i.amount, u128::from(i.wealth)); 20])
        .collect();
    let rings: Vec<_> = inputs
        .iter()
        .zip(&members)
        .map(|(i, m)| RingFloorInput {
            pseudo_amount: i.amount,
            members: m,
        })
        .collect();
    [
        amount_matched_ring_floor_factor(&rings, &ClusterFactorCurve::default_params()),
        weighted_factor(inputs, |v| v),
        weighted_factor(inputs, |v| 1u64 << v.ilog2()),
        declared_split(inputs, domestic, background),
        weighted_factor(inputs, |_| 1),
        inputs.iter().map(|i| i.factor).max().unwrap(),
    ]
}

#[test]
fn mixed_input_charges() {
    let mut parent = Origins::default();
    parent.issue(0, 1, ISSUANCE, None).unwrap();
    let domestic = parent.factor(&[((0, 0), 1_000_000)]).unwrap();
    let background = parent.factor(&[]).unwrap();
    for (case, d, b) in [
        ("single", 10, 0),
        ("equal", 5, 5),
        ("small-domestic", 1, 9),
        ("large-domestic", 9, 1),
        ("same-bucket", 5, 7),
    ] {
        let mut inputs = vec![Input {
            amount: d * BTH,
            wealth: ISSUANCE,
            factor: domestic,
        }];
        if b != 0 {
            inputs.push(Input {
                amount: b * BTH,
                wealth: 0,
                factor: background,
            });
        }
        let result = factors(&inputs, domestic, background);
        inputs.reverse();
        assert_eq!(result, factors(&inputs, domestic, background));
        let [v10, hidden, bucket, split, equal, pooled] = result;
        assert_eq!(hidden, split);
        assert!(pooled >= hidden);
        match case {
            "single" => assert!(result.iter().all(|&f| f == v10)),
            "equal" => {
                assert_eq!(hidden, bucket);
                assert_eq!(hidden, equal);
                assert_ne!(v10, hidden);
            }
            "small-domestic" => assert!(equal > hidden && bucket != hidden),
            "large-domestic" => assert!(equal < hidden && bucket != hidden),
            "same-bucket" => assert!(bucket == equal && hidden < equal),
            _ => unreachable!(),
        }
        // The production floor takes the output sum. Hold it and both rates
        // fixed across the six alternatives; size fees are separate.
        let output_sum = (d + b) * BTH * 9 / 10;
        let charges = result.map(|f| {
            spend_demurrage_charge_with_exit_rate(
                output_sum,
                f,
                background,
                SETTLEMENT_HORIZON_BLOCKS,
                200,
                200,
                BLOCKS_PER_YEAR_5S,
            )
        });
        let row = format!(
            "| {d} / {b} | {} |",
            charges.map(|charge| charge.to_string()).join(" | ")
        );
        let note = include_str!("../../../docs/research/ct-mixed-input-fees.md");
        assert!(
            note.lines().any(|line| line == row),
            "Update the published charge row: {row}"
        );
        println!("{case} factors={result:?} charges={charges:?}");
    }
}

#[path = "invoice_quotes.rs"]
mod invoice_quotes;

#[path = "mixed_wealth_steps.rs"]
mod mixed_wealth_steps;
