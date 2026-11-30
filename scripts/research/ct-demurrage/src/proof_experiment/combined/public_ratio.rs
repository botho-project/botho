//! Choose an exact circuit from public coefficients before reading any
//! openings.
use super::*;
use std::borrow::Cow;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod archive;

pub(super) const VERSION: u64 = 2;
pub(super) const RELATION: &[u8] = b"botho/inactive/demurrage-split-rate-10-public-ratio-v2";
pub(super) const EXIT_VERSION: u64 = 3;
pub(super) const EXIT_RELATION: &[u8] = b"botho/inactive/demurrage-split-rate-10-exit-ratios-v3";

fn coefficient(rate: u32, factor: u64, blocks: u64) -> u128 {
    u128::from(rate) * u128::from(factor.clamp(1000, 6000) - 1000) * u128::from(blocks)
}

#[derive(Debug, PartialEq)]
struct Ratio {
    a: u128,
    d: u128,
}

impl Ratio {
    fn for_input(s: &PublicStatement) -> Option<Self> {
        if s.year == 0 {
            return Some(Self { a: 0, d: 1 });
        }
        let (holding, exit) = s.schedule.rates();
        let accrued = coefficient(holding, s.input_factor, s.elapsed);
        let input = coefficient(exit, s.input_factor, s.horizon);
        let output = coefficient(exit, s.output_factor, s.horizon);
        // All three terms share the same denominator and monotone floor and cap.
        // A zero output leaves max(accrued, input). Otherwise the accrued term
        // wins if the exit difference is zero or accrued dominates input.
        let a = if output == 0 {
            accrued.max(input)
        } else if input <= output || accrued >= input {
            accrued
        } else {
            return None;
        };
        let d = u128::from(K) * u128::from(s.year);
        if a > d {
            return None; // A private u64 amount may saturate the selected term.
        }
        Some(Self::reduced(a, d))
    }
    fn reduced(a: u128, d: u128) -> Self {
        let (mut gcd, mut rem) = (d, a);
        while rem != 0 {
            (gcd, rem) = (rem, gcd % rem);
        }
        Self {
            a: a / gcd,
            d: d / gcd,
        }
    }

    fn layout(&self) -> CircuitLayout {
        let mut c = CircuitLayout::default();
        c.amount = c.wire("value", 64);
        let max_charge = self.quotient(M);
        c.charge = c.wire("settled", max_charge.bits() as usize);
        let q = Expr::wire(c.charge);
        self.constrain_division(&mut c, q);
        c
    }
    fn quotient(&self, amount: u64) -> BigUint {
        n(amount) * BigUint::from(self.a) / BigUint::from(self.d)
    }
    fn constrain_division(&self, c: &mut CircuitLayout, q: Expr) {
        let last = BigUint::from(self.d - 1);
        let width = last.bits() as usize;
        let r = c.wire("remainder", width);
        let bar = c.wire("remainder_complement", width);
        c.eq(
            "division",
            Expr::wire(c.amount).scale(BigUint::from(self.a)),
            q.scale(BigUint::from(self.d)).add(Expr::wire(r)),
        );
        c.eq(
            "remainder bound",
            Expr::wire(r).add(Expr::wire(bar)),
            Expr::constant(1).scale(last),
        );
    }
    fn remainders(&self, amount: u64) -> [BigUint; 2] {
        let r = n(amount) * BigUint::from(self.a) % BigUint::from(self.d);
        let bar = BigUint::from(self.d - 1) - &r;
        [r, bar]
    }
}

enum Form {
    Single(Ratio),
    Difference { input: Ratio, output: Ratio },
    General,
}

impl Form {
    fn select(version: u64, s: &PublicStatement) -> Self {
        if !matches!(version, VERSION | EXIT_VERSION) {
            return Self::General;
        }
        if let Some(r) = Ratio::for_input(s) {
            return Self::Single(r);
        }
        let (holding, exit) = s.schedule.rates();
        let input = coefficient(exit, s.input_factor, s.horizon);
        let output = coefficient(exit, s.output_factor, s.horizon);
        let d = u128::from(K) * u128::from(s.year);
        if version == EXIT_VERSION
            && coefficient(holding, s.input_factor, s.elapsed) == 0
            && output < input
            && input <= d
        {
            // Neither floor saturates, and floor(input) >= floor(output).
            return Self::Difference {
                input: Ratio::reduced(input, d),
                output: Ratio::reduced(output, d),
            };
        }
        Self::General
    }
}

