//! Counterfactual invoice costs from two measured origin pools. The existing
//! wallet receipts and each proposed common output tag are priced separately.
use super::{factors, Input};
use crate::reference::{quantize, Origins, UNIT};
use bth_cluster_tax::{
    monetary::mainnet_policy_mirror, spend_demurrage_charge_with_exit_rate, BLOCKS_PER_YEAR_5S,
};
use serde::Deserialize;
use std::{collections::BTreeMap, io::Write};

const BTH: u64 = 1_000_000_000_000;
const HEIGHT: u64 = 17_885;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ring {
    height: u64,
    epoch: u64,
    note_pico: u64,
    oldest: u64,
    max_weight: u32,
    with_change_fee_pico: u64,
    drain_fee_pico: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    gross_issuance_pico: [String; 2],
    rings: Vec<Ring>,
    shared_payment_ring_value_counts: BTreeMap<u64, u32>,
}

fn due(value: u64, factor: u64, output: u64, oldest: u64) -> u64 {
    let policy = mainnet_policy_mirror();
    let height = HEIGHT + 1;
    let holding = policy.demurrage_rate_bps(height);
    let exit = policy.exit_pricing_rate_bps(height);
    assert_eq!((holding, exit), (0, 200));
    spend_demurrage_charge_with_exit_rate(
        value,
        factor,
        output,
        height - oldest,
        holding,
        exit,
        BLOCKS_PER_YEAR_5S,
    )
}

fn bucket_fee(raw: u64) -> u64 {
    2 * UNIT + u64::try_from(quantize(u128::from(raw), 2)).unwrap()
}

// Every positive two-bit surcharge is 1, 2*2^k or 3*2^k. Test each affordable
// fee directly, including the zero surcharge. Rounding needs no monotonicity
// assumption.
fn net_fees(total: u64, charge: impl Fn(u64) -> u64) -> Vec<u64> {
    let mut surcharges = vec![0u128, 1];
    for shift in 0..64 {
        surcharges.extend([2u128 << shift, 3u128 << shift]);
    }
    surcharges
        .into_iter()
        .map(|s| s + u128::from(2 * UNIT))
        .take_while(|&f| f < u128::from(total))
        .map(|f| f as u64)
        .filter(|&f| f == bucket_fee(charge(total - f)))
        .collect()
}

#[test]
fn archived_mixed_invoice_costs() {
    let fixture: Fixture = serde_json::from_str(include_str!(
        "../../../docs/operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json"
    ))
    .unwrap();
    let issued = fixture
        .gross_issuance_pico
        .map(|n| n.parse::<u64>().unwrap());
    assert_eq!(issued, [863_950 * BTH, 30_300 * BTH]);
    let mut origins = Origins::default();
    for (epoch, wealth) in issued.into_iter().enumerate() {
        origins
            .issue(0, epoch as u64 * 17_280, wealth, None)
            .unwrap();
    }
    let factor = |epoch, weight| origins.factor(&[((0, epoch), weight)]).unwrap();
    for ring in &fixture.rings {
        let raw = due(
            ring.note_pico,
            factor(ring.epoch, ring.max_weight),
            factor(ring.epoch, 950_000),
            ring.oldest,
        );
        assert_eq!(bucket_fee(raw), ring.with_change_fee_pico);
        assert_eq!(bucket_fee(raw) - UNIT, ring.drain_fee_pico);
    }
    let new = fixture.rings.iter().find(|r| r.epoch == 1).unwrap();
    assert_eq!(new.note_pico, 50 * BTH);
    let new_factor = factor(1, new.max_weight);
    let mut cases: Vec<_> = fixture
        .rings
        .iter()
        .filter(|r| r.epoch == 0)
        .map(|r| (r.note_pico, r))
        .collect();
    let payment_ring = cases
        .iter()
        .map(|(_, r)| *r)
        .find(|r| r.max_weight == 950_000)
        .unwrap();
    for &value in fixture.shared_payment_ring_value_counts.keys() {
        if !cases.iter().any(|(v, _)| *v == value) {
            cases.push((value, payment_ring));
        }
    }
    cases.sort_by_key(|(value, _)| *value);
    let mut csv = Vec::new();
    writeln!(csv,"old_pico,new_pico,output_policy,old_ppm,new_ppm,old_factor,new_factor,output_factor,rule,aggregate,input_total_fee,output_total_fee").unwrap();
    for (value, old) in cases {
        assert!(old.oldest <= old.height && new.oldest <= new.height);
        let total = value + new.note_pico;
        let old_factor = factor(0, old.max_weight);
        let inputs = [
            Input {
                amount: value,
                wealth: issued[0],
                factor: old_factor,
            },
            Input {
                amount: new.note_pico,
                wealth: issued[1],
                factor: new_factor,
            },
        ];
        // Gross epoch issuance substitutes for legacy cluster wealth only in
        // the labeled two-reward control. The other rules use measured ring factors.
        let [curve, hidden, bucket, declared, equal, max] =
            factors(&inputs, old_factor, new_factor);
        assert_eq!(hidden, declared);
        let proportional = ((u128::from(value) * 950_000) / u128::from(total)) as u32;
        for (output_policy, old_ppm, new_ppm) in [
            ("equal_tags", 475_000, 475_000),
            ("proportional", proportional, 950_000 - proportional),
            ("older_only", 950_000, 0),
            ("newer_only", 0, 950_000),
            ("background", 0, 0),
        ] {
            let tags: Vec<_> = [((0, 0), old_ppm), ((0, 1), new_ppm)]
                .into_iter()
                .filter(|(_, w)| *w > 0)
                .collect();
            let output = origins.factor(&tags).unwrap();
            let mut save = |rule: &str, aggregate: Option<u64>, gross: u64, net: Option<u64>| {
                let field = |n: Option<u64>| n.map(|v| v.to_string()).unwrap_or_default();
                writeln!(csv,"{value},{},{output_policy},{old_ppm},{new_ppm},{old_factor},{new_factor},{output},{rule},{},{gross},{}",
                    new.note_pico,field(aggregate),field(net)).unwrap();
            };
            let own = due(value, old_factor, output, old.oldest)
                + due(new.note_pico, new_factor, output, new.oldest);
            save("per_input", None, bucket_fee(own), None);
            for (rule, aggregate) in [
                ("hidden", hidden),
                ("bucket", bucket),
                ("declared", declared),
                ("equal", equal),
                ("maximum", max),
                ("curve_proxy", curve),
            ] {
                if rule == "curve_proxy" && old.max_weight != 1_000_000 {
                    continue;
                }
                let charge = |value| due(value, aggregate, output, old.oldest.min(new.oldest));
                let solutions = net_fees(total, charge);
                assert!(
                    solutions.len() <= 1,
                    "multiple exact fees for {value} {rule} {output_policy}"
                );
                save(
                    rule,
                    Some(aggregate),
                    bucket_fee(charge(total)),
                    solutions.first().copied(),
                );
            }
        }
    }
    assert_eq!(
        std::str::from_utf8(&csv).unwrap(),
        include_str!("../../../docs/research/generated/ct-mixed-invoice-prices.csv")
    );
    if let Some(path) = std::env::var_os("BOTHO_CT_INVOICE_CSV") {
        std::fs::write(path, &csv).unwrap();
    }
}
