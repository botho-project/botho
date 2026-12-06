//! Research-only ticket registry. A private, authenticated one-to-one
//! assignment is assumed.
use super::*;
use bth_cluster_tax::LotteryCandidate;
use rand::{rngs::StdRng, seq::SliceRandom, SeedableRng};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(super) enum Attendance {
    All,
    HalfSmall,
    HalfBoth,
}

impl Attendance {
    fn joins(self, owner: usize) -> bool {
        owner % 2 == 0
            || match self {
                Self::All => true,
                Self::HalfSmall => owner >= PER_TIER,
                Self::HalfBoth => false,
            }
    }
}

// Two outputs created by the same purchase belong to the same public
// transaction. The synthetic opening inventory uses one ten-output grant per
// household.
#[derive(Debug, Copy, Clone, Ord, PartialOrd, PartialEq, Eq)]
enum OriginTx {
    Grant(usize),
    PurchaseAt(u64),
}

#[derive(Clone)]
struct Assignment {
    source: Id,
    owner: usize,
    is_payment: bool,
    possible_outputs: usize,
    possible_transactions: usize,
}

pub(super) struct Registry {
    width: u64,
    attendance: Attendance,
    mapping_seed: u64,
    batches: BTreeSet<u64>,
    source_to_ticket: BTreeMap<Id, Id>,
    tickets: BTreeMap<Id, Assignment>,
    winning_tickets: BTreeSet<Id>,
    enrolled: [usize; 2],
    private_awards: [u64; 2],
    private_opportunities: u64,
    registered_opportunities: u64,
    eligible_by_tier: [u64; 3],
    expected_pico: [u64; 3],
    public_trace: Option<Sha256>,
}

impl Registry {
    fn new(width: u64, attendance: Attendance, mapping_seed: u64) -> Self {
        assert!(width > 0);
        Self {
            width,
            attendance,
            mapping_seed,
            batches: BTreeSet::new(),
            source_to_ticket: BTreeMap::new(),
            tickets: BTreeMap::new(),
            winning_tickets: BTreeSet::new(),
            enrolled: [0; 2],
            private_awards: [0; 2],
            private_opportunities: 0,
            registered_opportunities: 0,
            eligible_by_tier: [0; 3],
            expected_pico: [0; 3],
            public_trace: None,
        }
    }

    fn build_batch(&mut self, books: &Books, start: u64, mut sources: Vec<Id>) {
        sources.sort_unstable();
        let origins: BTreeSet<_> = sources
            .iter()
            .map(|id| {
                let c = &books.ledger.coins[id];
                match books.source[id] {
                    Source::PrivateFunding => OriginTx::Grant(c.owner),
                    Source::Purchase | Source::Change => OriginTx::PurchaseAt(c.created),
                    _ => unreachable!("private batch contained a native output"),
                }
            })
            .collect();
        if let Some(trace) = &mut self.public_trace {
            trace.update(b"registration");
            trace.update(start.to_le_bytes());
            trace.update((sources.len() as u64).to_le_bytes());
            for id in &sources {
                trace.update(id);
            }
        }
        sources.shuffle(&mut StdRng::seed_from_u64(
            self.mapping_seed ^ start.rotate_left(17),
        ));
        let count = sources.len();
        for (i, id) in sources.into_iter().enumerate() {
            let mut hash = Sha256::new();
            hash.update(b"Botho public household ticket label v1");
            hash.update(self.width.to_le_bytes());
            hash.update(start.to_le_bytes());
            hash.update((i as u64).to_le_bytes());
            let mut ticket = [0; 36];
            ticket[..32].copy_from_slice(&hash.finalize());
            let owner = books.ledger.coins[&id].owner;
            assert!(!books.ledger.coins.contains_key(&ticket));
            assert!(self.source_to_ticket.insert(id, ticket).is_none());
            assert!(self
                .tickets
                .insert(
                    ticket,
                    Assignment {
                        source: id,
                        owner,
                        is_payment: books.source[&id] != Source::PrivateFunding,
                        possible_outputs: count,
                        possible_transactions: origins.len()
                    }
                )
                .is_none());
            self.enrolled[tier(owner)] += 1;
        }
    }

    pub(super) fn enroll_for_draw(
        &mut self,
        books: &Books,
        h: u64,
        seed: &[u8; 32],
        cfg: &LotteryDrawConfig,
        candidates: &mut Vec<LotteryCandidate>,
    ) {
        // All source records in an active bin already meet both real age bounds.
        // Common entry and expiry keep the public ticket lifetime constant within a
        // bin.
        let mut new_batches: BTreeMap<u64, Vec<Id>> = BTreeMap::new();
        candidates.retain(|c| {
            if books.source[&c.id].native() {
                return true;
            }
            self.private_opportunities += 1;
            let start = c.creation_block / self.width * self.width;
            let last = start + self.width - 1;
            if h < last + cfg.min_utxo_age
                || h > start + cfg.circulation_window
                || !self.attendance.joins(books.ledger.coins[&c.id].owner)
            {
                return false;
            }
            if !self.batches.contains(&start) {
                new_batches.entry(start).or_default().push(c.id);
            }
            self.registered_opportunities += 1;
            true
        });
        for (start, members) in new_batches {
            self.build_batch(books, start, members);
            self.batches.insert(start);
        }
        self.eligible_by_tier = [0; 3];
        for c in candidates.iter_mut() {
            self.eligible_by_tier[tier(books.ledger.coins[&c.id].owner)] += 1;
            if !books.source[&c.id].native() {
                c.id = self.source_to_ticket[&c.id];
                c.creation_block = c.creation_block / self.width * self.width + self.width - 1;
                c.value = cfg.min_utxo_value;
                c.cluster_factor = 1000;
                c.tag_entropy = 0.0;
                assert!(c.is_eligible(h, cfg));
            }
        }
        let offset = Model::candidate_offset(h, seed);
        candidates.sort_unstable_by_key(|c| (c.id < offset, c.id));
        if let Some(trace) = &mut self.public_trace {
            trace.update(b"draw");
            trace.update(h.to_le_bytes());
            trace.update(seed);
            trace.update((candidates.len() as u64).to_le_bytes());
            for c in candidates.iter() {
                trace.update(c.id);
                trace.update(c.value.to_le_bytes());
                trace.update(c.cluster_factor.to_le_bytes());
                trace.update(c.tag_entropy.to_bits().to_le_bytes());
                trace.update(c.creation_block.to_le_bytes());
            }
        }
    }

