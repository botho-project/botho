//! Check the rounded origin charges used for the matched customer invoices.
use botho_wallet::decoy_selection::age_similarity_envelope;
use bth_ct1_archive::{wallet_input_charge, wallet_quote, LedgerAnchor};
use serde_json::Value;

#[test]
fn matched_return_fees_cover_every_possible_oldest_member() {
    let evidence: Value = serde_json::from_str(include_str!(
        "../../../docs/operations/testnet-stress-evidence/2026-12-06-ct-matched-returns.json"
    ))
    .unwrap();
    let number = |v: &Value, key: &str| v[key].as_u64().unwrap();
    let wallets = &evidence["wallets"];
    let last_return = ["small", "large"]
        .map(|group| number(&wallets[group]["return"], "height"))
        .into_iter()
        .max()
        .unwrap();
    // Every valid 20-member ring must include a native reward in this inventory.
    let payments: u64 = evidence["paymentOutputCounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[1].as_u64().unwrap())
        .sum();
    assert!(payments < bth_ct1_archive::MIN_FUNDING_RECORDS as u64);
    let rows = evidence["prices"].as_array().unwrap();
    assert_eq!(rows.len(), 10);
    for row in rows {
        let group = &wallets[row["group"].as_str().unwrap()];
        let at = LedgerAnchor {
            network: u32::from_le_bytes(*b"BTHM"),
            genesis: [0; 32],
            tip: [0; 32],
            height: last_return + number(row, "age"),
            epoch: 0,
            gross_issuance: evidence["grossIssuancePico"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap(),
        };
        let mut bounds = Vec::new();
        for kind in ["principal", "return"] {
            let n = &group[kind];
            let (low, high) = age_similarity_envelope(at.height - number(n, "height"));
            assert!(at.height - high >= number(&evidence, "firstRewardHeight"));
            // Even the latest candidate member in the projected windows was
            // already on the chain when the matched 200-block quotes were taken.
            assert!(at.height - low <= last_return + 200);
            let charges: Vec<_> = (at.height - high
                ..=(at.height - low).min(number(&evidence, "lastRewardHeight")))
                .map(|h| wallet_input_charge(at, number(n, "amount"), 1_000_000, h).unwrap())
                .collect();
            bounds.push((
                *charges.iter().min().unwrap(),
                *charges.iter().max().unwrap(),
            ));
        }
        bounds.push((bounds[0].0 + bounds[1].0, bounds[0].1 + bounds[1].1));
        for (i, (lo, hi)) in bounds.into_iter().enumerate() {
            let inputs = if i == 2 { 2 } else { 1 };
            let expected = row["surcharges"][i].as_u64().unwrap();
            // Sufficient principal forces a two-output quote and isolates the
            // charge bucket even when the small note alone cannot pay its fee.
            for raw in [lo, hi] {
                let (fee, _) =
                    wallet_quote(400_000_000_000_000, 1, inputs, u128::from(raw)).unwrap();
                assert_eq!(fee - 500_000_000_000, expected);
            }
        }
    }
}
