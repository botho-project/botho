//! Paired ordinary payments across proposed aggregation and rounding rules.
//! Output stays in integer picocredits through the affordability check.
use super::{
    mixed_input::{factors, Input},
    reference::{quantize, Origins, UNIT},
};
use botho::consensus::lottery::LotteryFeeConfig;
use bth_cluster_tax::{
    spend_demurrage_charge_with_exit_rate, BLOCKS_PER_YEAR_5S, SETTLEMENT_HORIZON_BLOCKS,
};
use std::{
    collections::BTreeMap,
    io::{BufWriter, Write},
};

const BTH: u64 = 1_000_000_000_000;
#[derive(Clone, Copy)]
struct Terms {
    name: &'static str,
    age: u64,
    holding_bps: u32,
    retain: bool,
}

impl Terms {
    fn due(self, value: u64, factor: u64, output_factor: u64) -> u64 {
        spend_demurrage_charge_with_exit_rate(
            value,
            factor,
            output_factor,
            self.age,
            self.holding_bps,
            200,
            BLOCKS_PER_YEAR_5S,
        )
    }
}

const TERMS: [Terms; 3] = [
    Terms {
        name: "mature_reset",
        age: SETTLEMENT_HORIZON_BLOCKS,
        holding_bps: 200,
        retain: false,
    },
    Terms {
        name: "young_reset",
        age: 20,
        holding_bps: 0,
        retain: false,
    },
    Terms {
        name: "young_retain",
        age: 20,
        holding_bps: 0,
        retain: true,
    },
];

struct Payment {
    principal: u64,
    inputs: Vec<Input>,
    domestic: u64,
    background: u64,
}