    pub(super) fn record_pool(&mut self, paid: u64) {
        let count = self.eligible_by_tier.iter().sum::<u64>();
        if paid > 0 {
            for (expected, n) in self.expected_pico.iter_mut().zip(self.eligible_by_tier) {
                *expected +=
                    u64::try_from(u128::from(paid) * u128::from(n) / u128::from(count)).unwrap();
            }
        }
    }

    pub(super) fn credit(&mut self, winner: Id, value: u64) -> Id {
        if let Some(trace) = &mut self.public_trace {
            trace.update(b"award");
            trace.update(winner);
            trace.update(value.to_le_bytes());
        }
        if let Some(entry) = self.tickets.get(&winner) {
            self.winning_tickets.insert(winner);
            self.private_awards[tier(entry.owner)] += value;
            return entry.source;
        }
        winner
    }

    fn metrics(&self) -> serde_json::Value {
        let winners = self
            .winning_tickets
            .iter()
            .map(|id| &self.tickets[id])
            .collect::<Vec<_>>();
        json!({
            "conditionalExpectedPico":self.expected_pico,
            "winningReceipts":winners.iter().filter(|e| e.is_payment).count(),
            "receiptsOneTransaction":winners.iter().filter(|e| e.is_payment && e.possible_transactions==1).count(),
            "receiptsOneOutput":winners.iter().filter(|e| e.is_payment && e.possible_outputs==1).count(),
            "receiptsFewerThanSixteenTransactions":winners.iter().filter(|e| e.is_payment && e.possible_transactions<16).count(),
            "activeTickets":self.enrolled, "privateAwards":self.private_awards,
            "privateOpportunities":self.private_opportunities,"registeredOpportunities":self.registered_opportunities,
            "winningPrivateTickets":winners.len(),
            "onePossibleOutput":winners.iter().filter(|e|e.possible_outputs==1).count(),
            "onePossibleTransaction":winners.iter().filter(|e|e.possible_transactions==1).count(),
            "fewerThanFourTransactions":winners.iter().filter(|e|e.possible_transactions<4).count(),
            "fewerThanSixteenTransactions":winners.iter().filter(|e|e.possible_transactions<16).count(),
            "minPossibleTransactions":winners.iter().map(|e|e.possible_transactions).min(),
        })
    }
}

#[test]
fn private_mapping_does_not_change_public_draw_trace() {
    let trial = |secret| {
        let mut registry = Registry::new(16, Attendance::All, secret);
        registry.public_trace = Some(Sha256::new());
        let outcome = simulate_with_registry(
            Funding::EqualCountPrivate,
            false,
            true,
            130600,
            FeeRule::PerInput,
            Some(&mut registry),
        );
        let digest = registry.public_trace.take().unwrap().finalize();
        (digest, registry.source_to_ticket, outcome)
    };
    let (trace1, assignment1, a) = trial(1);
    let (trace2, assignment2, b) = trial(2);
    assert_eq!(trace1, trace2);
    assert_ne!(assignment1, assignment2);
    assert_eq!(a.fees, b.fees);
    assert_ne!(a.awards, b.awards);
    assert_eq!(a.awards.iter().sum::<u64>(), b.awards.iter().sum::<u64>());
}

#[test]
#[ignore = "funded enrollment and privacy measurement"]
fn funded_enrollment_sweep() {
    let mut rows = Vec::new();
    for funding in [Funding::EqualCountPrivate, Funding::EqualValueNative] {
        for seed in 130600..130616 {
            let baseline = simulate(funding, false, true, seed, FeeRule::PerInput);
            for width in [1, 16, 64, 256, 1024] {
                for attendance in [Attendance::All, Attendance::HalfSmall, Attendance::HalfBoth] {
                    let mut registry = Registry::new(width, attendance, 0x89ac_7215 ^ seed);
                    let result = simulate_with_registry(
                        funding,
                        false,
                        true,
                        seed,
                        FeeRule::PerInput,
                        Some(&mut registry),
                    );
                    assert_eq!(baseline.fees, result.fees);
                    assert_eq!(baseline.funded, result.funded);
                    let measurement = registry.metrics();
                    rows.push(
                        json!({"funding":funding,"seed":seed,"width":width,"attendance":attendance,
                        "baseline":baseline,"outcome":result,"registration":measurement}),
                    );
                }
            }
        }
    }
    let path = std::env::var_os("BOTHO_ENROLLMENT_RESULT").expect("research result path");
    std::fs::write(path, serde_json::to_vec_pretty(&rows).unwrap()).unwrap();
}
