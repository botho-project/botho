//! Exercise the ordinary selector on rewards either side of a certified epoch
//! boundary.
use super::*;

const HEIGHT: u64 = 17_885;
const NOTE: u64 = 50 * BTH;
const LAYOUT: &str = include_str!("../../../../../../docs/research/generated/ct-epoch-funding.csv");
type Owned = BTreeMap<[u8; 32], (u64, usize, u64)>;

struct Fixture {
    history: History,
    positions: BTreeMap<Id, (u64, usize)>,
    notes: [Vec<usize>; 2],
}

#[derive(Default)]
struct Quote {
    epoch: Option<u64>,
    inputs: usize,
    fee: u64,
}

impl Fixture {
    fn load() -> Self {
        let mut history = History::default();
        let mut positions = BTreeMap::new();
        let mut notes = [Vec::new(), Vec::new()];
        for (epoch, bth) in [(0, 863_950u64), (1, 30_300)] {
            history.epochs.entry(epoch).or_default().issued = u128::from(bth) * u128::from(BTH);
        }
        for row in LAYOUT.lines().skip(1) {
            let fields: Vec<_> = row.split(',').collect();
            let epoch: u64 = fields[0].parse().unwrap();
            let height: u64 = fields[1].parse().unwrap();
            let id = (decode(fields[2]).unwrap(), fields[3].parse().unwrap());
            let weight = fields[4].parse().unwrap();
            let members = &mut history.epochs.get_mut(&epoch).unwrap().members;
            assert!(members.last().is_none_or(|m| m.height <= height));
            let index = members.len();
            assert!(positions.insert(id, (epoch, index)).is_none());
            if fields[5] == "1" {
                assert!((17_080..17_480).contains(&height) && weight == 1_000_000);
                let width = 2 * ((HEIGHT - height) / 20);
                assert!(height - width >= 16_980 && height + width <= 17_580);
                notes[epoch as usize].push(index);
            }
            members.push(Member { id, height, weight });
        }
        assert_eq!(notes.each_ref().map(Vec::len), [200, 200]);
        Self {
            history,
            positions,
            notes,
        }
    }

    fn quote(&mut self, owned: &Owned, amount: u64, cap: Option<u64>, seed: u64) -> Quote {
        self.history.owned.clone_from(owned);
        let mut anchor = LedgerAnchor {
            network: 0,
            genesis: [0; 32],
            tip: [1; 32],
            height: HEIGHT,
            epoch: 0,
            gross_issuance: 0,
        };
        let selection = self.history.choose(
            anchor,
            amount,
            &FeeLimit { max_fee: cap },
            &mut StdRng::seed_from_u64(seed),
        );
        let plan = match selection {
            Ok(plan) => plan,
            Err(error) => {
                let message = error.to_string();
                assert!(
                    message.starts_with("No same-epoch set")
                        || message.contains("exceeds --max-fee"),
                    "{message}"
                );
                return Quote::default();
            }
        };
        let epoch = self.positions[&plan.rings[0].spend.binary().unwrap()].0;
        let pool = &self.history.epochs[&epoch];
        anchor.epoch = epoch;
        anchor.gross_issuance = pool.issued;
        let mut charges = 0u128;
        for ring in &plan.rings {
            let real = ring.spend.binary().unwrap();
            let (_, index) = self.positions[&real];
            assert_eq!(owned[&real.0], (epoch, index, NOTE));
            let mut oldest = HEIGHT;
            let mut weight = 0;
            for outpoint in &ring.ring {
                let (member_epoch, i) = self.positions[&outpoint.binary().unwrap()];
                assert_eq!(member_epoch, epoch);
                oldest = oldest.min(pool.members[i].height);
                weight = weight.max(pool.members[i].weight);
            }
            charges += u128::from(wallet_input_charge(anchor, NOTE, weight, oldest).unwrap());
        }
        let inputs = plan.rings.len();
        assert_eq!(plan.public.len(), 20 * inputs);
        let sum = u128::from(NOTE) * inputs as u128;
        let (fee, change) = wallet_quote(sum, amount, inputs, charges).unwrap();
        assert_eq!(
            u128::from(amount) + u128::from(fee) + u128::from(change),
            sum
        );
        assert!(cap.is_none_or(|c| fee <= c));
        Quote {
            epoch: Some(epoch),
            inputs,
            fee,
        }
    }
}

