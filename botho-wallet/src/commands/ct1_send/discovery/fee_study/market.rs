//! Finite funded households buying from each other or from passive merchants.
use super::*;

const ACCOUNTS: usize = 16;
const ROUNDS: usize = 12;
const AMOUNT: u64 = 5 * BTH;
const PERIOD: u64 = 80;

fn tx(height: u64, ordinal: usize) -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes[..8].copy_from_slice(&height.to_le_bytes());
    bytes[8..12].copy_from_slice(&(ordinal as u32).to_le_bytes());
    bytes
}

// In this accounting model an outpoint identifies an owned output uniquely.
// The production selector uses the entries' values and public record positions.
fn ownership_key(id: Id) -> [u8; 32] {
    let mut key = id.0;
    key[12..16].copy_from_slice(&id.1.to_le_bytes());
    key
}

fn opening(account: usize) -> u64 {
    if account % 2 == 0 {
        100
    } else {
        1000
    }
}

#[derive(Default)]
struct Account {
    owned: BTreeMap<[u8; 32], (u64, usize, u64)>,
    values: BTreeMap<Id, u64>,
}
impl Account {
    fn credit(&mut self, id: Id, index: usize, amount: u64) {
        assert!(amount > 0);
        assert!(self.values.insert(id, amount).is_none());
        assert!(self
            .owned
            .insert(ownership_key(id), (0, index, amount))
            .is_none());
    }
    fn balance(&self) -> u64 {
        self.values.values().sum()
    }
}

struct Market {
    history: History,
    accounts: Vec<Account>,
    spent: BTreeSet<Id>,
    merchant_receipts: u64,
    fees: u64,
}

#[derive(Default)]
struct Order {
    height: u64,
    inputs: usize,
    payment_inputs: usize,
    change_inputs: usize,
    fee: u64,
    change: u64,
    observation: &'static str,
}

impl Market {
    fn new(inventory: &str, seed: usize) -> Self {
        let mut history = History::default();
        let pool = history.epochs.entry(0).or_default();
        pool.issued = ISSUED;
        let mut accounts: Vec<_> = (0..ACCOUNTS).map(|_| Account::default()).collect();
        let notes: Vec<_> = (0..ACCOUNTS)
            .map(|i| denominations(opening(i), inventory))
            .collect();
        for height in 15_280..17_280 {
            pool.members.push(Member {
                id: (tx(height, 0), 0),
                height,
                weight: 1_000_000,
            });
            if !(16_480..16_680).contains(&height) || height % 2 != 0 {
                continue;
            }
            let slot = ((height - 16_480) / 2) as usize;
            for (i, account) in accounts.iter_mut().enumerate() {
                // Paired 100/1000 BTH households have the same opportunity
                // heights. Vary opening receipt ages across pairs and seeds.
                let note = (slot * 37 + 13 * seed + 11 * (i / 2)) % 100;
                let hash = tx(height, i + 1);
                if let Some(&value) = notes[i].get(note) {
                    account.credit((hash, 0), pool.members.len(), value);
                }
                for index in 0..2 {
                    pool.members.push(Member {
                        id: (hash, index),
                        height,
                        weight: 950_000,
                    });
                }
            }
        }
        for (i, account) in accounts.iter().enumerate() {
            assert_eq!(account.balance(), opening(i) * BTH);
        }
        Self {
            history,
            accounts,
            spent: BTreeSet::new(),
            merchant_receipts: 0,
            fees: 0,
        }
    }

    fn order(&mut self, buyer: usize, height: u64, cap: Option<u64>, draw: u64) -> Order {
        let at = LedgerAnchor {
            network: 0,
            genesis: [0; 32],
            tip: tx(height, 0),
            height,
            epoch: 0,
            gross_issuance: ISSUED,
        };
        let a = &mut self.accounts[buyer];
        self.history.owned = std::mem::take(&mut a.owned);
        let selection = self.history.choose(
            at,
            AMOUNT,
            &FeeLimit { max_fee: cap },
            &mut StdRng::seed_from_u64(draw),
        );
        a.owned = std::mem::take(&mut self.history.owned);
        let mut order = Order {
            height,
            ..Order::default()
        };
        let plan = match selection {
            Ok(plan) => plan,
            Err(e) => {
                let message = e.to_string();
                order.observation = if message.contains("exceeds --max-fee") {
                    "over_ceiling"
                } else {
                    assert!(message.starts_with("No same-epoch set"), "{message}");
                    "no_funding_set"
                };
                return order;
            }
        };
        (order.fee, order.change) = price(&plan, at, &a.values, AMOUNT);
        assert!(cap.is_none_or(|c| order.fee <= c));
        order.inputs = plan.rings.len();
        order.observation = "paid";
        for ring in &plan.rings {
            let id = ring.spend.binary().unwrap();
            assert!(self.spent.insert(id));
            let (epoch, index, value) = a.owned.remove(&ownership_key(id)).unwrap();
            assert_eq!(self.history.epochs[&epoch].members[index].id, id);
            assert_eq!(a.values.remove(&id), Some(value));
            if u64::from_le_bytes(id.0[..8].try_into().unwrap()) > TIP {
                order.payment_inputs += usize::from(id.1 == 0);
                order.change_inputs += usize::from(id.1 == 1);
            }
        }
        order
    }

