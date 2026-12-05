//! Funded household payments in the candidate's bootstrap epoch, with exact
//! lottery kernels.
#[allow(dead_code)]
#[path = "common/funded_model.rs"]
mod funded_model;
#[allow(dead_code)]
#[path = "../../scripts/research/ct-economics/reference.rs"]
mod reference;

use botho::{
    block::calculate_block_reward,
    consensus::lottery::{
        compute_pool_accounting, draw_lottery_winners_seeded, lottery_seed_v2, reward_cap,
        LotteryFeeConfig,
    },
    monetary::mainnet_policy,
};
use bth_cluster_tax::{
    amount_matched_ring_floor_factor, spend_demurrage_charge_with_exit_rate, ClusterFactorCurve,
    LotteryDrawConfig, RingFloorInput, BLOCKS_PER_YEAR_5S,
};
use funded_model::{Model, BTH};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[path = "common/payout_enrollment.rs"]
mod payout_enrollment;
use payout_enrollment::Registry;

const PER_TIER: usize = 20;
const MINER: usize = 2 * PER_TIER;
const ROUNDS: u64 = 6;
type Id = [u8; 36];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    NativeFunding,
    PrivateFunding,
    Purchase,
    Change,
    Mint,
    Award,
}

impl Source {
    fn native(self) -> bool {
        matches!(self, Self::NativeFunding | Self::Mint | Self::Award)
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
enum Funding {
    EqualCountNative,
    EqualValueNative,
    EqualCountPrivate,
    ExpiredNative,
}

const HIGH_WEALTH: u128 = 10_000_000 * BTH as u128;

#[derive(Clone, Copy, Debug, Serialize)]
enum FeeRule {
    PerInput,
    HiddenFactors,
    WealthCurve,
}

impl FeeRule {
    fn quote(self, inputs: &[(u64, u64)], total: u64) -> u64 {
        // All members in each synthetic ring have its assigned origin. Age has no
        // effect under the fixed bootstrap accrual rate. Each output receives
        // background tags.
        let due =
            |v, f| spend_demurrage_charge_with_exit_rate(v, f, 1000, 0, 0, 200, BLOCKS_PER_YEAR_5S);
        let charge = match self {
            Self::PerInput => inputs.iter().map(|&(v, f)| due(v, f)).sum(),
            Self::HiddenFactors => {
                let sum: u128 = inputs
                    .iter()
                    .map(|&(v, f)| u128::from(v) * u128::from(f))
                    .sum();
                due(total, (sum / u128::from(total)).try_into().unwrap())
            }
            Self::WealthCurve => {
                let members: Vec<_> = inputs
                    .iter()
                    .map(|&(v, f)| [(v, if f == 1000 { 0 } else { HIGH_WEALTH }); 20])
                    .collect();
                let rings: Vec<_> = inputs
                    .iter()
                    .zip(&members)
                    .map(|(&(v, _), m)| RingFloorInput {
                        pseudo_amount: v,
                        members: m,
                    })
                    .collect();
                due(
                    total,
                    amount_matched_ring_floor_factor(&rings, &ClusterFactorCurve::default_params()),
                )
            }
        };
        let base = inputs.len().max(2) as u64 * reference::UNIT;
        base + u64::try_from(reference::quantize(u128::from(charge), 2)).unwrap()
    }
}

struct Purchase {
    fee: u64,
    mixed: bool,
}

fn tier(owner: usize) -> usize {
    owner / PER_TIER
}
fn initial(owner: usize) -> u64 {
    [100, 1000][tier(owner)] * BTH
}

struct Books {
    ledger: Model,
    source: BTreeMap<Id, Source>,
    factor: BTreeMap<Id, u64>,
}

impl Books {
    fn new(funding: Funding) -> Self {
        let mut b = Self {
            ledger: Model::default(),
            source: BTreeMap::new(),
            factor: BTreeMap::new(),
        };
        let high = ClusterFactorCurve::default_params().factor(HIGH_WEALTH);
        for owner in 0..MINER {
            let count = match funding {
                Funding::EqualValueNative => initial(owner) / (10 * BTH),
                _ => 10,
            };
            let source = if matches!(funding, Funding::EqualCountPrivate) {
                Source::PrivateFunding
            } else {
                Source::NativeFunding
            };
            for j in 0..count {
                let factor = if j < count * [3, 7][tier(owner)] / 10 {
                    high
                } else {
                    1000
                };
                b.add(owner, initial(owner) / count, 0, source, factor);
            }
        }
        b
    }
    fn add(&mut self, owner: usize, amount: u64, h: u64, kind: Source, factor: u64) {
        let id = self.ledger.add(owner, amount, h, kind == Source::Award);
        self.source.insert(id, kind);
        self.factor.insert(id, factor);
    }
    fn spend(&mut self, owner: usize, amount: u64, h: u64, rule: FeeRule) -> Option<Purchase> {
        let mut available: Vec<_> = self
            .ledger
            .coins
            .values()
            .filter(|c| c.owner == owner && !c.spent && !c.payout && h - c.created >= 10)
            .collect();
        available.sort_unstable_by_key(|c| (std::cmp::Reverse(c.value), c.created, c.id));
        let mut total = 0;
        let mut terms = Vec::new();
        let mut inputs = Vec::new();
        for coin in available.into_iter().take(16) {
            inputs.push(coin.id);
            total += coin.value;
            terms.push((coin.value, self.factor[&coin.id]));
            let fee = rule.quote(&terms, total);
            if total > amount + fee {
                let change = total - amount - fee;
                for id in inputs {
                    self.ledger.coins.get_mut(&id).unwrap().spent = true;
                }
                let receiver = tier(owner) * PER_TIER + (owner + 1) % PER_TIER;
                self.add(receiver, amount, h, Source::Purchase, 1000);
                self.add(owner, change, h, Source::Change, 1000);
                return Some(Purchase {
                    fee,
                    mixed: terms.iter().any(|&(_, f)| f != terms[0].1),
                });
            }
        }
        None
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Outcome {
    funded: [u64; 2],
    mixed_inputs: [u64; 2],
    fee_above_payment: [u64; 2],
    fees: [u64; 2],
    awards: [u64; 3],
    // Funding, purchase, change, miner coinbase, prior award.
    winning_sources: [u64; 5],
    distinct_private_above_floor: usize,
    distinct_private_named: usize,
    burn: u64,
    reserve: u64,
}

fn synthetic_hash(seed: u64, height: u64, domain: u8) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"Botho household draw study v1");
    hash.update(seed.to_le_bytes());
    hash.update(height.to_le_bytes());
    hash.update([domain]);
    hash.finalize().into()
}

fn simulate(
    funding: Funding,
    proportional: bool,
    admit_private: bool,
    seed: u64,
    rule: FeeRule,
) -> Outcome {
    simulate_with_registry(funding, proportional, admit_private, seed, rule, None)
}

fn simulate_with_registry(
    funding: Funding,
    proportional: bool,
    admit_private: bool,
    seed: u64,
    rule: FeeRule,
    mut registry: Option<&mut Registry>,
) -> Outcome {
    let mut books = Books::new(funding);
    let cfg = LotteryFeeConfig {
        pool_fraction_permille: 800,
        draw_config: LotteryDrawConfig::default(),
    };
    let mut o = Outcome::default();
    let mut minted = 0u128;
    let mut mature_private = BTreeSet::new();
    let mut named_private = BTreeSet::new();
    let (start, rounds) = match funding {
        Funding::ExpiredNative => (10_725, 2),
        _ => (1024, ROUNDS),
    };
    let interval = 775;
    let end = start + (rounds - 1) * interval + MINER as u64;
    for h in 1..=end {
        // Independent output IDs keep the next payment and mint paired even when draws
        // differ.
        books.ledger.serial = 1_000_000 + h * 16;
        let mut fee = 0;
        if h >= start {
            let slot = (h - start) % interval;
            if slot < MINER as u64 {
                let owner = slot as usize;
                let amount = if proportional {
                    initial(owner) / 20
                } else {
                    5 * BTH
                };
                if let Some(purchase) = books.spend(owner, amount, h, rule) {
                    let t = tier(owner);
                    fee = purchase.fee;
                    o.mixed_inputs[t] += u64::from(purchase.mixed);
                    o.fee_above_payment[t] += u64::from(fee > amount);
                    o.funded[t] += 1;
                    o.fees[t] += fee;
                }
            }
        }
        let reward = calculate_block_reward(h, minted);
        let emission = mainnet_policy().lottery_emission_share(h, reward);
        assert_eq!(
            emission, 0,
            "this experiment is restricted to bootstrap heights"
        );
        if fee > 0 || o.reserve > 0 {
            let draw_seed = lottery_seed_v2(
                &synthetic_hash(seed, h - 1, 0),
                &synthetic_hash(seed, h - 1, 1),
                h,
            );
            let mut candidates = books.ledger.candidates(h, &draw_seed);
            mature_private.extend(
                candidates
                    .iter()
                    .filter(|c| !books.source[&c.id].native())
                    .map(|c| c.id),
            );
            if !admit_private {
                candidates.retain(|c| books.source[&c.id].native());
            }
            if let Some(registry) = registry.as_deref_mut() {
                registry.enroll_for_draw(&books, h, &draw_seed, &cfg.draw_config, &mut candidates);
            }
            let cap = reward_cap(&candidates, h, reward, &cfg);
            let acct = compute_pool_accounting(fee, emission, u128::from(o.reserve), cap, &cfg);
            let draw = draw_lottery_winners_seeded(&candidates, fee, &acct, h, &draw_seed, &cfg);
            let paid = draw.winners.iter().map(|w| w.payout).sum::<u64>();
            if let Some(registry) = registry.as_deref_mut() {
                registry.record_pool(paid);
            }
            o.reserve = acct.carryover_after(paid).try_into().unwrap();
            o.burn += acct.fee_burn;
            books.ledger.serial = 1_000_000 + h * 16 + 3;
            for w in draw.winners {
                let source_id = match registry.as_deref_mut() {
                    Some(registry) => registry.credit(w.utxo_id, w.payout),
                    None => w.utxo_id,
                };
                let owner = books.ledger.coins[&source_id].owner;
                o.awards[tier(owner)] += w.payout;
                let k = match books.source[&source_id] {
                    Source::NativeFunding | Source::PrivateFunding => 0,
                    Source::Purchase => 1,
                    Source::Change => 2,
                    Source::Mint => 3,
                    Source::Award => 4,
                };
                o.winning_sources[k] += 1;
                if registry.is_none() && !books.source[&source_id].native() {
                    named_private.insert(source_id);
                }
                books.add(owner, w.payout, h, Source::Award, 1000);
            }
        }
        books.ledger.serial = 1_000_000 + h * 16 + 10;
        books.add(MINER, reward - emission, h, Source::Mint, 1000);
        minted += u128::from(reward);
    }
    for t in 0..2 {
        // Every successful buyer pays another member of the same tier.
        let held = (t * PER_TIER..(t + 1) * PER_TIER)
            .map(|owner| books.ledger.accounted(owner))
            .sum::<u128>();
        assert_eq!(
            held,
            u128::from(initial(t * PER_TIER)) * PER_TIER as u128 + u128::from(o.awards[t])
                - u128::from(o.fees[t])
        );
    }
    assert_eq!(
        books.ledger.accounted(MINER),
        minted + u128::from(o.awards[2])
    );
    assert_eq!(
        o.fees.iter().sum::<u64>(),
        o.awards.iter().sum::<u64>() + o.burn + o.reserve
    );
    assert!(named_private.is_subset(&mature_private));
    o.distinct_private_above_floor = mature_private.len();
    o.distinct_private_named = named_private.len();
    assert!(o.distinct_private_above_floor > 0);
    if !admit_private {
        assert_eq!(o.winning_sources[1..3], [0, 0]);
        if matches!(funding, Funding::EqualCountPrivate | Funding::ExpiredNative) {
            assert_eq!(o.awards[..2], [0, 0]);
        }
    }
    o
}

#[test]
#[ignore = "multi-seed economic measurement"]
fn funded_household_draws() {
    let mut rows = Vec::new();
    for funding in [
        Funding::EqualCountNative,
        Funding::EqualValueNative,
        Funding::EqualCountPrivate,
        Funding::ExpiredNative,
    ] {
        for proportional in [false, true] {
            for rule in [
                FeeRule::PerInput,
                FeeRule::HiddenFactors,
                FeeRule::WealthCurve,
            ] {
                for seed in 130600..130616 {
                    let native = simulate(funding, proportional, false, seed, rule);
                    let inclusive = simulate(funding, proportional, true, seed, rule);
                    assert_eq!(native.fees, inclusive.fees);
                    assert_eq!(native.funded, inclusive.funded);
                    rows.push(serde_json::json!({
                        "funding": funding, "fractional": proportional, "rule": rule,
                        "seed": seed, "current": native, "privateEligible": inclusive
                    }));
                }
            }
        }
    }
    let result = serde_json::to_vec_pretty(&rows).unwrap();
    std::fs::write(
        std::env::var_os("BOTHO_HOUSEHOLD_RESULT").expect("research result path"),
        result,
    )
    .unwrap();
}

#[test]
fn private_starting_funds_change_draw_ownership() {
    let public = simulate(
        Funding::EqualCountPrivate,
        false,
        false,
        130600,
        FeeRule::PerInput,
    );
    let expanded = simulate(
        Funding::EqualCountPrivate,
        false,
        true,
        130600,
        FeeRule::PerInput,
    );
    assert!(expanded.awards[0] > 0 && expanded.awards[1] > 0);
    assert_eq!(public.fees, expanded.fees);
    assert_eq!(public.funded, [ROUNDS * PER_TIER as u64; 2]);
}