#[test]
#[ignore = "exports independent purchase quotes to BOTHO_CT_EPOCH_CSV"]
fn two_epoch_wallets() {
    let mut fixture = Fixture::load();
    let path = std::env::var_os("BOTHO_CT_EPOCH_CSV").expect("set BOTHO_CT_EPOCH_CSV");
    let mut out = BufWriter::new(std::fs::File::create(path).unwrap());
    writeln!(out,"notes,old_notes,seed,order,amount_pico,cap_pico,epoch,inputs,fee_pico,old_fee,new_fee,split_old_fee,split_new_fee").unwrap();
    for seed in 0..64u64 {
        let mut notes = fixture.notes.clone();
        let mut placement = StdRng::seed_from_u64(seed);
        for members in &mut notes {
            members.shuffle(&mut placement);
        }
        for count in [2usize, 20] {
            let balance = count as u64 * NOTE;
            let mut orders = vec![
                ("one", BTH),
                ("five", 5 * BTH),
                ("twenty_five", 25 * BTH),
                ("seventy_five", 75 * BTH),
                ("half", balance / 2),
            ];
            if count == 20 {
                orders.push(("three_quarters", balance * 3 / 4));
            }
            for old_count in 0..=count {
                let mut holdings = [Owned::new(), Owned::new()];
                for (epoch, n) in [old_count, count - old_count].into_iter().enumerate() {
                    for &i in &notes[epoch][..n] {
                        let id = fixture.history.epochs[&(epoch as u64)].members[i].id;
                        assert_eq!(id.1, 0);
                        holdings[epoch].insert(id.0, (epoch as u64, i, NOTE));
                    }
                }
                let all: Owned = holdings
                    .iter()
                    .flat_map(|group| group.iter().map(|(&k, &v)| (k, v)))
                    .collect();
                assert_eq!(all.len(), count);
                for &(order, amount) in &orders {
                    for cap in [None, Some(amount / 10), Some(65 * BTH / 100)] {
                        // A fresh RNG per comparison pairs the first epoch's draws;
                        // the normal selector advances its RNG after a failed epoch.
                        let draw = 1_000_000 + seed;
                        let selected = fixture.quote(&all, amount, cap, draw);
                        let old = fixture.quote(&holdings[0], amount, cap, draw);
                        let new = fixture.quote(&holdings[1], amount, cap, draw);
                        if old.epoch.is_some() {
                            assert_eq!((selected.epoch, selected.fee), (old.epoch, old.fee));
                        }
                        // Split the invoice and its fee budget in proportion to
                        // endowment, with the second payment receiving the remainder.
                        let mut part = [0; 2];
                        if old_count > 0 && old_count < count {
                            let fraction = |n: u64| {
                                ((u128::from(n) * old_count as u128) / count as u128) as u64
                            };
                            let a = fraction(amount);
                            part[0] = fixture.quote(&holdings[0], a, cap.map(fraction), draw).fee;
                            part[1] = fixture
                                .quote(&holdings[1], amount - a, cap.map(|c| c - fraction(c)), draw)
                                .fee;
                        }
                        writeln!(
                            out,
                            "{count},{old_count},{seed},{order},{amount},{},{},{},{},{},{},{},{}",
                            cap.unwrap_or(0),
                            selected.epoch.map_or(-1, |e| e as i64),
                            selected.inputs,
                            selected.fee,
                            old.fee,
                            new.fee,
                            part[0],
                            part[1]
                        )
                        .unwrap();
                    }
                }
            }
        }
    }
}

#[test]
fn adjacent_reward_quotes() {
    // The two fixed CLI rings contain twenty adjacent rewards each. Match
    // their oldest ages in both columns to isolate the epoch issuance effect.
    for oldest in [17_260, 17_280] {
        let mut fees = Vec::new();
        for (epoch, issued) in [(0, 863_950u64), (1, 30_300)] {
            let anchor = LedgerAnchor {
                network: 0,
                genesis: [0; 32],
                tip: [1; 32],
                height: HEIGHT,
                epoch,
                gross_issuance: u128::from(issued) * u128::from(BTH),
            };
            let charge = wallet_input_charge(anchor, NOTE, 1_000_000, oldest).unwrap();
            let (fee, change) =
                wallet_quote(u128::from(NOTE), 25 * BTH, 1, u128::from(charge)).unwrap();
            assert_eq!(25 * BTH + fee + change, NOTE);
            fees.push(fee);
        }
        assert_eq!(fees, [706_158_430_208, 603_079_215_104]);
    }
}
