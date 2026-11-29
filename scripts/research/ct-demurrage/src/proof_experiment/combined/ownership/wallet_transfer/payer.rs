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
        let price = |outputs| {
            u64::try_from(u128::from(UNIT) * count.max(outputs) as u128 + charge)
                .map_err(|_| "fee overflow")
        };
        let fee = price(1)?;
        if sum == u128::from(amount) + u128::from(fee) {
            return Ok((fee, vec![(recipient, amount, None)]));
        }
        let fee = price(2)?;
        change = u64::try_from(
            sum.checked_sub(u128::from(amount) + u128::from(fee))
                .ok_or("insufficient funds for amount and fee")?,
        )
        .map_err(|_| "change exceeds one output")?;
        if change == 0 {
            return Err("no positive change at the two-output fee".into());
        }
        Ok((
            fee,
            vec![(recipient, amount, None), (change_address, change, None)],
        ))
    })?;
    let fee = prepared.body.fee;
    let wire = sign_payment(&parent, prepared)?;
    checked_body(&parent, &wire)?;
    Ok(WalletPayment { wire, fee, change })
}
