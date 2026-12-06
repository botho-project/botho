//! Recover funding locally from the public committed chain. Keep only the
//! metadata needed for selection after scanning each page of ciphertexts.
use super::{super::send::FeeLimit, *};
use crate::decoy_selection::{draw_age_similarity_window, MIN_DECOY_AGE_BLOCKS};
use bth_crypto_ring_signature::KeyImage;
use bth_ct1_archive::{wallet_input_charge, wallet_quote, ORIGIN_EPOCH_BLOCKS};
use bth_util_from_random::OsRng;
use rand::{seq::SliceRandom, Rng};
use std::cmp::Reverse;

type Id = ([u8; 32], u32);
fn outpoint((id, index): Id) -> Outpoint {
    Outpoint {
        id: hex::encode(id),
        index,
    }
}

struct Member {
    id: Id,
    height: u64,
    weight: u32,
}
#[derive(Default)]
struct Epoch {
    issued: u128,
    members: Vec<Member>,
}
#[derive(Default)]
struct History {
    epochs: BTreeMap<u64, Epoch>,
    // Only unspent outputs owned by this wallet are retained here.
    owned: BTreeMap<[u8; 32], (u64, usize, u64)>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    height: u64,
    offset: usize,
    parent: String,
    block: String,
    next_offset: Option<usize>,
    records: Vec<funding::Record>,
    key_images: Vec<String>,
}

pub(super) async fn discover(
    node: &Node,
    network: bth_address_codec::Network,
    keys: &WalletKeys,
    scanner: &WalletScanner<'_>,
    amount: u64,
    limit: &FeeLimit,
) -> Result<Plan> {
    #[derive(Deserialize)]
    struct Tip {
        height: u64,
        tip: String,
    }
    let tip: Tip = node.call("node_getStatus", json!({})).await?;
    let genesis = decode(network.genesis_hash())?;
    let magic = funding::network_magic(network);
    let mut previous = genesis;
    let mut history = History::default();
    let mut height = 1u64;
    let mut block_id = None;
    let mut offset = 0;
    while height <= tip.height {
        let pages: Vec<Page> = node
            .call(
                "wallet_scanFunding",
                json!({"height":height,"offset":offset,"through":tip.height}),
            )
            .await?;
        ensure!(
            (1..=32).contains(&pages.len()),
            "invalid funding history page count"
        );
        for page in pages {
            let block = decode(&page.block)?;
            ensure!(
                height <= tip.height
                    && page.height == height
                    && page.offset == offset
                    && decode(&page.parent)? == previous
                    && block_id.is_none_or(|expected| expected == block),
                "discontinuous funding history"
            );
            block_id = Some(block);
            for raw in page.records {
                let (point, created) = raw.location();
                ensure!(created == height, "funding output at wrong height");
                let (record, kem) = raw.unpack(&point)?;
                let (epoch, weight) = match &record {
                    SettledRecord::Reward(r) => {
                        ensure!(
                            offset == 0 && r.block == block && r.amount > 0,
                            "invalid mining reward in history"
                        );
                        let epoch = height / ORIGIN_EPOCH_BLOCKS;
                        let funds = history.epochs.entry(epoch).or_default();
                        funds.issued = funds
                            .issued
                            .checked_add(r.amount.into())
                            .context("epoch issuance overflow")?;
                        (epoch, 1_000_000)
                    }
                    SettledRecord::Payment { index, bytes, .. } => (
                        bth_ct1_archive::payment_epoch(magic, genesis, *index, bytes)
                            .map_err(anyhow::Error::msg)?,
                        950_000,
                    ),
                };
                let epoch_members = &mut history.epochs.entry(epoch).or_default().members;
                if let Some((opening, key)) =
                    funding::recover_owned(&record, kem, magic, genesis, keys, scanner)?
                {
                    let image = *KeyImage::from(&key).as_bytes();
                    ensure!(
                        history
                            .owned
                            .insert(image, (epoch, epoch_members.len(), opening.amount))
                            .is_none(),
                        "repeated owned target"
                    );
                }
                epoch_members.push(Member {
                    id: point.binary()?,
                    height,
                    weight,
                });
            }
            for image in page.key_images {
                history.owned.remove(&decode(&image)?);
            }
            match page.next_offset {
                Some(next) => {
                    ensure!(next > offset, "nonadvancing funding page");
                    offset = next;
                }
                None => {
                    previous = block;
                    block_id = None;
                    offset = 0;
                    height = height
                        .checked_add(1)
                        .context("funding history height overflow")?;
                }
            }
        }
    }
    ensure!(
        previous == decode(&tip.tip)?,
        "funding history differs from pinned tip"
    );
    let anchor = LedgerAnchor {
        network: magic,
        genesis,
        tip: previous,
        height: tip.height,
        epoch: 0,
        gross_issuance: 0,
    };
    history.choose(anchor, amount, limit, &mut OsRng)
}

