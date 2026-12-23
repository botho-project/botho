//! Repeated purchases from one wallet, carrying its exact change and spent
//! inputs forward.
use super::*;

const ROUNDS: u64 = 12;

struct Trial {
    history: History,
    values: BTreeMap<Id, u64>,
    height: u64,
    background: u32,
}

fn transaction_id(height: u64, ordinal: u32) -> [u8; 32] {
    let mut id = [0; 32];
    id[..8].copy_from_slice(&height.to_le_bytes());
    id[8..12].copy_from_slice(&ordinal.to_le_bytes());
    id
}

impl Trial {
    fn advance(&mut self, through: u64) {
        // New native rewards belong to epoch one. The buyer only owns epoch-zero
        // outputs, so only old-origin third-party payments enter its decoy pool.
        let pool = self.history.epochs.get_mut(&0).unwrap();
        for height in self.height + 1..=through {
            for ordinal in 1..=self.background {
                let tx = transaction_id(height, ordinal);
                for index in 0..2 {
                    pool.members.push(Member {
                        id: (tx, index),
                        height,
                        weight: 950_000,
                    });
                }
            }
        }
        self.height = through;
    }

    fn buy(
        &mut self,
        amount: u64,
        limit: &FeeLimit,
        seed: u64,
    ) -> (usize, usize, u64, u64, &'static str) {
        let at = LedgerAnchor {
            network: 0,
            genesis: [0; 32],
            tip: transaction_id(self.height, 0),
            height: self.height,
            epoch: 0,
            gross_issuance: ISSUED,
        };
        let plan = match self
            .history
            .choose(at, amount, limit, &mut StdRng::seed_from_u64(seed))
        {
            Ok(plan) => plan,
            Err(error) => {
                let message = error.to_string();
                if message.contains("exceeds --max-fee") {
                    return (0, 0, 0, 0, "over_ceiling");
                }
                assert!(message.starts_with("No same-epoch set"), "{message}");
                return (0, 0, 0, 0, "no_funding_set");
            }
        };
        let (fee, change) = price(&plan, at, &self.values, amount);
        let mut prior_change_inputs = 0;
        for ring in &plan.rings {
            let id = ring.spend.binary().unwrap();
            let (epoch, slot, value) = self.history.owned.remove(&id.0).unwrap();
            assert_eq!(id, self.history.epochs[&epoch].members[slot].id);
            assert_eq!(self.values.remove(&id), Some(value));
            prior_change_inputs += usize::from(id.1 == 1);
        }
        self.advance(self.height + 1);
        let tx = transaction_id(self.height, self.background + 1);
        let pool = self.history.epochs.get_mut(&0).unwrap();
        pool.members.push(Member {
            id: (tx, 0),
            height: self.height,
            weight: 950_000,
        });
        if change > 0 {
            let slot = pool.members.len();
            pool.members.push(Member {
                id: (tx, 1),
                height: self.height,
                weight: 950_000,
            });
            assert!(self.values.insert((tx, 1), change).is_none());
            assert!(self.history.owned.insert(tx, (0, slot, change)).is_none());
        }
        (plan.rings.len(), prior_change_inputs, fee, change, "paid")
    }
}

struct Schedule {
    prior: u32,
    ongoing: u32,
    wealth: u64,
    inventory: &'static str,
    cadence: u64,
    amount: u64,
    cap: Option<u64>,
}

impl Schedule {
    fn run(&self, f: &mut impl Write, seed: u64) {
        let Self {
            prior,
            ongoing,
            wealth,
            inventory,
            cadence,
            amount,
            cap,
        } = *self;
        let (history, values) = history(&denominations(wealth, inventory), prior);
        let mut trial = Trial {
            history,
            values,
            height: ORIGIN_EPOCH_BLOCKS - 1,
            background: ongoing,
        };
        // A one-input quote with change and zero private charge costs two units.
        let (base, _) = wallet_quote(10 * u128::from(BTH), BTH, 1, 0).unwrap();
        let unit = base / 2;
        let mut spent = 0;
        for round in 0..ROUNDS {
            let height = TIP + cadence * round;
            trial.advance(height);
            let (inputs, from_change, fee, change, result) =
                trial.buy(amount, &FeeLimit { max_fee: cap }, seed + 256 * round);
            if inputs > 0 {
                assert!(cap.is_none_or(|max| fee <= max));
                spent += amount + fee;
            }
            let balance = trial.values.values().sum::<u64>();
            assert_eq!(trial.history.owned.len(), trial.values.len());
            assert_eq!(balance + spent, wealth * BTH);
            writeln!(f, "{unit},{prior},{ongoing},{wealth},{inventory},{cadence},{amount},{},{seed},{},{height},{result},{inputs},{from_change},{fee},{change},{balance}", cap.unwrap_or_default(), round+1).unwrap();
        }
    }
}

#[test]
#[ignore = "writes the repeated-purchase study to BOTHO_CT_REPEAT_CSV"]
fn repeated_wallet_purchases() {
    let path = std::env::var_os("BOTHO_CT_REPEAT_CSV").expect("set BOTHO_CT_REPEAT_CSV");
    let mut f = BufWriter::new(std::fs::File::create(path).unwrap());
    writeln!(f, "unit_pico,prior_traffic,ongoing_origin_traffic,wealth_bth,inventory,cadence_blocks,amount_pico,cap_pico,seed,round,quote_height,result,inputs,prior_change_inputs,fee_pico,change_pico,balance_pico").unwrap();
    for prior in [0, 3] {
        for ongoing in [0, 3] {
            for wealth in [100, 1000] {
                for inventory in [
                    "one_output",
                    "ten_equal",
                    "ten_bth_outputs",
                    "reserve_and_change",
                ] {
                    for cadence in [12, 200] {
                        for amount in [BTH, 5 * BTH] {
                            let mut ceilings = vec![None, Some(amount / 10)];
                            if amount == BTH {
                                ceilings.push(Some(51 * BTH / 100));
                            }
                            for cap in ceilings {
                                let schedule = Schedule {
                                    prior,
                                    ongoing,
                                    wealth,
                                    inventory,
                                    cadence,
                                    amount,
                                    cap,
                                };
                                for seed in 0..8 {
                                    schedule.run(&mut f, seed);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    f.flush().unwrap();
}
