# What a mixed-input confidential payment would owe

Issue #2052 asks how to combine inputs after their amounts become commitments.
Protocol 10 takes the maximum **wealth** among the amount-matched members of
each input ring. It averages those wealths by input value, rounds down, then
applies the curve once. Averaging the resulting **factors** gives a different
answer because the curve is nonlinear. Even secret, exact input weights cannot
by themselves preserve the protocol 10 charge when the quantity being averaged
changes. [Protocol 10 kernel](../../cluster-tax/src/ring_floor.rs) ·
[ADR 0015](../decisions/0015-ct-era-ring-floor.md) ·
[Open decision #2052](https://github.com/botho-project/botho/issues/2052)

## Reproduce the comparison

Run the following command from the repository root. The test also reverses the
inputs and checks every result again.

```sh
cargo test --locked -p botho --test ct_economics_simulation mixed_input::mixed_input_charges -- --nocapture
```

Each ring contains twenty members of the same class, so selecting all members
or selecting just amount matches gives the same maximum. The domestic class
has 10 million BTH of effective wealth in the protocol 10 example. The CT
example assigns that same numerical total to gross issuance in one domestic
epoch and gives its members the full epoch tag. Its EpochOrigin factor is 5745.
Background members have no tags and a factor of 1000. The quantities happen to
coincide in this fixture. A live pool's cumulative issuance and the effective
wealth of a protocol 10 cluster need separate authenticated state.

All inputs have the same age of five five-second block years. The output is
background and carries 90% of the total input value. Both charge rates are
200 basis points. Each column uses the production holding and reset kernel
with the same output sum, age, rates and background output factor. This
isolates the effect of aggregation on the minimum charge. A complete fee
quote also includes the size fee. The September CT1 proposal additionally
changes the charge base and rounds its public fee. Those changes are outside
this comparison. [Production charge calculation](../../cluster-tax/src/demurrage.rs) ·
[September CT1 contract](../design/ct-transaction-contract.md)

Charges are in integer picocredits. One BTH is 1,000,000,000,000 picocredits.

| Domestic / background BTH | Protocol 10 | Hidden exact weights | Public bucket weights | Exact class split | Equal weights | Pooled maximum |
|---|---:|---:|---:|---:|---:|---:|
| 10 / 0 | 854100000000 | 854100000000 | 854100000000 | 854100000000 | 854100000000 | 854100000000 |
| 5 / 5 | 831420000000 | 426960000000 | 426960000000 | 426960000000 | 426960000000 | 854100000000 |
| 1 / 9 | 736740000000 | 85320000000 | 50220000000 | 85320000000 | 426960000000 | 854100000000 |
| 9 / 1 | 851040000000 | 768600000000 | 803700000000 | 768600000000 | 426960000000 | 854100000000 |
| 5 / 7 | 990144000000 | 427032000000 | 512352000000 | 427032000000 | 512352000000 | 1024920000000 |

The equal-weight rule raises the charge compared with exact factor weights
when the domestic input is 1 BTH and lowers it when the domestic input is
9 BTH. The bucket rule also errs in both directions. In the 5 / 7 case the
two amounts share a binary bucket and receive equal weights despite their
different values.

## What each alternative discloses or requires

A validator would read each ring member from the accepted parent ledger,
resolve its canonical tag weights and authenticated epoch issuance before the
spend, apply the epoch floor and curve, then take the largest member factor
in that ring. The wallet would use the same parent and the openings of its
input commitments. The EpochOrigin decision fixes a 17,280-block epoch and a
1500 minimum origin-base factor. Circulation, maximum-ring pricing and the
fee bucket still have policy dependencies in #1306. [EpochOrigin decision](https://github.com/botho-project/botho/issues/902#issuecomment-4986600535) ·
[Economics acceptance criteria](https://github.com/botho-project/botho/issues/1306)

- **Hidden exact weights.** The fixture uses the integer floor of the sum of
  input value times ring factor divided by total input value. A proof would
  have to bind each nonnegative input value to the commitment used for that
  input, prove a positive denominator and bound the quotient and remainder.
  Publishing the exact aggregate factor can itself reveal the class mixture.
  Keeping it private requires also binding it to the verified charge. The
  public fee and ring factors can still constrain the amounts. This example
  measures neither the size nor the runtime of that proof.
- **Public bucket weights.** The example publishes the index of the binary
  interval containing each input amount in picocredits and uses its lower
  endpoint as the weight. A verifier needs a range proof against each input
  commitment. An observer learns a factor-of-two interval for each input.
  Other bucket endpoints or representatives would produce different charges.
- **Declared class split.** This example publishes exact relative totals for
  each class, reduced to lowest terms. The verifier would bind each class
  total to the committed inputs in that class and prove the stated proportions.
  The result matches hidden exact weights. With one input in each of two
  classes the observer learns the exact ratio of the input values. Knowing
  either amount then determines the other. With multiple inputs in a class,
  the split alone reveals only their combined share.
- **Equal weights and pooled maximum.** Both can be computed from public ring
  factors alone. Neither publishes an additional amount bucket or class ratio.
  Their charge discrepancies are visible in the table.

The maintainer decision is whether the successor should preserve the old
curve-over-wealth economics, or target an EpochOrigin factor blend with a
specified amount disclosure and proof cost. The factor-weighted model here
does not settle that choice. Protocol 9 introduced the single-floor integer
charge, and protocol 10 changed how the ring supplies its factor. The older
staged arithmetic in the September candidate would need a separate decision
before being used in an activated format. [Protocol 9 exact-charge work](https://github.com/botho-project/botho/pull/1955) ·
[Combined-proof work](https://github.com/botho-project/botho/issues/1307)

The December household study uses these six aggregation rules with a common
candidate fee format to measure affordability, fee disclosure and the effect
of funds circulating between owners. [Household incidence and privacy simulations](ct-privacy-progressivity.md)

A 50 BTH invoice now has two certified ordinary payment receipts and a matched comparison of the proposed mixed fees. The result depends on how much origin the recipient and change carry forward. [Invoice access and output-tag disclosure](ct-mixed-invoice-access.md)