#[derive(Clone, Copy)]
struct Choice<'a> {
    real: &'a Member,
    value: u64,
    window: &'a [Member],
}

/// Assign nineteen different decoys per input. If windows overlap, move an
/// earlier reservation when doing so makes room for another ring.
fn disjoint_decoys<'a>(choices: &[Choice<'a>], rng: &mut impl Rng) -> Option<Vec<Vec<&'a Member>>> {
    let needed = bth_ct1_archive::MIN_FUNDING_RECORDS - 1;
    let reals: BTreeSet<_> = choices.iter().map(|c| c.real.id).collect();
    let mut pools = Vec::new();
    for c in choices {
        let mut pool: Vec<_> = c.window.iter().filter(|m| !reals.contains(&m.id)).collect();
        if pool.len() < needed {
            return None;
        }
        // Once this ring alone can supply every slot, retaining further
        // candidates cannot affect feasibility. Sample the retained set uniformly.
        let limit = pool.len().min(choices.len() * needed);
        let (sample, _) = pool.partial_shuffle(rng, limit);
        pools.push(sample.to_vec());
    }
    fn reserve<'a>(
        ring: usize,
        pools: &[Vec<&'a Member>],
        owners: &mut BTreeMap<Id, (usize, &'a Member)>,
        visited: &mut [bool],
    ) -> bool {
        if visited[ring] {
            return false;
        }
        visited[ring] = true;
        // Prefer a free member. Search for a reassignment only when necessary.
        for &m in &pools[ring] {
            if let std::collections::btree_map::Entry::Vacant(slot) = owners.entry(m.id) {
                slot.insert((ring, m));
                return true;
            }
        }
        for &m in &pools[ring] {
            let prior = owners[&m.id].0;
            if reserve(prior, pools, owners, visited) {
                owners.insert(m.id, (ring, m));
                return true;
            }
        }
        false
    }
    let mut owners = BTreeMap::new();
    for ring in 0..choices.len() {
        for _ in 0..needed {
            if !reserve(ring, &pools, &mut owners, &mut vec![false; choices.len()]) {
                return None;
            }
        }
    }
    let mut rings = vec![Vec::with_capacity(needed); choices.len()];
    for (ring, member) in owners.into_values() {
        rings[ring].push(member);
    }
    Some(rings)
}

enum FundingQuote {
    MissingDecoys,
    NeedsMoreValue,
    OverLimit(u64),
    Funded(Plan),
}

