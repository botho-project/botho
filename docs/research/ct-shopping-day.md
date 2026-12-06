# Paying for a shopping day with two confidential receipts

At a 10% fee ceiling, cheaper confidential payments covered fewer purchases
once a shopper had to use the same two receipts throughout the day. In the
2025 diary sample, reducing the size charge from 0.25 to 0.025 BTH per unit
raised single-receipt coverage from **11.4% to 60.8%** in the lower-balance
group and **14.4% to 56.8%** in the higher group. At the lower charge, the
smaller group paid **1.62 times** the larger group’s fees per unit of modeled
balance per day. None of the tested assignments of the larger receipt brought
that ratio down to one.

These figures describe a liquidity stress case. Each shopper starts the day
with two spendable receipts. A payment consumes its inputs and the shopper
can use the change on a later day. The private ledger trials establish that
wallets can spend change. The diary supplies no Botho confirmation delays or
eligible decoy counts from which to estimate when a particular shopper could
do so.

## Purchases covered in 2025

Each column gives the lower and higher groups’ percentages. Both groups have
an equal chance of holding the larger older receipt. The fresh column gives
each purchase its original portfolio. The day column follows the reported
within-day transaction order, pays any qualifying purchase and prefers the
cheapest eligible single receipt. The last column gives the maximum number
of purchases the same two receipts could fund if the wallet knew every
invoice in advance and could choose which ones to pay.

| Size unit, BTH | Payment options | Fresh receipts per purchase | Same receipts for the day | Maximum with advance knowledge |
|---:|---|---:|---:|---:|
| 0.25 | Single | 11.8% / 15.7% | 11.4% / 14.4% | 11.4% / 14.8% |
| 0.25 | Single or hidden-weight mixed | 13.9% / 18.0% | 13.2% / 16.1% | 13.2% / 16.5% |
| 0.125 | Single | 32.4% / 32.8% | 28.5% / 29.0% | 29.3% / 29.6% |
| 0.025 | Single | 78.6% / 76.8% | 60.8% / 56.8% | 62.0% / 58.7% |
| 0.025 | Single or hidden-weight mixed | 86.0% / 84.6% | 63.5% / 58.4% | 64.8% / 60.6% |
| 0.025 | Single or highest-factor mixed | 78.7% / 76.8% | 61.0% / 56.8% | 62.1% / 58.7% |

The lower unit makes more first purchases affordable. Once the payer spends
an input, the wallet has fewer choices for the next invoice. At the 0.025
BTH unit, perfect knowledge adds only 1.2 and 1.9 percentage points of
single-receipt coverage. Giving both groups the hidden-weight mixed option
adds 2.7 and 1.6 points to the ordinary wallet. A mixed payment uses both
receipts, so it can also leave the next purchase unfunded.

The earlier years show a similar drop. At 0.025 BTH with single receipts,
carrying the portfolio through the day covered **58.1% / 52.8%** in 2023 and
**55.8% / 56.4%** in 2024. The fresh-inventory comparisons were
**75.0% / 79.2%** and **76.5% / 75.4%**, respectively.

![Purchase coverage with fresh and carried receipts, and the daily fee burden as receipt ownership changes.](generated/ct-shopping-day.png)

## Who pays, and what the public fee reveals

The burden is the total fee on covered purchases divided by the group’s
modeled opening balance and buyer-days. Days with no purchases count toward
the denominator. Purchases that fail the fee ceiling pay zero, so a fall in
fees may reflect loss of access.

The assignment varies the probability that a higher-balance shopper gets
the larger older receipt from zero to one. The lower group gets it with the
complementary probability. The difference in group fee rates is linear in
that probability because it weights two complete shopping-day outcomes.
Evaluating the endpoints and any crossing checks every assignment.

| Size unit, BTH | Payment options | Lower / higher burden at independent assignment | Assignments giving lower group an equal or lower rate | Respondent resamples admitting such an assignment |
|---:|---|---:|---|---:|
| 0.25 | Single | 1.23× (0.83–1.77) | Higher group gets larger receipt ≥96.87% | 545 / 999 |
| 0.25 | Single or hidden-weight mixed | 1.27× (0.87–1.80) | None | 144 / 999 |
| 0.025 | Single | 1.62× (1.34–1.97) | None | 10 / 999 |
| 0.025 | Single or hidden-weight mixed | 1.65× (1.37–1.99) | None | 3 / 999 |
| 0.025 | Single or highest-factor mixed | 1.68× (1.39–2.04) | None | 2 / 999 |

At 0.025 BTH and single-receipt funding, the smaller group’s fee rate stayed
between **1.27 and 2.06 times** the larger group’s rate over all assignments.
Allowing each purchase to start with fresh receipts had previously yielded a
crossing at 18.31%. A choice about when receipts become available therefore
changes whether this simulation admits parity. The intervals in parentheses
are the middle 95% of 999 resamples of whole respondents, retaining their
days, weights and payment sequences. They describe sampling variability in
this subset and exclude uncertainty about adoption, supply and delays.

For the 0.25 BTH single-receipt case, the modeled fee rates meet if the
higher group gets the larger older receipt 96.87% of the time. At that
assignment an observer guessing the balance group of a covered payment is
correct **70.1%** of the time from the mix of covered purchases alone and
**91.1%** using the public fee and origin tags as well. At an independent
assignment and the 0.025 BTH unit, both guesses round to **54.6%**, even
though the lower group pays 1.62 times the fee per balance. These estimates
give the observer knowledge of the two modeled groups and their funding
distribution. They apply to one covered payment. Household net worth,
linkage between purchases and other information a merchant might have are
outside this measurement.

## Sample and reproduction

The inputs are 4,405 recorded retail purchases across October 2023–2025.
The 2025 subset contains 1,324 purchases by the study cohort of 826 people
over 1,224 retained days. Of those days, 546 had no in-scope purchase and
378 had at least two. The Federal Reserve diary constructs its within-day
transaction counter from the reported times. The study keeps the earlier
date reconciliation, checking-balance ranges, purchase-size conversion
and day weights. Each group starts with 100 or 200 modeled BTH. Its
spendable inventory in this exercise is one 50 BTH receipt and one older
receipt worth 1 or 48.293841569792 BTH. The rest of the modeled balance
does not fund these checkouts. The simulation resets between days and
holds other payment methods, shopping behavior and merchant receipts
outside the model. [Federal Reserve diary codebook, p. 379](https://www.atlantafed.org/-/media/Project/Atlanta/FRBA/Documents/research-and-data/surveys/consumer-payments/survey-diary-consumer-payment-choice/2025/dcpc-2025-data-codebook.pdf) · [Source hashes and earlier checkout calibration](ct-checkout-sizes.md)

The aggregate contains 27 year, fee and payment-option combinations,
each with three assignment points and a parity calculation. Both mixed
rules are hypothetical. The same source ZIP files reproduce both studies.
The controls independently enumerate the best possible assignments for
216 three-invoice days. [Aggregate results](generated/ct-shopping-day.json) · [Daily payment simulation](../../scripts/research/ct-economics/shopping_day.py)

```sh
python3 scripts/research/ct-economics/payment_surveys.py fetch /tmp/botho-surveys
python3 scripts/research/ct-economics/test_shopping_day.py
python3 scripts/research/ct-economics/shopping_day.py /tmp/botho-surveys --check
```
