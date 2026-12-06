//! Replay ordinary selection on the same 64 public outputs and two test
//! receipts.
use super::*;

#[derive(Deserialize)]
struct Record {
    id: String,
    index: u32,
    height: u64,
    weight: u32,
    value: u64,
}

#[test]
#[ignore = "replays 4,096 wallets on the certified single-receipt fixture"]
fn sparse_receipt_quotes() {
    let records: Vec<Record> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/ct1-single-receipt/members.json"
    )))
    .unwrap();
    let height = 18_276;
    let anchor = LedgerAnchor {
        network: u32::from_le_bytes(*b"BTHM"),
        genesis: decode(bth_address_codec::Network::Mainnet.genesis_hash()).unwrap(),
        tip: decode("9ff5d965ca0f53636ab7acd401e31f9693b45ff3dc2190b58f503c0a05503d6c").unwrap(),
        height,
        epoch: 1,
        gross_issuance: u128::from(height - ORIGIN_EPOCH_BLOCKS + 1) * 50 * u128::from(BTH),
    };
    let mut funds = History::default();
    let pool = funds.epochs.entry(anchor.epoch).or_default();
    pool.issued = anchor.gross_issuance;
    let mut by_id = BTreeMap::new();
    for r in records {
        let id = (decode(&r.id).unwrap(), r.index);
        assert!(by_id.insert(id, (r.height, r.weight, r.value)).is_none());
        if r.value > 0 {
            assert_eq!(r.index, 0);
            funds
                .owned
                .insert(id.0, (anchor.epoch, pool.members.len(), r.value));
        }
        pool.members.push(Member {
            id,
            height: r.height,
            weight: r.weight,
        });
    }
    assert_eq!(funds.owned.len(), 2);
    assert_eq!(pool.members.len(), 64);
    assert!(pool
        .members
        .windows(2)
        .all(|pair| pair[0].height <= pair[1].height));

    let amount = 996_778_774_528;
    let exact_fee = 5 * BTH / 4 - amount;
    for (cap, expected) in [
        (None, [251, 3795, 50]),
        (Some(exact_fee), [251, 3845, 0]),
        (Some(exact_fee - 1), [4096, 0, 0]),
    ] {
        let mut counts = [0; 3];
        for seed in 0..4096 {
            let result = funds.choose(
                anchor,
                amount,
                &FeeLimit { max_fee: cap },
                &mut StdRng::seed_from_u64(seed),
            );
            let Ok(plan) = result else {
                counts[0] += 1;
                continue;
            };
            let mut total = 0u128;
            let mut charges = 0u128;
            for input in plan.rings() {
                let value = by_id[&input.spend.binary().unwrap()].2;
                let members: Vec<_> = input
                    .ring
                    .iter()
                    .map(|r| by_id[&r.binary().unwrap()])
                    .collect();
                assert_eq!(members.len(), 20);
                let oldest = members.iter().map(|m| m.0).min().unwrap();
                let weight = members.iter().map(|m| m.1).max().unwrap();
                total += u128::from(value);
                charges += u128::from(wallet_input_charge(anchor, value, weight, oldest).unwrap());
            }
            let (fee, change) = wallet_quote(total, amount, plan.rings().len(), charges).unwrap();
            assert_eq!(plan.public().len(), 20 * plan.rings().len());
            assert!(cap.is_none_or(|max| fee <= max));
            if plan.rings().len() == 1 {
                assert_eq!((fee, change), (exact_fee, 0));
            }
            counts[plan.rings().len()] += 1;
        }
        println!("max_fee={cap:?}, declined/one input/two inputs={counts:?}");
        assert_eq!(counts, expected);
    }
}