fn quote_choices(
    choices: &[Choice<'_>],
    anchor: LedgerAnchor,
    amount: u64,
    max_fee: Option<u64>,
    rng: &mut impl Rng,
) -> Result<FundingQuote> {
    let Some(decoys) = disjoint_decoys(choices, rng) else {
        return Ok(FundingQuote::MissingDecoys);
    };
    let sum = choices.iter().map(|s| u128::from(s.value)).sum();
    if sum < u128::from(amount) {
        return Ok(FundingQuote::NeedsMoreValue);
    }
    let mut charges = 0u128;
    for (choice, selected) in choices.iter().zip(&decoys) {
        let oldest = selected
            .iter()
            .fold(choice.real.height, |v, m| v.min(m.height));
        let weight = selected
            .iter()
            .fold(choice.real.weight, |v, m| v.max(m.weight));
        charges += u128::from(
            wallet_input_charge(anchor, choice.value, weight, oldest)
                .map_err(anyhow::Error::msg)?,
        );
    }
    let Some((fee, _)) = wallet_quote(sum, amount, choices.len(), charges) else {
        return Ok(FundingQuote::NeedsMoreValue);
    };
    if max_fee.is_some_and(|max| fee > max) {
        return Ok(FundingQuote::OverLimit(fee));
    }
    let rings = choices
        .iter()
        .zip(decoys)
        .map(|(choice, selected)| {
            let mut ring: Vec<_> = selected.iter().map(|m| outpoint(m.id)).collect();
            let spend = outpoint(choice.real.id);
            ring.push(spend.clone());
            Selection { spend, ring }
        })
        .collect();
    Ok(FundingQuote::Funded(Plan::new(rings)?))
}

impl History {
    fn choose(
        &self,
        mut anchor: LedgerAnchor,
        amount: u64,
        limit: &FeeLimit,
        rng: &mut impl Rng,
    ) -> Result<Plan> {
        let mut groups: BTreeMap<u64, Vec<(usize, u64)>> = BTreeMap::new();
        let mut lowest_over_limit: Option<u64> = None;
        let mut record_over_limit = |fee| {
            lowest_over_limit = Some(lowest_over_limit.map_or(fee, |prior| prior.min(fee)));
        };
        let mut untried_singles = Vec::new();
        for &(epoch, index, value) in self.owned.values() {
            groups.entry(epoch).or_default().push((index, value));
        }
        for (epoch, mut owned) in groups {
            let pool = &self.epochs[&epoch];
            anchor.epoch = epoch;
            anchor.gross_issuance = pool.issued;
            // Largest first, oldest first on ties. Stop at the first set that
            // covers the amount and the exact private charge.
            owned.sort_by_key(|&(i, value)| (Reverse(value), pool.members[i].height, i));
            // With a ceiling, an input that cannot join the first set may still
            // fund a payment with other smaller outputs. Keep those inputs in
            // a separate set, reusing each real output's original age window.
            let mut sets = [Vec::new(), Vec::new()];
            let mut reached_ceiling = false;
            for (i, value) in owned {
                if value <= amount
                    && sets[0].len() == 16
                    && (!reached_ceiling || sets[1].len() == 16)
                {
                    break;
                }
                let member = &pool.members[i];
                let age = anchor.height - member.height;
                if age < MIN_DECOY_AGE_BLOCKS {
                    continue;
                }
                let (low, high) = draw_age_similarity_window(age, rng);
                let first = pool
                    .members
                    .partition_point(|m| anchor.height - m.height > high);
                let end = pool
                    .members
                    .partition_point(|m| anchor.height - m.height >= low);
                let choice = Choice {
                    real: member,
                    value,
                    window: &pool.members[first..end],
                };
                let mut tried_alone = false;
                for (index, picked) in sets.iter_mut().enumerate() {
                    if index == 1 && !reached_ceiling {
                        break;
                    }
                    if picked.len() == 16 {
                        continue;
                    }
                    tried_alone |= picked.is_empty();
                    picked.push(choice);
                    match quote_choices(picked, anchor, amount, limit.max_fee, rng)? {
                        FundingQuote::Funded(plan) => return Ok(plan),
                        FundingQuote::NeedsMoreValue => break,
                        FundingQuote::MissingDecoys => {}
                        FundingQuote::OverLimit(fee) => {
                            reached_ceiling = true;
                            record_over_limit(fee);
                        }
                    }
                    picked.pop();
                    if picked.is_empty() {
                        // The output already failed on its own.
                        break;
                    }
                }
                if !tried_alone
                    && value > amount
                    && choice.window.len() >= bth_ct1_archive::MIN_FUNDING_RECORDS
                {
                    untried_singles.push((anchor, choice));
                }
            }
        }
        // A second disjoint ring or a change output can make a combination
        // impossible even when a single input covers the exact payment. Try
        // previously unquoted singles with their original age windows after
        // the usual selection across all epochs has failed.
        for (anchor, choice) in untried_singles {
            match quote_choices(&[choice], anchor, amount, limit.max_fee, rng)? {
                FundingQuote::Funded(plan) => return Ok(plan),
                FundingQuote::OverLimit(fee) => record_over_limit(fee),
                FundingQuote::MissingDecoys | FundingQuote::NeedsMoreValue => {}
            }
        }
        if let Some(fee) = lowest_over_limit {
            limit.check(fee)?;
        }
        let reason = "No same-epoch set of mature unspent inputs covers the amount and fee with 19 distinct in-window decoys per input";
        if self.owned.is_empty() {
            bail!("{reason}. This wallet found no unspent inputs in the scanned addresses.");
        }
        match self.blocks_until_mature_value(anchor.height, amount) {
            Some(0) => bail!("{reason}"),
            Some(wait) => {
                let blocks = if wait == 1 { "block" } else { "blocks" };
                bail!("{reason}. At least {wait} more {blocks} must confirm before mature funds from one origin epoch can cover the invoice value. Fees and ring availability also apply.");
            }
            None => bail!("{reason}. Each origin epoch's unspent value is below the invoice amount before fees."),
        }
    }

    /// A lower bound using face value alone. Sum only within each origin epoch.
    /// Run after selection fails to avoid changing ordinary quotes or ring
    /// draws.
    fn blocks_until_mature_value(&self, height: u64, amount: u64) -> Option<usize> {
        let mut epochs: BTreeMap<u64, [u128; MIN_DECOY_AGE_BLOCKS as usize + 1]> = BTreeMap::new();
        for &(epoch, index, value) in self.owned.values() {
            let age = height - self.epochs[&epoch].members[index].height;
            let wait = MIN_DECOY_AGE_BLOCKS.saturating_sub(age) as usize;
            epochs.entry(epoch).or_default()[wait] += u128::from(value);
        }
        epochs
            .values()
            .filter_map(|buckets| {
                let mut mature = 0;
                buckets.iter().position(|value| {
                    mature += value;
                    mature >= u128::from(amount)
                })
            })
            .min()
    }
}

#[cfg(test)]
mod fee_study;

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    const BTH: u64 = 1_000_000_000_000;
    fn history(members: usize, owned: &[(usize, u64)], weight: u32) -> History {
        let mut history = History::default();
        let pool = history.epochs.entry(0).or_default();
        pool.issued = 1000 * u128::from(BTH);
        for i in 0..members {
            pool.members.push(Member {
                id: ([i as u8; 32], 0),
                height: 40,
                weight,
            });
        }
        for &(i, value) in owned {
            history.owned.insert([i as u8; 32], (0, i, value));
        }
        history
    }

    fn anchor(age: u64) -> LedgerAnchor {
        LedgerAnchor {
            network: 0,
            genesis: [0; 32],
            tip: [1; 32],
            height: 40 + age,
            epoch: 0,
            gross_issuance: 0,
        }
    }

    fn choose(
        members: usize,
        owned: &[(usize, u64)],
        age: u64,
        amount: u64,
        seed: u64,
    ) -> Result<Plan> {
        history(members, owned, 950_000).choose(
            anchor(age),
            amount,
            &FeeLimit { max_fee: None },
            &mut StdRng::seed_from_u64(seed),
        )
    }

    #[test]
    fn capped_payment_can_use_two_smaller_inputs_and_accepts_the_exact_fee() {
        let owned = [(0, 24 * BTH), (1, 8 * BTH / 10), (2, 8 * BTH / 10)];
        let mut at = anchor(220);
        at.gross_issuance = 850_100 * u128::from(BTH);
        let charge = |v| u128::from(wallet_input_charge(at, v, 1_000_000, 40).unwrap());
        let fee = |total, n, charges| wallet_quote(total, BTH, n, charges).unwrap().0;
        let high = fee(u128::from(owned[0].1), 1, charge(owned[0].1));
        let low = fee(u128::from(owned[1].1) * 2, 2, charge(owned[1].1) * 2);
        assert!(high > low);
        for seed in 0..8 {
            let select = |max_fee| {
                let mut funds = history(60, &owned, 1_000_000);
                funds.epochs.get_mut(&0).unwrap().issued = at.gross_issuance;
                funds.choose(
                    at,
                    BTH,
                    &FeeLimit { max_fee },
                    &mut StdRng::seed_from_u64(seed),
                )
            };
            for limit in [None, Some(high)] {
                let plan = select(limit).unwrap();
                assert_eq!(plan.rings.len(), 1);
                assert_eq!(plan.rings[0].spend.binary().unwrap(), ([0; 32], 0));
            }
            let plan = select(Some(low)).unwrap();
            assert_eq!(plan.public.len(), 40);
            assert_eq!(
                plan.rings
                    .iter()
                    .map(|r| r.spend.binary().unwrap())
                    .collect::<Vec<_>>(),
                [([1; 32], 0), ([2; 32], 0)]
            );
            let err = select(Some(low - 1)).err().unwrap();
            assert!(err.to_string().contains("exceeds --max-fee"));
        }
    }

    #[test]
    fn smaller_inputs_can_fund_each_other_after_a_combination_exceeds_the_limit() {
        let owned = [(0, 99 * BTH / 10), (1, 54 * BTH / 10), (2, 54 * BTH / 10)];
        let mut at = anchor(220);
        at.gross_issuance = 850_100 * u128::from(BTH);
        let charge = |v| u128::from(wallet_input_charge(at, v, 1_000_000, 40).unwrap());
        let price = |a: u64, b: u64| {
            wallet_quote(u128::from(a + b), 10 * BTH, 2, charge(a) + charge(b))
                .unwrap()
                .0
        };
        let cap = price(owned[1].1, owned[2].1);
        assert!(price(owned[0].1, owned[1].1) > cap);
        let mut funds = history(60, &owned, 1_000_000);
        funds.epochs.get_mut(&0).unwrap().issued = at.gross_issuance;
        let plan = funds
            .choose(
                at,
                10 * BTH,
                &FeeLimit { max_fee: Some(cap) },
                &mut StdRng::seed_from_u64(12),
            )
            .unwrap();
        assert_eq!(
            plan.rings
                .iter()
                .map(|r| r.spend.binary().unwrap())
                .collect::<Vec<_>>(),
            [([1; 32], 0), ([2; 32], 0)]
        );
    }

    #[test]
    fn exact_spend_can_fit_a_cap_below_the_change_output_fee() {
        let owned = [(0, 10 * BTH), (1, BTH + BTH / 4)];
        let plan = history(40, &owned, 950_000)
            .choose(
                anchor(220),
                BTH,
                &FeeLimit {
                    max_fee: Some(BTH / 4),
                },
                &mut StdRng::seed_from_u64(9),
            )
            .unwrap();
        assert_eq!(plan.rings.len(), 1);
        assert_eq!(plan.rings[0].spend.binary().unwrap(), ([1; 32], 0));
    }

    #[test]
    fn exact_spend_remains_available_when_a_larger_note_cannot_share_its_ring() {
        // The larger receipts cannot pay the 0.5 BTH fee with change. The
        // final receipt exactly covers the principal and one-output fee.
        for preceding in [1, 2, 17] {
            let mut owned: Vec<_> = (0..preceding).map(|i| (i, 13 * BTH / 10)).collect();
            owned.push((preceding, 5 * BTH / 4));
            for members in [19, 20, 39, 40] {
                let funds = history(members, &owned, 950_000);
                for (cap, expected_inputs) in [
                    (None, if members == 40 { 2 } else { 1 }),
                    (Some(BTH / 4), 1),
                    (Some(BTH / 4 - 1), 0),
                ] {
                    let plan = funds.choose(
                        anchor(220),
                        BTH,
                        &FeeLimit { max_fee: cap },
                        &mut StdRng::seed_from_u64(9),
                    );
                    if members < 20 || expected_inputs == 0 {
                        assert!(plan.is_err());
                        continue;
                    }
                    let plan = plan.unwrap();
                    assert_eq!(plan.rings.len(), expected_inputs);
                    assert_eq!(plan.public.len(), 20 * expected_inputs);
                    if expected_inputs == 1 {
                        assert_eq!(
                            plan.rings[0].spend.binary().unwrap(),
                            ([preceding as u8; 32], 0)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn two_inputs_require_forty_distinct_ring_members() {
        for seed in 0..32 {
            assert!(choose(39, &[(0, 50 * BTH), (1, 50 * BTH)], 220, 75 * BTH, seed).is_err());
            let plan = choose(40, &[(0, 50 * BTH), (1, 50 * BTH)], 220, 75 * BTH, seed).unwrap();
            assert_eq!(plan.rings.len(), 2);
            assert_eq!(plan.public.len(), 40);
            for (i, r) in plan.rings.iter().enumerate() {
                assert_eq!(r.ring.len(), 20);
                assert!(!r.ring.contains(&plan.rings[1 - i].spend));
            }
        }
    }

    #[test]
    fn overlapping_windows_with_just_enough_members_can_reassign_decoys() {
        let members: Vec<_> = (0..42)
            .map(|i| Member {
                id: ([i; 32], 0),
                height: i.into(),
                weight: 950_000,
            })
            .collect();
        let choices = [
            Choice {
                real: &members[39],
                value: 1,
                window: &members[..40],
            },
            Choice {
                real: &members[0],
                value: 1,
                window: &members[..20],
            },
        ];
        for seed in 0..64 {
            let decoys = disjoint_decoys(&choices, &mut StdRng::seed_from_u64(seed)).unwrap();
            assert!(decoys.iter().all(|r| r.len() == 19));
            assert_eq!(
                decoys
                    .iter()
                    .flatten()
                    .map(|m| m.id)
                    .collect::<BTreeSet<_>>()
                    .len(),
                38
            );
        }
    }

    #[test]
    fn explicit_rings_reject_a_shared_decoy() {
        let selection = |start: u8| Selection {
            spend: outpoint(([start; 32], 0)),
            ring: (start..start + 20)
                .map(|v| outpoint(([v; 32], 0)))
                .collect(),
        };
        assert!(Plan::new(vec![selection(0), selection(19)]).is_err());
        assert!(Plan::new(vec![selection(0), selection(20)]).is_ok());
    }

    #[test]
    fn maturity_message_uses_the_first_sufficient_epoch() {
        let mut h = history(4, &[(0, 8), (1, 2), (2, 10)], 950_000);
        let members = &mut h.epochs.get_mut(&0).unwrap().members;
        for (member, height) in members.iter_mut().zip([35, 42, 45, 49]) {
            member.height = height;
        }
        // At height 50 the first note is mature. The second matures in two
        // blocks and the third in five. A different origin matures in one.
        h.epochs.insert(
            1,
            Epoch {
                issued: 50,
                members: vec![Member {
                    id: ([4; 32], 0),
                    height: 41,
                    weight: 950_000,
                }],
            },
        );
        h.owned.insert([4; 32], (1, 0, 15));
        assert_eq!(h.blocks_until_mature_value(50, 8), Some(0));
        assert_eq!(h.blocks_until_mature_value(50, 14), Some(1));
        assert_eq!(h.blocks_until_mature_value(50, 18), Some(5));
        assert_eq!(h.blocks_until_mature_value(50, 21), None);
        h.owned.remove(&[4; 32]);
        assert_eq!(h.blocks_until_mature_value(50, 10), Some(2));
        assert_eq!(h.blocks_until_mature_value(52, 10), Some(0));
    }

    #[test]
    fn failed_checkout_explains_value_or_maturity_without_another_quote() {
        let reason = |members, notes: &[(usize, u64)], age| {
            choose(members, notes, age, 25 * BTH, 12)
                .err()
                .unwrap()
                .to_string()
        };
        assert!(reason(20, &[(0, 99 * BTH)], 0).contains("At least 10 more blocks"));
        assert!(reason(20, &[(0, 99 * BTH)], 9).contains("At least 1 more block must"));
        assert!(reason(20, &[(0, BTH)], 220).contains("below the invoice amount before fees"));
        assert!(reason(20, &[], 220).contains("no unspent inputs"));
        assert!(reason(19, &[(0, 99 * BTH)], 220).ends_with("distinct in-window decoys per input"));
    }

    #[test]
    fn sparse_immature_or_unaffordable_inputs_fail_locally() {
        assert!(choose(19, &[(0, 50 * BTH)], 220, BTH, 12).is_err());
        assert!(choose(20, &[(0, 50 * BTH)], 9, BTH, 12).is_err());
        assert!(choose(20, &[(0, BTH)], 200, BTH, 12).is_err());
        assert!(choose(20, &[(0, 50 * BTH)], 10, BTH, 12).is_ok());
    }
}