pub(super) struct InputPlan {
    pub(super) layout: CircuitLayout,
    form: Form,
}

impl InputPlan {
    pub(super) fn new(version: u64, input: &PublicStatement) -> Self {
        let form = Form::select(version, input);
        let layout = match &form {
            Form::Single(r) => r.layout(),
            Form::General => CircuitLayout::new(input),
            Form::Difference { input, output } => {
                let mut c = CircuitLayout::default();
                c.amount = c.wire("value", 64);
                c.charge = c.wire("settled", input.quotient(M).bits() as usize);
                let out = c.wire("output_capital", output.quotient(M).bits() as usize);
                let total = Expr::wire(out).add(Expr::wire(c.charge));
                input.constrain_division(&mut c, total);
                output.constrain_division(&mut c, Expr::wire(out));
                c
            }
        };
        Self { layout, form }
    }

    pub(super) fn values<'w>(&self, w: &'w Witness) -> Cow<'w, [BigUint]> {
        let mut values = vec![n(w.amount), n(w.charge)];
        match &self.form {
            Form::Single(r) => values.extend(r.remainders(w.amount)),
            Form::Difference { input, output } => {
                values.push(output.quotient(w.amount));
                values.extend(input.remainders(w.amount));
                values.extend(output.remainders(w.amount));
            }
            Form::General => return Cow::Borrowed(&w.values),
        };
        Cow::Owned(values)
    }
}

#[test]
fn public_coefficients_match_the_integer_charge_at_floor_and_range_boundaries() {
    use bth_cluster_tax::{
        capitalized_reset_charge, demurrage_charge, BLOCKS_PER_YEAR_5S as Y,
        SETTLEMENT_HORIZON_BLOCKS as H,
    };
    let epoch = bth_cluster_tax::monetary::mainnet_policy_mirror().halving_interval;
    let (mut input, _) = fixture(
        100,
        1500,
        1000,
        120,
        ChargeSchedule::Protocol10 { height: 1000 },
        Y,
        H,
    );
    let mut direct = 0;
    let mut general = 0;
    for height in [1, epoch - 1, epoch, epoch + 1] {
        input.schedule = ChargeSchedule::Protocol10 { height };
        let (holding, exit) = input.schedule.rates();
        for (fi, fo) in [
            (0, M),
            (1000, 0),
            (1500, 1000),
            (6000, 1500),
            (2000, 2000),
            (M, 6000),
        ] {
            input.input_factor = fi;
            input.output_factor = fo;
            for elapsed in [0, 1, 120, Y, H, M] {
                input.elapsed = elapsed;
                let plan = InputPlan::new(VERSION, &input);
                audit_input(&plan.layout).unwrap();
                match plan.form {
                    Form::Single(ratio) => {
                        direct += 1;
                        for v in [0, 1, 99, 100, 101, 9_999, 10_000, M - 1, M] {
                            let q = demurrage_charge(v, fi, elapsed, holding, Y)
                                .max(capitalized_reset_charge(v, fi, fo, H, exit, Y));
                            assert_eq!(
                                n(v) * BigUint::from(ratio.a) / BigUint::from(ratio.d),
                                n(q)
                            );
                        }
                    }
                    Form::General => {
                        general += 1;
                        assert_eq!(plan.layout.equations, CircuitLayout::new(&input).equations);
                    }
                    Form::Difference { .. } => {
                        panic!("v2 uses the general relation for differences")
                    }
                }
            }
        }
    }
    assert!(direct > 0 && general > 0);
    input.year = 0;
    assert_eq!(Ratio::for_input(&input), Some(Ratio { a: 0, d: 1 }));
    // A wide public denominator exercises the BigUint witness path.
    input.year = M;
    input.input_factor = 1001;
    input.output_factor = 1000;
    input.elapsed = 1;
    input.horizon = 1;
    let ratio = Ratio::for_input(&input).unwrap();
    assert!(ratio.d > u128::from(M));
    audit_input(&ratio.layout()).unwrap();
}