    fn settle(&mut self, order: &Order, buyer: usize, seller: Option<usize>) {
        let height = order.height + 1;
        let hash = tx(height, buyer + 1);
        let pool = self.history.epochs.get_mut(&0).unwrap();
        for (index, (owner, value)) in [(seller, AMOUNT), (Some(buyer), order.change)]
            .into_iter()
            .enumerate()
        {
            if value == 0 {
                continue;
            }
            let id = (hash, index as u32);
            if let Some(i) = owner {
                self.accounts[i].credit(id, pool.members.len(), value);
            } else {
                self.merchant_receipts += value;
            }
            pool.members.push(Member {
                id,
                height,
                weight: 950_000,
            });
        }
        self.fees += order.fee;
    }
}

struct Scenario<'a> {
    inventory: &'a str,
    recycle: bool,
    batch: bool,
    caps: [Option<u64>; 2],
    seed: usize,
}

impl Scenario<'_> {
    fn run(&self, f: &mut impl Write, unit: u64) {
        let mut market = Market::new(self.inventory, self.seed);
        let total: u64 = market.accounts.iter().map(Account::balance).sum();
        for round in 0..ROUNDS {
            let old: Vec<_> = market.accounts.iter().map(Account::balance).collect();
            let mut received = [0u64; ACCOUNTS];
            let mut orders: Vec<_> = (0..ACCOUNTS).map(|_| Order::default()).collect();
            let shift = 1 + (round + self.seed) % (ACCOUNTS - 1);
            let step = if self.batch { ACCOUNTS } else { 1 };
            for first in (0..ACCOUNTS).step_by(step) {
                let height = TIP + PERIOD * round as u64 + PERIOD * first as u64 / ACCOUNTS as u64;
                let buyers: Vec<_> = (first..first + step)
                    .map(|i| (i + round + self.seed) % ACCOUNTS)
                    .collect();
                for &buyer in &buyers {
                    let draw = (self.seed * ROUNDS * ACCOUNTS + round * ACCOUNTS + buyer) as u64;
                    orders[buyer] = market.order(buyer, height, self.caps[buyer % 2], draw);
                }
                // Orders quoted at one parent see exactly the same history.
                for &buyer in &buyers {
                    let order = &orders[buyer];
                    if order.inputs == 0 {
                        continue;
                    }
                    let seller = self.recycle.then_some((buyer + shift) % ACCOUNTS);
                    if let Some(i) = seller {
                        received[i] += AMOUNT;
                    }
                    market.settle(order, buyer, seller);
                }
            }
            let capital: u64 = market.accounts.iter().map(Account::balance).sum();
            assert_eq!(capital + market.merchant_receipts + market.fees, total);
            for (i, o) in orders.iter().enumerate() {
                let balance = market.accounts[i].balance();
                let paid = if o.inputs > 0 { AMOUNT } else { 0 };
                assert_eq!(old[i] + received[i], balance + paid + o.fee);
                write!(
                    f,
                    "{unit},{},{},{},{},{},{},{},{i},{},",
                    self.inventory,
                    u8::from(self.recycle),
                    u8::from(self.batch),
                    self.caps[0].unwrap_or(0),
                    self.caps[1].unwrap_or(0),
                    self.seed,
                    round + 1,
                    opening(i)
                )
                .unwrap();
                let incoming = received[i];
                writeln!(
                    f,
                    "{},{},{},{},{},{},{},{incoming},{balance},{},{}",
                    o.height,
                    o.observation,
                    o.inputs,
                    o.payment_inputs,
                    o.change_inputs,
                    o.fee,
                    o.change,
                    market.fees,
                    market.merchant_receipts
                )
                .unwrap();
            }
        }
    }
}

#[test]
#[ignore = "writes funded household market histories to BOTHO_CT_MARKET_CSV"]
fn funded_household_market() {
    let path = std::env::var_os("BOTHO_CT_MARKET_CSV").expect("set BOTHO_CT_MARKET_CSV");
    let mut f = BufWriter::new(std::fs::File::create(path).unwrap());
    writeln!(f,"unit_pico,inventory,recycle,batch,small_cap_pico,large_cap_pico,seed,round,wallet,wealth_bth,height,result,inputs,payment_inputs,change_inputs,fee_pico,change_pico,received_pico,balance_pico,market_fees_pico,merchant_receipts_pico").unwrap();
    let unit = wallet_quote(10 * u128::from(BTH), BTH, 1, 0).unwrap().0 / 2;
    for inventory in ["one_output", "ten_equal", "ten_bth_outputs"] {
        for recycle in [false, true] {
            for batch in [false, true] {
                let limit = Some(AMOUNT / 10);
                for caps in [[None, None], [limit, limit], [limit, None], [None, limit]] {
                    for seed in 0..8 {
                        Scenario {
                            inventory,
                            recycle,
                            batch,
                            caps,
                            seed,
                        }
                        .run(&mut f, unit);
                    }
                }
            }
        }
    }
    f.flush().unwrap();
}
