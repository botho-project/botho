//! Follow both outputs of a modeled purchase through one later spend.
use crate::reference::{quantize, Origins, UNIT};
use bth_cluster_tax::{
    monetary::mainnet_policy_mirror, spend_demurrage_charge_with_exit_rate, BLOCKS_PER_YEAR_5S,
};
use std::io::Write;

const BTH: u64 = 1_000_000_000_000;
const CHECKOUT: u64 = 17_885;
const LATER: u64 = 18_110;
const EPOCH: u64 = 17_280;
const FIRST_QUOTES: &str =
    include_str!("../../../docs/research/generated/ct-mixed-invoice-prices.csv");

fn pools(height: u64) -> Origins {
    let mut origins = Origins::default();
    origins.issue(0, 1, (EPOCH - 1) * 50 * BTH, None).unwrap();
    origins
        .issue(0, EPOCH, (height - EPOCH + 1) * 50 * BTH, None)
        .unwrap();
    origins
}

// A positive forwarding output spends the whole note minus its exact fee.
// A note which cannot fund even one positive output remains with its owner.
#[derive(Default)]
struct Drain {
    fee: u64,
    net: u64,
    stranded: u64,
}

fn drain(value: u64, ring_factor: u64, output_factor: u64, height: u64) -> Drain {
    let policy = mainnet_policy_mirror();
    let holding = policy.demurrage_rate_bps(height + 1);
    let exit = policy.exit_pricing_rate_bps(height + 1);
    assert_eq!((holding, exit), (0, 200));
    let raw = spend_demurrage_charge_with_exit_rate(
        value,
        ring_factor,
        output_factor,
        height + 1 - CHECKOUT,
        holding,
        exit,
        BLOCKS_PER_YEAR_5S,
    );
    let fee = UNIT + u64::try_from(quantize(u128::from(raw), 2)).unwrap();
    if value <= fee {
        Drain {
            stranded: value,
            ..Default::default()
        }
    } else {
        Drain {
            fee,
            net: value - fee,
            stranded: 0,
        }
    }
}

#[test]
fn downstream_invoice_costs() {
    let mut csv = Vec::new();
    writeln!(csv, "old_pico,tag_policy,input_rule,invoice_pico,checkout_quote_pico,height,ring_scope,destination,note_factor,ring_factor,destination_factor,funded,merchant_fee,merchant_net,merchant_stranded,buyer_change,buyer_fee,buyer_net,buyer_stranded").unwrap();
    let mut cases = 0;
    for line in FIRST_QUOTES.lines().skip(1) {
        let fields: Vec<_> = line.split(',').collect();
        let [older, newer, tag_policy, old_ppm, new_ppm, _, _, first_output, rule, _, input_fee, _] =
            fields.as_slice()
        else {
            panic!("bad checkout row: {line}")
        };
        let old: u64 = older.parse().unwrap();
        let new: u64 = newer.parse().unwrap();
        assert_eq!(new, 50 * BTH);
        let fee: u64 = input_fee.parse().unwrap();
        let tags: Vec<_> = [
            ((0, 0), old_ppm.parse::<u32>().unwrap()),
            ((0, 1), new_ppm.parse::<u32>().unwrap()),
        ]
        .into_iter()
        .filter(|(_, w)| *w > 0)
        .collect();
        assert_eq!(
            pools(CHECKOUT).factor(&tags).unwrap(),
            first_output.parse::<u64>().unwrap()
        );
        for invoice in [45 * BTH, 50 * BTH, old + new - 65 * BTH / 100] {
            let change = (old + new).checked_sub(invoice + fee);
            for height in [CHECKOUT, LATER] {
                let pools = pools(height);
                let note = pools.factor(&tags).unwrap();
                for (scope, floor) in [
                    ("same_tags", note),
                    (
                        "new_reward",
                        note.max(pools.factor(&[((0, 1), 1_000_000)]).unwrap()),
                    ),
                    (
                        "old_reward",
                        note.max(pools.factor(&[((0, 0), 1_000_000)]).unwrap()),
                    ),
                ] {
                    for (destination, target) in [("retain", note), ("background", 1000)] {
                        let (merchant, buyer) = match change {
                            None => (Drain::default(), Drain::default()),
                            Some(left) => (
                                drain(invoice, floor, target, height),
                                drain(left, floor, target, height),
                            ),
                        };
                        if let Some(left) = change {
                            assert_eq!(merchant.net + merchant.fee + merchant.stranded, invoice);
                            assert_eq!(buyer.net + buyer.fee + buyer.stranded, left);
                            assert_eq!(fee + invoice + left, old + new);
                        }
                        writeln!(csv,"{old},{tag_policy},{rule},{invoice},{fee},{height},{scope},{destination},{note},{floor},{target},{},{},{},{},{},{},{},{}",
                            u8::from(change.is_some()), merchant.fee, merchant.net, merchant.stranded,
                            change.unwrap_or(0), buyer.fee, buyer.net, buyer.stranded).unwrap();
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 155 * 3 * 2 * 3 * 2);
    if let Some(path) = std::env::var_os("BOTHO_CT_MERCHANT_CSV") {
        std::fs::write(path, csv).unwrap();
    }
}