#[test]
fn exit_ratio_requires_public_zero_holding_and_unsaturated_ordered_capitals() {
    use bth_cluster_tax::{BLOCKS_PER_YEAR_5S as Y, SETTLEMENT_HORIZON_BLOCKS as H};
    for amount in [0, 1, 52, 999, 1000, M - 1, M] {
        let (mut s, w) = fixture(
            amount,
            1992,
            1942,
            1,
            ChargeSchedule::Protocol10 { height: 221 },
            Y,
            H,
        );
        let plan = InputPlan::new(EXIT_VERSION, &s);
        assert!(matches!(plan.form, Form::Difference { .. }));
        assert_eq!(
            n(w.charge),
            n(amount) * n(992) / n(50000) - n(amount) * n(942) / n(50000)
        );
        if amount == 52 {
            assert_eq!(w.charge, 1);
            assert_eq!(amount * (992 - 942) / 50000, 0);
        }
        let assignments: Vec<_> = plan
            .layout
            .wires
            .iter()
            .zip(plan.values(&w).iter())
            .map(|((name, bits), value)| Wire {
                name: name.clone(),
                bits: *bits,
                value: value.clone(),
            })
            .collect();
        for eq in &plan.layout.equations {
            assert_eq!(
                eq.left.eval(&assignments, false),
                eq.right.eval(&assignments, false)
            );
        }
        audit_input(&plan.layout).unwrap();
        s.horizon = M;
        assert!(matches!(Form::select(EXIT_VERSION, &s), Form::General));
        s.horizon = H;
        s.schedule = ChargeSchedule::Protocol10 {
            height: bth_cluster_tax::monetary::mainnet_policy_mirror().halving_interval,
        };
        assert!(matches!(Form::select(EXIT_VERSION, &s), Form::General));
    }
}

#[test]
fn combined_ratio_and_general_inputs_share_exact_height_and_fee() {
    use bth_cluster_tax::{BLOCKS_PER_YEAR_5S as Y, SETTLEMENT_HORIZON_BLOCKS as H};
    let height = bth_cluster_tax::monetary::mainnet_policy_mirror().halving_interval;
    let schedule = ChargeSchedule::Protocol10 { height };
    let v = 1_000_000_000u64;
    let (mut statement, mut witness) =
        fixture_combined(&[v, v], 2, 2, 5, (1500, 1000, 1, schedule, Y, H)).unwrap();
    // This second input has exactly the same exit charge for this value, but
    // nonzero output capital requires the full difference of floors.
    let (mut second, mut opening) = fixture(v, 2000, 1500, 1, schedule, Y, H);
    opening.amount_blind = witness.inputs[1].amount_blind;
    opening.charge_blind = witness.inputs[1].charge_blind;
    second.amount_commitment = statement.inputs[1].amount_commitment;
    assert_eq!(opening.charge, witness.inputs[1].charge);
    second.charge_commitment = statement.inputs[1].charge_commitment;
    statement.inputs[1] = second;
    witness.inputs[1] = opening;
    assert_eq!(
        Ratio::for_input(&statement.inputs[0]),
        Some(Ratio { a: 1, d: 100 })
    );
    assert_eq!(Ratio::for_input(&statement.inputs[1]), None);
    let bp = BulletproofGens::new(4096, 1);
    let original = statement.clone();
    statement.version = VERSION;
    let (proof, pm) = prove_control(&statement, &witness, &bp, Controls::COMPLETE).unwrap();
    let vm = verify_control(&statement, &proof, &bp, Controls::COMPLETE).unwrap();
    assert_eq!(vm.multipliers, 136 + INPUT_MULTIPLIERS + 128 + 136);
    assert_eq!(vm.constraints, pm.constraints);
    assert!(verify_control(&original, &proof, &bp, Controls::COMPLETE).is_err());
    let (baseline, _) = prove_control(&original, &witness, &bp, Controls::COMPLETE).unwrap();
    assert!(verify_control(&statement, &baseline, &bp, Controls::COMPLETE).is_err());
}
