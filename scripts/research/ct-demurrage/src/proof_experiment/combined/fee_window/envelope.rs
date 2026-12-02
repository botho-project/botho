//! Sufficient private bucket-membership proof using public coefficient bounds.
use super::*;

pub(super) struct Bounds {
    minimum: Vec<u128>,
    maximum: Vec<u128>,
    lower: Option<u128>,
    upper: u128,
    gap_bits: usize,
}

impl Bounds {
    pub(super) fn new(rows: &[Statement]) -> Result<Self, String> {
        let first = &rows[0];
        let (lo, hi) = first.endpoints()?;
        let d = u128::from(K) * u128::from(BLOCKS_PER_YEAR_5S);
        let mut minimum = vec![u128::MAX; first.inputs.len()];
        let mut maximum = vec![0; first.inputs.len()];
        for row in rows {
            for (i, s) in row.inputs.iter().enumerate() {
                let (holding, exit) = s.schedule.rates();
                let capital =
                    |f: u64| u128::from(exit) * u128::from(f - 1000) * u128::from(s.horizon);
                let a = capital(s.input_factor);
                let b = capital(s.output_factor);
                let h =
                    u128::from(holding) * u128::from(s.input_factor - 1000) * u128::from(s.elapsed);
                if a > d || b > d || h > d {
                    return Err("coefficient may saturate".into());
                }
                // floor(v*C/d) <= actual charge <= ceil(v*C/d).
                let c = h.max(a.saturating_sub(b));
                minimum[i] = minimum[i].min(c);
                maximum[i] = maximum[i].max(c);
            }
        }
        let positive = maximum.iter().filter(|c| **c != 0).count();
        let slack = positive.saturating_sub(1) as u128;
        let lower = if lo == 0 {
            None
        } else {
            Some((lo + slack) * d)
        };
        let upper = hi
            .checked_sub(slack)
            .ok_or("too little upper margin for this bound")?
            * d;
        // N, lower, upper and honest gaps are bounded by 16*(2^64-1)*D.
        // Include the slack in the public lower bound, even for empty intervals.
        let max_numerator = u128::from(M) * MAX_COUNT as u128 * d;
        let gap_bits = (u128::BITS - max_numerator.leading_zeros()) as usize;
        for public in [lower.unwrap_or(0), upper, max_numerator] {
            if BigUint::from(public) + max(gap_bits) >= order() {
                return Err("field wrap in weighted sum".into());
            }
        }
        Ok(Self {
            minimum,
            maximum,
            lower,
            upper,
            gap_bits,
        })
    }

    fn dot(coefficients: &[u128], opens: &[Witness]) -> u128 {
        coefficients
            .iter()
            .zip(opens)
            .map(|(c, w)| c * u128::from(w.amount))
            .sum()
    }

    fn gaps(&self, w: &CombinedWitness) -> Option<(u128, u128)> {
        let low = Self::dot(&self.minimum, &w.inputs).checked_sub(self.lower.unwrap_or(0))?;
        let high = self
            .upper
            .checked_sub(Self::dot(&self.maximum, &w.inputs))?;
        Some((low, high))
    }

    pub(super) fn admits(&self, w: &CombinedWitness) -> bool {
        self.gaps(w).is_some()
    }

    pub(super) fn constrain<CS: ConstraintSystem>(
        &self,
        cs: &mut CS,
        s: &Statement,
        amounts: &[LinearCombination],
        outputs: &[LinearCombination],
        w: Option<&CombinedWitness>,
    ) -> Result<(), String> {
        let gaps = w
            .map(|v| self.gaps(v).ok_or("sum outside conservative bucket bound"))
            .transpose()?;
        for (i, v) in amounts.iter().enumerate() {
            let amount = w.map(|w| n(w.inputs[i].amount));
            let bits = range(cs, 64, amount.as_ref());
            cs.constrain(bits - v.clone());
        }
        for (i, v) in outputs.iter().enumerate() {
            let bits = range(cs, 64, w.map(|w| &w.outputs[i].bits_value));
            cs.constrain(bits - v.clone());
        }
        let weighted = |coeffs: &[u128]| {
            amounts
                .iter()
                .zip(coeffs)
                .fold(LinearCombination::default(), |a, (v, c)| {
                    a + v.clone() * scalar(&BigUint::from(*c))
                })
        };
        if let Some(lo) = self.lower {
            let witness = gaps.map(|(low, _)| BigUint::from(low));
            let gap = range(cs, self.gap_bits, witness.as_ref());
            cs.constrain(weighted(&self.minimum) - scalar(&BigUint::from(lo)) - gap);
        }
        let witness = gaps.map(|(_, high)| BigUint::from(high));
        let gap = range(cs, self.gap_bits, witness.as_ref());
        cs.constrain(
            LinearCombination::from(scalar(&BigUint::from(self.upper)))
                - weighted(&self.maximum)
                - gap,
        );
        cs.constrain(sum(amounts) - sum(outputs) - Scalar::from(s.fee));
        Ok(())
    }
}
