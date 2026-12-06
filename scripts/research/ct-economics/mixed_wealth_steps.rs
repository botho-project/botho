//! Exact protocol-10 curve transitions across the study's synthetic wealth
//! range.
use bth_cluster_tax::ClusterFactorCurve;
use std::fmt::Write;

#[test]
fn calibrated_wealth_steps() {
    const BTH: u128 = 1_000_000_000_000;
    let curve = ClusterFactorCurve::default_params();
    let end = 863_950 * BTH;
    let mut first = 30_300 * BTH * 95 / 100;
    let mut table = String::from("first_wealth_pico,factor\n");
    loop {
        let factor = curve.factor(first);
        writeln!(table, "{first},{factor}").unwrap();
        if curve.factor(end) == factor {
            break;
        }
        let mut lo = first + 1;
        let mut hi = end;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if curve.factor(mid) == factor {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        assert_eq!(curve.factor(lo - 1), factor);
        assert!(curve.factor(lo) > factor);
        first = lo;
    }
    if let Some(path) = std::env::var_os("BOTHO_CT_WEALTH_STEPS") {
        std::fs::write(path, &table).unwrap();
    }
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../docs/research/generated/ct-mixed-wealth-steps.csv");
    assert_eq!(std::fs::read_to_string(file).unwrap(), table);
}

/// Replay a study's temporary input file against the native curve and charge
/// kernel.
fn verify_quotes(path: &std::ffi::OsStr) -> std::collections::BTreeSet<(String, String)> {
    use super::{
        super::reference::{quantize, Origins},
        factors, gcd, weighted_factor, Input,
    };
    use bth_cluster_tax::{spend_demurrage_charge_with_exit_rate, BLOCKS_PER_YEAR_5S};
    use std::{
        collections::BTreeSet,
        fs::File,
        io::{BufRead, BufReader},
    };

    let file = File::open(path).unwrap();
    const ISSUED: [u64; 2] = [863_950_000_000_000_000, 30_300_000_000_000_000];
    let mut origins = Origins::default();
    origins.issue(0, 0, ISSUED[0], None).unwrap();
    origins.issue(0, 17_280, ISSUED[1], None).unwrap();
    let old = origins.factor(&[((0, 0), 950_000)]).unwrap();
    let reward_factor = origins.factor(&[((0, 1), 1_000_000)]).unwrap();
    let receipt_factor = origins.factor(&[((0, 1), 950_000)]).unwrap();
    let curve = ClusterFactorCurve::default_params();
    let mut policies = BTreeSet::new();
    let mut count = 0;
    for row in BufReader::new(file).lines().map(Result::unwrap) {
        let fields: Vec<_> = row.split(',').collect();
        let number = |i: usize| fields[i].parse::<u64>().unwrap();
        let (a, b) = (number(0), number(1));
        assert_eq!(number(2), old);
        let new = number(3);
        let new_wealth = if new == reward_factor {
            ISSUED[1]
        } else {
            assert_eq!(new, receipt_factor);
            ISSUED[1] / 100 * 95
        };
        let unit = number(4);
        let rule = fields[5];
        let ppm = match fields[6] {
            "equal_tags" => 475_000,
            "proportional" => (u128::from(a) * 950_000 / u128::from(a + b)) as u32,
            policy if policy.starts_with("bands_") => {
                let n: u128 = policy["bands_".len()..].parse().unwrap();
                assert!([2, 4, 8, 16, 32, 64].contains(&n));
                let i = u128::from(a) * n / u128::from(a + b);
                (950_000 * (2 * i + 1) / (2 * n)) as u32
            }
            other => panic!("unknown tag policy {other}"),
        };
        assert_eq!(u64::from(ppm), number(7));
        let tags: Vec<_> = [((0, 0), ppm), ((0, 1), 950_000 - ppm)]
            .into_iter()
            .filter(|(_, w)| *w > 0)
            .collect();
        let target = origins.factor(&tags).unwrap();
        let due = |v, f| {
            spend_demurrage_charge_with_exit_rate(v, f, target, 1, 0, 200, BLOCKS_PER_YEAR_5S)
        };
        let inputs = [
            Input {
                amount: a,
                wealth: ISSUED[0] / 100 * 95,
                factor: old,
            },
            Input {
                amount: b,
                wealth: new_wealth,
                factor: new,
            },
        ];
        let [after_curve, hidden, bucket, declared, equal, max] = factors(&inputs, old, new);
        let combined = match rule {
            "wealth_curve" => after_curve,
            "wealth_factors" => {
                let calibrated = inputs.map(|i| Input {
                    factor: curve.factor(u128::from(i.wealth)),
                    ..i
                });
                weighted_factor(&calibrated, |v| v)
            }
            "hidden" => hidden,
            "declared" => declared,
            "bucket" => bucket,
            "equal" => equal,
            "maximum" => max,
            "per_input" => 0,
            other => panic!("unknown rule {other}"),
        };
        let raw = if rule == "per_input" {
            due(a, old) + due(b, new)
        } else {
            due(a + b, combined)
        };
        assert_eq!(
            2 * u128::from(unit) + quantize(u128::from(raw), 2),
            u128::from(number(8))
        );
        let disclosures: Vec<u64> = fields[9..].iter().map(|s| s.parse().unwrap()).collect();
        match rule {
            "declared" => assert_eq!(disclosures, [a / gcd(a, b), b / gcd(a, b)]),
            "bucket" => assert_eq!(disclosures, [1 << a.ilog2(), 1 << b.ilog2()]),
            _ => assert!(disclosures.is_empty()),
        }
        policies.insert((rule.to_owned(), fields[6].to_owned()));
        count += 1;
    }
    assert!(count > 0);
    println!("Verified {count} mixed quotes with the native curve, ring floor and charge kernel");
    policies
}

#[test]
#[ignore = "requires the three public diary archives and the study's local quote file"]
fn diary_quote_arithmetic() {
    let policies = verify_quotes(&std::env::var_os("BOTHO_CT_MIXED_QUOTE_CASES").unwrap());
    for rule in [
        "hidden",
        "bucket",
        "declared",
        "equal",
        "maximum",
        "per_input",
        "wealth_curve",
        "wealth_factors",
    ] {
        for tags in ["equal_tags", "proportional"] {
            assert!(policies.contains(&(rule.to_owned(), tags.to_owned())));
        }
    }
    for bands in [2, 4, 8, 16, 32, 64] {
        assert!(policies.contains(&("hidden".to_owned(), format!("bands_{bands}"))));
    }
}

#[test]
#[ignore = "requires the temporary reported-balance quote file"]
fn reported_balance_quote_arithmetic() {
    let policies = verify_quotes(&std::env::var_os("BOTHO_CT_REPORTED_MIXED_QUOTES").unwrap());
    assert_eq!(
        policies,
        ["wealth_curve", "wealth_factors", "hidden"]
            .map(|policy| (policy.to_owned(), "bands_8".to_owned()))
            .into()
    );
}
