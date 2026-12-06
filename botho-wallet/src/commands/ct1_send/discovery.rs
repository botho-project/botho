//! Recover funding locally from the public committed chain. Keep only the
//! metadata needed for selection after scanning each page of ciphertexts.
use super::*;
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
            let next_offset = page.next_offset;
            history.scan_page(page, block, magic, genesis, keys, scanner)?;
            match next_offset {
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
    history.choose(anchor, amount, &mut OsRng)
}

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

impl History {
    fn scan_page(
        &mut self,
        page: Page,
        block: [u8; 32],
        magic: u32,
        genesis: [u8; 32],
        keys: &WalletKeys,
        scanner: &WalletScanner<'_>,
    ) -> Result<()> {
        for raw in page.records {
            let (point, created) = raw.location();
            ensure!(created == page.height, "funding output at wrong height");
            let (mut record, kem) = raw.unpack(&point)?;
            let (epoch, weight) = match &mut record {
                SettledRecord::Reward(r) => {
                    ensure!(
                        page.offset == 0 && r.block == block && r.amount > 0,
                        "invalid mining reward in history"
                    );
                    let epoch = page.height / ORIGIN_EPOCH_BLOCKS;
                    let funds = self.epochs.entry(epoch).or_default();
                    funds.issued = funds
                        .issued
                        .checked_add(r.amount.into())
                        .context("epoch issuance overflow")?;
                    // Scan pages carry the entire mint. Only the miner payout can
                    // fund this input; the lottery share still counts toward issuance.
                    r.amount = botho::monetary::miner_payout(r.height, r.amount);
                    (epoch, 1_000_000)
                }
                SettledRecord::Payment { index, bytes, .. } => (
                    bth_ct1_archive::payment_epoch(magic, genesis, *index, bytes)
                        .map_err(anyhow::Error::msg)?,
                    950_000,
                ),
            };
            let epoch_members = &mut self.epochs.entry(epoch).or_default().members;
            if let Some((opening, key)) =
                funding::recover_owned(&record, kem, magic, genesis, keys, scanner)?
            {
                let image = *KeyImage::from(&key).as_bytes();
                ensure!(
                    self.owned
                        .insert(image, (epoch, epoch_members.len(), opening.amount))
                        .is_none(),
                    "repeated owned target"
                );
            }
            epoch_members.push(Member {
                id: point.binary()?,
                height: page.height,
                weight,
            });
        }
        for image in page.key_images {
            self.owned.remove(&decode(&image)?);
        }
        Ok(())
    }

    fn choose(self, mut anchor: LedgerAnchor, amount: u64, rng: &mut impl Rng) -> Result<Plan> {
        let mut groups: BTreeMap<u64, Vec<(usize, u64)>> = BTreeMap::new();
        for (_, (epoch, index, value)) in self.owned {
            groups.entry(epoch).or_default().push((index, value));
        }
        for (epoch, mut owned) in groups {
            let pool = &self.epochs[&epoch];
            anchor.epoch = epoch;
            anchor.gross_issuance = pool.issued;
            // Largest first, oldest first on ties. Stop at the first set that
            // covers the amount and the exact private charge.
            owned.sort_by_key(|&(i, value)| (Reverse(value), pool.members[i].height, i));
            let mut picked = Vec::new();
            for (i, value) in owned {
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
                picked.push(Choice {
                    real: member,
                    value,
                    window: &pool.members[first..end],
                });
                let Some(decoys) = disjoint_decoys(&picked, rng) else {
                    picked.pop();
                    continue;
                };
                let sum = picked.iter().map(|s| u128::from(s.value)).sum();
                if sum >= u128::from(amount) {
                    let mut rings = Vec::new();
                    let mut charges = 0u128;
                    for (choice, selected) in picked.iter().zip(decoys) {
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
                        let mut ring: Vec<_> = selected.iter().map(|m| outpoint(m.id)).collect();
                        ring.push(outpoint(choice.real.id));
                        rings.push(Selection {
                            spend: outpoint(choice.real.id),
                            ring,
                        });
                    }
                    if wallet_quote(sum, amount, rings.len(), charges).is_some() {
                        return Plan::new(rings);
                    }
                }
                if picked.len() == 16 {
                    break;
                }
            }
        }
        bail!("No same-epoch set of mature unspent inputs covers the amount and fee with 19 distinct in-window decoys per input")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    const BTH: u64 = 1_000_000_000_000;
    fn choose(
        members: usize,
        owned: &[(usize, u64)],
        age: u64,
        amount: u64,
        seed: u64,
    ) -> Result<Plan> {
        let mut history = History::default();
        let pool = history.epochs.entry(0).or_default();
        pool.issued = 1000 * u128::from(BTH);
        for i in 0..members {
            pool.members.push(Member {
                id: ([i as u8; 32], 0),
                height: 40,
                weight: 950_000,
            });
        }
        for &(i, value) in owned {
            history.owned.insert([i as u8; 32], (0, i, value));
        }
        history.choose(
            LedgerAnchor {
                network: 0,
                genesis: [0; 32],
                tip: [1; 32],
                height: 40 + age,
                epoch: 0,
                gross_issuance: 0,
            },
            amount,
            &mut StdRng::seed_from_u64(seed),
        )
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
    fn sparse_immature_or_unaffordable_inputs_fail_locally() {
        assert!(choose(19, &[(0, 50 * BTH)], 220, BTH, 12).is_err());
        assert!(choose(20, &[(0, 50 * BTH)], 9, BTH, 12).is_err());
        assert!(choose(20, &[(0, BTH)], 200, BTH, 12).is_err());
        assert!(choose(20, &[(0, 50 * BTH)], 10, BTH, 12).is_ok());
    }
}

#[cfg(test)]
mod miner_rewards;
