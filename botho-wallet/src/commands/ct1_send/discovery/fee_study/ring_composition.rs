//! Cross-check the analytical probabilities with the unmodified ordinary
//! wallet.
use super::*;
use rand::RngExt;

const DATA: &str = include_str!("../../../../../../docs/research/generated/ct-native-traffic.csv");
const RESULTS: &str =
    include_str!("../../../../../../docs/research/generated/ct-ring-checkout.json");
const LAYOUT: &str =
    include_str!("../../../../../../docs/research/generated/ct-supplier-ring-layout.csv");

fn anchor(height: u64) -> LedgerAnchor {
    LedgerAnchor {
        network: 0,
        genesis: [0; 32],
        tip: [1; 32],
        height,
        epoch: 0,
        gross_issuance: 0,
    }
}

/// Return the number of rewards in the actual wallet's twenty-member ring.
fn draw(history: &History, height: u64, rewards: &BTreeSet<Id>, rng: &mut StdRng) -> Option<usize> {
    match history.choose(anchor(height), BTH / 10, &FeeLimit { max_fee: None }, rng) {
        Ok(plan) => {
            assert_eq!(plan.rings.len(), 1);
            assert_eq!(plan.public.len(), 20);
            Some(
                plan.rings[0]
                    .ring
                    .iter()
                    .filter(|p| rewards.contains(&p.binary().unwrap()))
                    .count(),
            )
        }
        Err(e) => {
            assert!(e.to_string().contains("No same-epoch set"), "{e}");
            None
        }
    }
}

#[test]
fn certified_supplier_receipts() {
    let mut h = History::default();
    let mut marked = BTreeMap::new();
    let mut rewards = BTreeSet::new();
    let mut actual = [BTreeSet::new(), BTreeSet::new()];
    for row in LAYOUT.lines().skip(1) {
        let v: Vec<_> = row.split(',').collect();
        let epoch: u64 = v[1].parse().unwrap();
        let id = (decode(v[2]).unwrap(), v[3].parse().unwrap());
        let height: u64 = v[0].parse().unwrap();
        let members = &mut h.epochs.entry(epoch).or_default().members;
        let weight = if v[4] == "reward" {
            rewards.insert(id);
            1_000_000
        } else {
            950_000
        };
        if !v[5].is_empty() {
            marked.insert(v[5], (id, epoch, members.len()));
        }
        for (i, chosen) in actual.iter_mut().enumerate() {
            if v[6 + i] == "1" {
                chosen.insert(id);
            }
        }
        members.push(Member { id, height, weight });
    }
    for ring in &actual {
        assert_eq!(ring.len(), 20);
        assert_eq!(ring.intersection(&rewards).count(), 17);
    }
    let mut rng = StdRng::seed_from_u64(17891);
    for name in ["older_sale", "newer_sale", "earlier_receipt"] {
        let (id, epoch, index) = marked[name];
        let birth = h.epochs[&epoch].members[index].height;
        h.owned.clear();
        // A small test invoice fits each receipt, including the 0.75 BTH note.
        let value = match name {
            "older_sale" => 3 * BTH / 4,
            "newer_sale" => 4925 * BTH / 100,
            _ => 4935 * BTH / 100,
        };
        h.owned.insert(id.0, (epoch, index, value));
        h.epochs.get_mut(&epoch).unwrap().issued =
            u128::from(BTH) * if epoch == 0 { 863_950 } else { 41_600 };
        let mut histogram = BTreeMap::new();
        for _ in 0..2048 {
            let n = draw(&h, 18111, &rewards, &mut rng);
            assert_eq!(n.is_none(), epoch == 0);
            if let Some(n) = n {
                assert!((16..=19).contains(&n));
                *histogram.entry(n).or_insert(0usize) += 1;
            }
        }
        println!("{name} birth={birth} selected reward counts {histogram:?}");
    }
}

