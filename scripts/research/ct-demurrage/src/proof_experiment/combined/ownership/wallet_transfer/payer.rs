//! Construct a fixed-amount confidential payment for explicitly selected public
//! rings.
use super::*;

/// Private information for exactly one owned input, with the complete public
/// ring.
pub struct WalletInput {
    pub outpoint: ([u8; 32], u32),
    pub opening: Opening,
    pub spend_key: RistrettoPrivate,
    pub ring: Vec<([u8; 32], u32)>,
}

pub struct WalletPayment {
    pub wire: Vec<u8>,
    pub fee: u64,
    pub change: u64,
}

/// A parent-bound payment with fixed recipient and change outputs. Proving it
/// consumes the same body whose fee and change the wallet displays.
pub struct PreparedWalletPayment {
    parent: Parent<settled::SettledOutput>,
    prepared: Prepared,
    change: u64,
}

impl PreparedWalletPayment {
    pub fn fee(&self) -> u64 {
        self.prepared.body.fee
    }

    pub fn change(&self) -> u64 {
        self.change
    }

    /// The digest covers the outpoints, creation heights and outputs in every
    /// reviewed ring.
    pub fn funding_commitment(&self) -> Option<[u8; 32]> {
        self.parent.terms.funding_root
    }

    pub fn same_funding_records(&self, other: &Self) -> bool {
        self.parent.terms.funding_root.is_some()
            && self.parent.terms.funding_root == other.parent.terms.funding_root
    }

    /// Evaluate the reviewed inputs and outputs at another parent price. This
    /// creates no signing witness. The actual signer still prepares a fresh
    /// body from the accepted funding context before spending.
    pub fn quote_at_parent(&self, height: u64, issued: u128) -> Result<Option<(u64, u64)>, String> {
        let terms = self.parent.terms;
        let anchor = LedgerAnchor {
            network: terms.network,
            genesis: terms.genesis,
            height,
            tip: self.parent.id,
            epoch: terms.created / ORIGIN_EPOCH_BLOCKS,
            gross_issuance: issued,
        };
        let witness = &self.prepared.secret.arithmetic;
        let mut sum = 0u128;
        let mut charges = 0u128;
        for (input, owned) in self.prepared.body.inputs.iter().zip(&witness.inputs) {
            let (weight, oldest) =
                ring_weight_and_oldest(&self.parent, &self.parent.resolve(&input.refs)?)?;
            charges += u128::from(wallet_input_charge(anchor, owned.amount, weight, oldest)?);
            sum += u128::from(owned.amount);
        }
        Ok(wallet_quote(
            sum,
            witness.outputs[0].value,
            witness.inputs.len(),
            charges,
        ))
    }

    pub fn sign(self) -> Result<WalletPayment, String> {
        let fee = self.fee();
        let wire = sign_payment(&self.parent, self.prepared)?;
        checked_body(&self.parent, &wire)?;
        Ok(WalletPayment {
            wire,
            fee,
            change: self.change,
        })
    }
}

/// Price an input before the wallet has fetched its final public ring.
pub fn wallet_input_charge(
    anchor: LedgerAnchor,
    amount: u64,
    max_weight: u32,
    oldest: u64,
) -> Result<u64, String> {
    let height = anchor
        .height
        .checked_add(1)
        .ok_or("inclusion height overflow")?;
    let age = height.checked_sub(oldest).ok_or("future ring member")?;
    if age <= 10 || ![950_000, 1_000_000].contains(&max_weight) || anchor.gross_issuance == 0 {
        return Err("invalid wallet ring terms".into());
    }
    let terms = Terms {
        network: anchor.network,
        genesis: anchor.genesis,
        created: anchor
            .epoch
            .checked_mul(ORIGIN_EPOCH_BLOCKS)
            .ok_or("epoch overflow")?,
        issued: anchor.gross_issuance,
        funding_root: None,
    };
    let candidate = Candidate::construct(
        amount,
        terms.factor(max_weight),
        terms.factor(950_000),
        age,
        ChargeSchedule::Protocol10 { height },
        YEAR,
        HORIZON,
    );
    Ok(candidate.result("settled"))
}