impl Payment {
    fn charges(&self, terms: Terms) -> [(&'static str, u64); 8] {
        let aggregate = factors(&self.inputs, self.domestic, self.background);
        let output = if terms.retain {
            self.domestic
        } else {
            self.background
        };
        let [wealth, hidden, buckets, declared, equal, maximum] = aggregate;
        let due = |factor| terms.due(self.principal, factor, output);
        let per_input = self
            .inputs
            .iter()
            .map(|i| terms.due(i.amount, i.factor, output))
            .sum();
        [
            ("wealth_curve", due(wealth)),
            ("hidden_factors", due(hidden)),
            ("bucket_factors", due(buckets)),
            ("declared_split", due(declared)),
            ("equal_inputs", due(equal)),
            ("maximum", due(maximum)),
            ("per_input", per_input),
            ("base_only", 0),
        ]
    }

    fn fee(&self, due: u64, bits: u32) -> u64 {
        let surcharge = if bits == 0 {
            u128::from(due)
        } else {
            quantize(u128::from(due), bits)
        };
        let fee = u128::from(UNIT) * self.inputs.len() as u128 + surcharge;
        u64::try_from(fee).unwrap()
    }

    // An unordered multiset of (public ring class, binary amount bucket).
    // All inputs in either half of this fixture are identical in size.
    fn buckets(&self) -> String {
        let mut pair = [self.inputs[0], self.inputs[self.inputs.len() / 2]]
            .map(|i| (i.factor, i.amount.ilog2()));
        pair.sort_unstable();
        format!("{}-{}:{}-{}", pair[0].0, pair[0].1, pair[1].0, pair[1].1)
    }

    fn write_quotes(
        &self,
        file: &mut impl Write,
        context: &str,
        share: u64,
        pool_config: &LotteryFeeConfig,
    ) {
        let buckets = self.buckets();
        let visible_domestic: u64 = self
            .inputs
            .iter()
            .filter(|i| i.factor == self.domestic)
            .map(|i| i.amount)
            .sum();
        let split = (100 * visible_domestic / self.principal).to_string();
        for terms in TERMS {
            for (rule, due) in self.charges(terms) {
                let disclosure = match rule {
                    "bucket_factors" => buckets.as_str(),
                    "declared_split" => split.as_str(),
                    _ => "-",
                };
                for bits in [0, 2, 4] {
                    let fee = self.fee(due, bits);
                    let (pool, _) = pool_config.split_fees(fee);
                    writeln!(
                        file,
                        "{context},{},{share},{rule},{bits},{fee},{pool},{disclosure}",
                        terms.name
                    )
                    .unwrap();
                }
            }
        }
    }
}

#[test]
#[ignore = "writes the economic incidence catalogue to BOTHO_INCIDENCE_CSV"]
fn export_incidence_catalogue() {
    let path = std::env::var_os("BOTHO_INCIDENCE_CSV").expect("set BOTHO_INCIDENCE_CSV");
    let pool_config = LotteryFeeConfig::default();
    let mut file = BufWriter::new(std::fs::File::create(path).unwrap());
    writeln!(
        file,
        "pool_bth,principal_bth,inputs,rings,terms,share,rule,bits,fee_pico,pool_pico,disclosure"
    )
    .unwrap();
    for pool_bth in [100_000, 10_000_000] {
        let wealth = pool_bth * BTH;
        let mut origins = Origins::default();
        origins.issue(0, 1, wealth, None).unwrap();
        let domestic = origins.factor(&[((0, 0), 1_000_000)]).unwrap();
        let background = origins.factor(&[]).unwrap();
        for principal_bth in [1, 8, 9, 10, 11, 12, 100] {
            let principal = principal_bth * BTH;
            for count in [2usize, 8, 16] {
                let half = count / 2;
                for share in (5..100).step_by(5) {
                    let d = principal * share / 100 / half as u64;
                    let b = principal * (100 - share) / 100 / half as u64;
                    assert_eq!((d + b) * half as u64, principal);
                    for rings in ["distinct", "both_high"] {
                        // For a mixed ring, the max over matched members is high
                        // regardless of which of its members is spent. Use that
                        // sufficient statistic for both wealth and factor.
                        let mut inputs = vec![
                            Input {
                                amount: d,
                                wealth,
                                factor: domestic
                            };
                            half
                        ];
                        let high = rings == "both_high";
                        inputs.extend(vec![
                            Input {
                                amount: b,
                                wealth: if high { wealth } else { 0 },
                                factor: if high { domestic } else { background },
                            };
                            half
                        ]);
                        let payment = Payment {
                            principal,
                            inputs,
                            domestic,
                            background,
                        };
                        let context = format!("{pool_bth},{principal_bth},{count},{rings}");
                        payment.write_quotes(&mut file, &context, share, &pool_config);
                    }
                }
            }
        }
    }
    file.flush().unwrap();
}

fn two_class_payment(
    principal: u64,
    amount: u64,
    wealth: u64,
    domestic: u64,
    background: u64,
) -> Payment {
    Payment {
        principal,
        domestic,
        background,
        inputs: vec![
            Input {
                amount,
                factor: domestic,
                wealth,
            },
            Input {
                amount: principal - amount,
                factor: background,
                wealth: 0,
            },
        ],
    }
}

// Finer source splits include the tails outside the fee-schedule calibration.
#[test]
#[ignore = "writes two-input candidate quotes to BOTHO_FEE_SCHEDULE_CSV"]
fn export_fee_schedule_quotes() {
    let path = std::env::var_os("BOTHO_FEE_SCHEDULE_CSV").expect("set BOTHO_FEE_SCHEDULE_CSV");
    let mut file = BufWriter::new(std::fs::File::create(path).unwrap());
    writeln!(file, "pool_bth,principal_pico,domestic_permille,fee_pico").unwrap();
    for pool_bth in [100_000, 10_000_000] {
        let wealth = pool_bth * BTH;
        let mut origins = Origins::default();
        origins.issue(0, 1, wealth, None).unwrap();
        let domestic = origins.factor(&[((0, 0), 1_000_000)]).unwrap();
        let background = origins.factor(&[]).unwrap();
        for hundredths in [
            100, 105, 110, 125, 150, 200, 800, 900, 1000, 1100, 1200, 10_000,
        ] {
            let principal = hundredths * (BTH / 100);
            for mix in 1..1000 {
                let payment = two_class_payment(
                    principal,
                    principal / 1000 * mix,
                    wealth,
                    domestic,
                    background,
                );
                let hidden = factors(&payment.inputs, domestic, background)[1];
                let due = TERMS[0].due(principal, hidden, background);
                writeln!(file, "{pool_bth},{principal},{mix},{}", payment.fee(due, 2)).unwrap();
            }
        }
    }
    file.flush().unwrap();
}

/// A known-size observer on successively finer uniform grids of source shares.
#[test]
fn share_resolution() {
    let wealth = 10_000_000 * BTH;
    let mut origins = Origins::default();
    origins.issue(0, 1, wealth, None).unwrap();
    let domestic = origins.factor(&[((0, 0), 1_000_000)]).unwrap();
    let background = origins.factor(&[]).unwrap();
    let principal = 10 * BTH;
    for denominator in [20, 100, 1000] {
        let mut counts = BTreeMap::<&str, BTreeMap<(u64, String), u64>>::new();
        for numerator in 1..denominator {
            let amount = principal * numerator / denominator;
            let payment = two_class_payment(principal, amount, wealth, domestic, background);
            for (rule, due) in payment.charges(TERMS[0]) {
                let extra = match rule {
                    "declared_split" => numerator.to_string(),
                    "bucket_factors" => payment.buckets(),
                    _ => String::new(),
                };
                let fee = payment.fee(due, 2);
                assert!(fee < principal / 2);
                *counts
                    .entry(rule)
                    .or_default()
                    .entry((fee, extra))
                    .or_default() += 1;
            }
        }
        let n = denominator - 1;
        assert_eq!(counts["declared_split"].len() as u64, n);
        assert_eq!(counts["maximum"].len(), 1);
        for rule in [
            "wealth_curve",
            "hidden_factors",
            "bucket_factors",
            "declared_split",
        ] {
            let outcomes = &counts[rule];
            assert_eq!(outcomes.values().sum::<u64>(), n);
            // With a uniform discrete prior and deterministic observation O,
            // I(share; O) equals the entropy of the observation.
            let bits: f64 = outcomes
                .values()
                .map(|&v| {
                    let p = v as f64 / n as f64;
                    -p * p.log2()
                })
                .sum();
            let singles = outcomes.values().filter(|&&v| v == 1).count();
            let row = format!("GRID {n} {rule} {} {singles} {bits:.6}", outcomes.len());
            let published =
                include_str!("../../../docs/research/generated/ct-fee-incidence-resolution.txt");
            assert!(published.lines().any(|line| line == row), "{row}");
            println!("{row}");
        }
    }
}