struct Trace<'a> {
    counts: &'a [u64],
    newest_birth: usize,
    newest_age: usize,
    old_percent: u32,
    lag: usize,
    outputs: u32,
}
impl Trace<'_> {
    fn sample(&self, active: bool, rng: &mut StdRng) -> usize {
        let tip = self.newest_birth + self.newest_age;
        let birth = self.newest_birth - if active { 0 } else { self.lag };
        let epoch = u64::from(active);
        let share = if active {
            100 - self.old_percent
        } else {
            self.old_percent
        };
        let mut h = History::default();
        let pool = h.epochs.entry(epoch).or_default();
        pool.issued = u128::from(BTH) * if active { 30_300 } else { 863_950 };
        let mut rewards = BTreeSet::new();
        let (min, max) = crate::decoy_selection::age_similarity_envelope((tip - birth) as u64);
        for height in tip - max as usize..=tip - min as usize {
            // The native trace supplies the number of transactions. The CT
            // scenario assigns both sibling outputs to the same origin.
            let id = |ordinal: u64, index| {
                let mut hash = [0u8; 32];
                hash[..8].copy_from_slice(&(height as u64).to_le_bytes());
                hash[8..16].copy_from_slice(&ordinal.to_le_bytes());
                (hash, index)
            };
            if active {
                let key = id(0, 0);
                rewards.insert(key);
                pool.members.push(Member {
                    id: key,
                    height: height as u64,
                    weight: 1_000_000,
                });
            }
            for ordinal in 1..=self.counts[height] {
                let real = height == birth && ordinal == 1;
                if real || rng.random_range(0..100u32) < share {
                    if real {
                        h.owned
                            .insert(id(ordinal, 0).0, (epoch, pool.members.len(), 50 * BTH));
                    }
                    for index in 0..self.outputs {
                        pool.members.push(Member {
                            id: id(ordinal, index),
                            height: height as u64,
                            weight: 950_000,
                        });
                    }
                }
            }
        }
        match draw(&h, tip as u64, &rewards, rng) {
            None => 0,
            Some(0) => 1,
            Some(_) => 2,
        }
    }
}

#[test]
#[ignore = "replays the empirical distribution of ordered transfer pairs"]
fn traffic_ring_draws() {
    let counts: Vec<u64> = DATA
        .lines()
        .skip(1)
        .map(|r| r.split_once(',').unwrap().1.parse().unwrap())
        .collect();
    let cases: serde_json::Value = serde_json::from_str(RESULTS).unwrap();
    let mut rng = StdRng::seed_from_u64(0x20261206);
    const TRIALS: usize = 4096;
    for case in cases["rings"]
        .as_array()
        .unwrap()
        .iter()
        .chain(cases["sensitivity"].as_array().unwrap())
    {
        if case.get("control").is_some() {
            continue;
        }
        let newest_age = case["newer_age"].as_u64().unwrap() as usize;
        let old_percent = case["older_percent"].as_u64().unwrap() as u32;
        let lag = case["lag"]
            .as_u64()
            .unwrap_or(cases["lag"].as_u64().unwrap()) as usize;
        let outputs = case["outputs"].as_u64().unwrap_or(2) as u32;
        let first = 1
            + lag
            + crate::decoy_selection::age_similarity_window_width((720 + lag) as u64) as usize;
        let mut cumulative = Vec::new();
        let mut sum = 0u64;
        for b in first..counts.len() - 720 {
            sum += counts[b] * counts[b - lag];
            cumulative.push(sum);
        }
        if lag == 240 {
            assert_eq!(sum, cases["transfer_pairs"].as_u64().unwrap());
        }
        let mut bins = [0usize; 6];
        for _ in 0..TRIALS {
            let position = rng.random_range(0..sum);
            let newest_birth = first + cumulative.partition_point(|&v| v <= position);
            let trace = Trace {
                counts: &counts,
                newest_birth,
                newest_age,
                old_percent,
                lag,
                outputs,
            };
            let old = trace.sample(false, &mut rng);
            let new = trace.sample(true, &mut rng);
            bins[old * 3 + new] += 1;
        }
        for (i, n) in bins.iter().enumerate() {
            let p: f64 = case["states"][i].as_str().unwrap().parse().unwrap();
            let expected = TRIALS as f64 * p;
            // Binomial variation for one category of the joint draw. Quoted
            // probabilities are rounded to nine decimal places.
            assert!(
                (*n as f64 - expected).abs() <= 6. * (expected * (1. - p)).sqrt() + 2.,
                "age={newest_age} old={old_percent}% bin={i} expected={expected} observed={n}"
            );
        }
        println!("age={newest_age} older={old_percent}% lag={lag} outputs={outputs} {bins:?}");
    }
}