/// The same one- or two-output fee and exact change used by the prover.
pub fn wallet_quote(
    sum: u128,
    amount: u64,
    inputs: usize,
    total_charge: u128,
) -> Option<(u64, u64)> {
    if total_charge > inputs.min(MAX_COUNT) as u128 * u128::from(u64::MAX) {
        return None;
    }
    allocation(sum, amount, inputs, bucket(total_charge, BITS))
}
fn allocation(sum: u128, amount: u64, inputs: usize, rounded: u128) -> Option<(u64, u64)> {
    if amount == 0 || !(1..=MAX_COUNT).contains(&inputs) {
        return None;
    }
    let price = |outputs| {
        u64::try_from((u128::from(UNIT) * inputs.max(outputs) as u128).checked_add(rounded)?).ok()
    };
    let fee = price(1)?;
    if sum == u128::from(amount) + u128::from(fee) {
        return Some((fee, 0));
    }
    let fee = price(2)?;
    let change = u64::try_from(sum.checked_sub(u128::from(amount) + u128::from(fee))?).ok()?;
    (change > 0).then_some((fee, change))
}

/// Make a fresh parent-bound payment. The caller keeps the wire locally until
/// the user approves the recipient, amount and exact fee at this parent.
pub fn sign_wallet_payment(
    anchor: LedgerAnchor,
    records: &[settled::SettledRecord],
    inputs: Vec<WalletInput>,
    recipient: &PublicAddress,
    amount: u64,
    change_address: &PublicAddress,
) -> Result<WalletPayment, String> {
    prepare_wallet_payment(anchor, records, inputs, recipient, amount, change_address)?.sign()
}

/// Recover and price the selected rings and seal the outputs before review.
pub fn prepare_wallet_payment(
    anchor: LedgerAnchor,
    records: &[settled::SettledRecord],
    inputs: Vec<WalletInput>,
    recipient: &PublicAddress,
    amount: u64,
    change_address: &PublicAddress,
) -> Result<PreparedWalletPayment, String> {
    let count = inputs.len();
    if amount == 0 || !(1..=MAX_COUNT).contains(&count) {
        return Err("invalid payment amount or input count".into());
    }
    let parent = settled::from_records(anchor, records)?;
    let real: BTreeSet<_> = inputs.iter().map(|i| i.outpoint).collect();
    if real.len() != count {
        return Err("repeated funding input".into());
    }
    let mut coins = Vec::with_capacity(count);
    let mut rings = Vec::with_capacity(count);
    let mut referenced = BTreeSet::new();
    for mut input in inputs {
        input.ring.sort_unstable();
        if input.ring.len() != RING_SIZE
            || input.ring.windows(2).any(|r| r[0] == r[1])
            || input.ring.binary_search(&input.outpoint).is_err()
            || input
                .ring
                .iter()
                .any(|r| *r != input.outpoint && real.contains(r))
        {
            return Err("invalid input ring membership".into());
        }
        let member = parent
            .coins
            .get(&input.outpoint)
            .ok_or("unknown wallet input")?
            .output
            .ring_member();
        let blind = Option::<Scalar>::from(Scalar::from_canonical_bytes(input.opening.blinding))
            .ok_or("invalid wallet opening")?;
        if member.target_key.as_bytes() != &RistrettoPublic::from(&input.spend_key).to_bytes()
            || member.commitment.as_ref() != &project_commit(input.opening.amount, blind, 0)
        {
            return Err("wallet opening or spend key differs from accepted output".into());
        }
        referenced.extend(input.ring.iter().copied());
        rings.push(input.ring);
        coins.push(Coin {
            id: input.outpoint,
            opening: input.opening,
            key: input.spend_key,
        });
    }
    if referenced.iter().ne(parent.coins.keys()) {
        return Err("funding context differs from wallet rings".into());
    }
    let mut change = 0;
    let prepared = prepare_rings(&parent, coins, rings, |sum, charge| {
        let (fee, remainder) = allocation(sum, amount, count, charge)
            .ok_or("insufficient funds or unrepresentable change for amount and fee")?;
        change = remainder;
        if change == 0 {
            return Ok((fee, vec![(recipient, amount, None)]));
        }
        Ok((
            fee,
            vec![(recipient, amount, None), (change_address, change, None)],
        ))
    })?;
    Ok(PreparedWalletPayment {
        parent,
        prepared,
        change,
    })
}
