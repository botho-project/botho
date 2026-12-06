# Who pays after a confidential purchase?

A lower checkout fee can leave a merchant with less to spend. In a simulated 45 BTH sale, assigning older origin tags to the sale and change cost the buyer 0.50 BTH at checkout. Converting the merchant's receipt into background funds later cost another 4.648047 BTH. Issuing background funds at checkout cost the buyer 2.699023 BTH and left the merchant a 0.25 BTH forwarding fee. The supplier receives a different amount in these two cases. The fixed-bill comparison below holds the supplier's proceeds constant.

The experiment starts with two notes, one from each of two issuance epochs. A note's origin describes where the coins came from. It does not measure the current owner's wealth. Prices depend on origin weights, what the supplier accepts, how the wallet selects other members of the signing ring, and when the merchant spends. These distinctions matter when assessing whether a progressive fee falls on a wealthy buyer, a small business or its customers. [Opening inventory and checkout prices](ct-mixed-invoice-access.md)

For a fixed 45 BTH supplier payment, proportional tags charged the smaller test portfolio 5.98% of its balance and the larger one 4.22%. Issuing background at checkout reversed those rates to 5.78% and 7.47%. In a separate amount-privacy check, public proportional tags distinguished all four possible older input amounts even when the checkout fee was identical.

## The sale, the merchant's receipt and the buyer's change

The buyer starts with a 1 BTH older payment and a 50 BTH newer mining reward. The hypothetical checkout combines them, weights input factors by their hidden amounts and charges the input total. The merchant receives 45 BTH. At the later height both wallets send their entire respective output, less its fee, to separate destinations requiring background funds. Each onward transfer uses one input, one output and a ring of members with the same origin tags as the note. The table reports gross fees in BTH before any lottery redistribution. The total uses the unrounded integer fees.

![Stacked fees at checkout, when the merchant forwards the sale, and when the buyer forwards the change](generated/ct-merchant-respend.png)

| Output tags | Buyer at checkout | Merchant on sale | Buyer on change | Total fees | Net to merchant's supplier |
|---|---:|---:|---:|---:|---:|
| equal_tags | 0.500000 | 3.548535 | 0.662317 | 4.710852 | 41.451465 |
| proportional | 0.603079 | 2.449023 | 0.456158 | 3.508261 | 42.550977 |
| older_only | 0.500000 | 4.648047 | 0.799756 | 5.947802 | 40.351953 |
| newer_only | 0.637439 | 1.899267 | 0.456158 | 2.992865 | 43.100733 |
| background | 2.699023 | 0.250000 | 0.250000 | 3.199023 | 44.750000 |

The equal-tag and older-only cases give the buyer the same price at checkout. The merchant later pays about 1.10 BTH more under older-only. The newer-only case has the lowest three-transfer total here. That ordering depends on the starting notes, the destination and the subsequent rings. Both the merchant and the buyer could instead hold their notes or find counterparties who accept those tags.

**Tag definitions.** Equal tags assign 47.5% to each origin. Proportional tags split 95% according to the hidden amounts. Older-only and newer-only give 95% to the named epoch. Background gives all the weight to the common background factor. The recipient and any change get the same tag vector. These choices and the mixed checkout are hypothetical. The ordinary candidate accepts a single origin epoch per payment.

## A fixed 50 BTH sale and a fixed 48 BTH supplier bill

The buyer uses the 50 BTH newer reward with each of the twenty possible older payment notes in the shared rehearsal ring, counting each member once. Every successful sale pays the merchant exactly 50 BTH. The merchant then attempts to pay exactly 48 BTH from this receipt alone. The supplier can accept the receipt's tags or require background funds. The fixed-bill calculation uses one output for an exact drain and otherwise charges for a change output and requires positive change. In this comparison the supplier output and any change carry the same destination tags. The three columns on the right apply a separate 0.65 BTH maximum to each payment. Counts use the original twenty buyers as denominator throughout.

| Output tags | Checkout | Supplier accepts tags | Supplier requires background | Capped checkout | Capped supplier accepts tags | Capped supplier requires background |
|---|---:|---:|---:|---:|---:|---:|
| equal_tags | 20/20 | 20/20 | 0/20 | 20/20 | 20/20 | 0/20 |
| proportional | 20/20 | 20/20 | 0/20 | 20/20 | 20/20 | 0/20 |
| older_only | 20/20 | 20/20 | 0/20 | 20/20 | 20/20 | 0/20 |
| newer_only | 20/20 | 20/20 | 0/20 | 9/20 | 9/20 | 0/20 |
| background | 11/20 | 11/20 | 11/20 | 0/20 | 0/20 | 0/20 |

Equal and proportional tags let every buyer pay the merchant within the fee ceiling. None of those receipts alone paid the background supplier's 48 BTH bill. Issuing background at checkout allowed eleven buyers to fund both businesses without the ceiling, while the ceiling excluded every buyer. The twenty selected notes are a known test inventory. Market shares of merchants requiring background and the frequency of households receiving each kind of note remain unknown.

### What would the merchant need to charge?

At the later height the supplier requires exactly 45 or 48 BTH in background funds. The merchant quotes the smallest invoice that can drain its single receipt into that one output, including the fee it must pay. The checker enumerates every permitted rounded fee. Affordability includes the buyer's checkout fee on the same two starting notes. The later price is known in advance for this calculation. It is uncertain for a merchant setting prices in real time.

| Output tags | Buyer has 51 BTH, supplier needs 45 | Buyer has 51 BTH, supplier needs 48 | Buyer has 98.293842 BTH, supplier needs 45 | Buyer has 98.293842 BTH, supplier needs 48 |
|---|---:|---:|---:|---:|
| equal_tags | 48.548535 | 51.548535 (over balance) | 48.548535 | 51.548535 |
| proportional | 47.449023 | 50.449023 (over balance) | 48.548535 | 51.548535 |
| older_only | 49.648047 | 52.648047 (over balance) | 49.648047 | 52.648047 |
| newer_only | 47.449023 | 50.449023 (over balance) | 47.449023 | 50.449023 |
| background | 45.250000 | 48.250000 | 45.250000 | 48.250000 |

For the buyer with 51 BTH, proportional tags require a 50.449023 BTH sale to cover a 48 BTH background bill. Adding the buyer's 0.603079 BTH fee puts the purchase just over balance. Issuing background requires a 48.25 BTH sale, and the buyer can pay the 2.699023 BTH checkout fee on top. This reverses the ranking suggested by the fee visible to the buyer. Other merchant funds or a supplier with different terms would change the transaction.

### How often would suppliers need background funds?

Here the supplier receives exactly 45 BTH. The merchant passes its exact forwarding cost through to the buyer. The buyer has 51 BTH and can afford all the options. The table gives the total debited to the buyer for the goods and both fees. It excludes any future spend of the buyer's remaining change. If a fraction *p* of suppliers require background funds, the expected debit is the first amount multiplied by *1 − p* plus the second amount multiplied by *p*. The last column gives the fraction where that expected debit equals the cost of issuing background at checkout.

| Output tags | Debit if supplier retains tags, BTH | Debit if supplier requires background, BTH | Break-even share requiring background |
|---|---:|---:|---:|
| equal_tags | 45.750000 | 49.048535 | 66.67% |
| proportional | 45.853079 | 48.052102 | 95.31% |
| older_only | 45.750000 | 50.148047 | 50.00% |
| newer_only | 45.887439 | 48.086462 | 93.75% |
| background | 47.949023 | 47.949023 | All shares |
| Flat size fee | 45.750000 | 45.750000 | Always lower |

For older-only tags the buyer spends less than under direct background issuance if fewer than half of suppliers require background. Above half the buyer spends more. The flat control charges only the same per-input/output size fee, has no origin surcharge or tags, and pays no origin-based redistribution from these transactions. It gives a fixed 45.75 BTH debit for this purchase. A policy comparison needs to value what the additional progressive charges and their redistribution achieve for households as well as what they cost. The fixture does not estimate supplier preferences.

### Which buyer pays more relative to its balance?

Two buyers receive the same goods. Each merchant passes through the exact cost of paying a 45 BTH background bill. The buyers both spend the same 50 BTH newer reward, paired with either a 1 BTH or 48.293842 BTH older receipt. Both purchases fit. Here the starting portfolio is treated as the buyer's whole balance. The figures include the merchant's forwarding fee and the buyer's checkout fee. Change remains available to the buyer.

| Output tags | Fees at 51 BTH | % of balance | Fees at 98.293842 BTH | % of balance | Minimum rebate to smaller buyer, BTH |
|---|---:|---:|---:|---:|---:|
| equal_tags | 4.048535 | 7.94% | 4.100074 | 4.17% | 1.921201 |
| proportional | 3.052102 | 5.98% | 4.151614 | 4.22% | 0.898027 |
| older_only | 5.148047 | 10.09% | 5.148047 | 5.24% | 2.476970 |
| newer_only | 3.086462 | 6.05% | 5.148047 | 5.24% | 0.415386 |
| background | 2.949023 | 5.78% | 7.347070 | 7.47% | 0.000000 |
| Flat size fee | 0.750000 | 1.47% | 0.750000 | 0.76% | 0.360861 |

The last column asks how much would have to reach the smaller wallet to make its net fee, as a share of starting balance, no higher than the larger wallet's. It sets the larger wallet's rebate to zero. A rebate to the larger wallet lowers its net rate, which can raise the amount the smaller wallet needs for parity. These are bounds for this pair of portfolios. Actual rebates depend on who receives the lottery payments.

A subsequent replay attributed all 20 awards from the five certified payments and applied the production draw to these modeled fees. With only the two spending notes, neither buyer received a realized award, and their expected rebates left the ordering of the two net rates unchanged. [Settled fee returns](ct-settled-fee-returns.md)

This calculation keeps the goods and supplier proceeds fixed. It also couples note composition to wealth because the two portfolios differ in their older receipt. Population progressivity would require the joint distribution of wealth, payment frequency, source composition, supplier terms and payouts. The earlier household experiment varied acquisition patterns, and the redistribution study varied mining and transaction density over ten and twenty years. [Household acquisition experiment](ct-epoch-inventories.md) · [Long-run redistribution study](redistribution-shapes-study.md)

## How the spending date and ring change the merchant's fee

The older epoch has finished issuing 863,950 BTH. Newer-epoch gross issuance increases from 30,300 BTH at height 17,885 to 41,550 BTH at 18,110. This table forwards the entire 45 BTH receipt less its one-output fee, using either a homogeneous ring or one whose maximum includes a native newer or older reward. The first column holds monetary state at checkout to isolate the effect of later issuance. Actual spendability also requires enough mature ring members. Each quoted fee is in BTH.

| Output tags | Background at checkout state | Background later | Retain tags later | Retain, newer reward in ring | Retain, older reward in ring |
|---|---:|---:|---:|---:|---:|
| equal_tags | 3.548535 | 3.548535 | 0.250000 | 0.250000 | 1.349512 |
| proportional | 1.899267 | 2.449023 | 0.250000 | 0.318719 | 2.449023 |
| older_only | 4.648047 | 4.648047 | 0.250000 | 0.250000 | 0.456158 |
| newer_only | 1.899267 | 1.899267 | 0.250000 | 0.353079 | 2.449023 |
| background | 0.250000 | 0.250000 | 0.250000 | 2.449023 | 4.648047 |

Only the first two columns compare issuance with every other input fixed. For proportional tags the fee rises by about 0.55 BTH while the merchant holds the same receipt. In the last column a background receipt costs 4.648047 BTH to forward even with an unchanged destination, because the old native reward sets the maximum ring factor. The availability and prevalence of such mixed rings would depend on an eventual mixed-origin construction.

## Small change and what its fee can disclose

When the purchase price equals the buyer's balance less 0.65 BTH, some successful purchases leave positive change below the 0.25 BTH base fee for a separate one-output transfer. The amounts below remain in the buyer's wallet. They may have value in a later combined payment. A dash denotes an unfunded purchase.

| Output tags | Older note 1 BTH | Older note 48.293842 BTH | Older note 50 BTH |
|---|---:|---:|---:|
| equal_tags | 0.150000 | 0.098460 | — |
| proportional | 0.046921 | 0.046921 | — |
| older_only | 0.150000 | 0.150000 | 0.150000 |
| newer_only | 0.012561 | — | — |
| background | — | — | — |

A separate observer calculation conditions on the 45 BTH purchase, a known 50 BTH newer reward, the hidden input-weighting rule and the exact multiset of the twenty possible older note amounts. It starts with 1.469 bits of uncertainty about the older amount. The observer knows the output tags and checkout fee. The next columns *assume* the observer already knows which later transfer belongs to the merchant and which belongs to the buyer. The computation measures how much uncertainty remains when the corresponding public fee is observed.

| Output tags | After checkout | Also knows merchant fee | Also knows buyer's change fee |
|---|---:|---:|---:|
| equal_tags | 0.476 | 0.476 | 0.000 |
| proportional | 0.000 | 0.000 | 0.000 |
| older_only | 1.469 | 1.469 | 0.000 |
| newer_only | 0.100 | 0.100 | 0.100 |
| background | 0.100 | 0.100 | 0.100 |

For older-only tags the checkout leaves all 1.469 bits. The merchant's fee reveals no additional amount information under this prior because the sale price is fixed. Observing the linked fee on the buyer's change distinguishes all four possible older values. Proportional public tags distinguish them at checkout. Actual sender anonymity, the probability of linking two spends and the distribution of household wealth require different evidence.

## What the ordinary merchant wallet could spend

The ordinary wallet could not quote a 48 BTH supplier bill when the merchant received the two-part 50 BTH sale or 100 blocks later. At height 18,111, it completed automatic input and ring selection and displayed a 0.603079215104 BTH fee. This probe was declined at the prompt. The amount, fee and change in that quote sum to 49.35 BTH. The wallet held an earlier 49.35 BTH receipt as well as the newer 49.25 BTH invoice receipt.

The signed funding history explains the timing for each invoice receipt. A ring needs nineteen same-epoch decoys in one of the wallet's permitted age windows. At age 100 the newer 49.25 BTH receipt had at most 14 eligible decoys in any window. At age 160, 15 of 17 possible window placements had enough. At age 180 all placements did. At the final probe all 23 placements had between 24 and 26 decoys. The 0.75 BTH receipt kept the older epoch even though it was created only one block earlier. At the final probe no placement for it had more than 2 eligible decoys. These counts cover every permitted placement at the specified ages. The three automatic quote probes sampled those heights.

To follow the actual sale, the payment exercise explicitly selected the newer receipt and a permissible twenty-member ring. The ordinary wallet displayed a 0.603079215104 BTH fee and 0.646920784896 BTH change for the 48 BTH payment. The fee remained on screen for 30.01 seconds. Both local producers ran during review. The reviewed parent was still current at approval. The wallet prompted once. All five validators recorded the supplier payment at height 18,112, after one submission.

The offline verifier restored the opening and closing snapshots, checked 222 consecutive certified heights and matched the signed spend marker to the merchant's newer invoice receipt. It opened the 48 BTH output under the supplier's test keys and the change under the merchant's. Scans of four test wallets attributed 110 new rewards to one producer wallet and 111 to the other.

For a separate 47 BTH bill to a different supplier, the merchant let the wallet select both the input and all ring members. The wallet scanned the public history, selected the earlier 49.35 BTH receipt and showed 0.603079215104 BTH in fees. Both producers continued running through approval and inclusion. While the fee was on screen for 39.33 seconds, the chain advanced from 18,112 to 18,113. The wallet asked once, verified the new parent, and paid the second supplier in block 18,114. The restored snapshot and output openings confirm the 47 BTH payment and 1.746920784896 BTH in change.

Both native replays ran on the same physical machine. Both suppliers accepted the current single-epoch payment format. Performance with independently operated validators and population-level privacy remain open. [Certified payment and replay record](../operations/testnet-stress-evidence/2026-12-06-ct-merchant-incidence.json)

## Reproduction

The Rust simulation calls the production split-rate charge function, uses the candidate's 0.25 BTH size unit and rounds each surcharge upward to two significant bits. Holding accrual is zero and the exit rate is 200 basis points at both heights. Across 155 first quotes, it prices three purchase amounts, two monetary states, three ring maxima and two destination rules. For every funded purchase the first fee, net deliveries, later fees and retained change sum to the original inputs. The independent Python reader checks all 5,580 rows against the earlier checkout data and regenerates the eight tables. ARM64 macOS and isolated ARM64 Linux produced byte-identical rows on one host. [Full simulation data](generated/ct-merchant-respend.csv.gz)

```sh
export BOTHO_CT_MERCHANT_CSV=/tmp/ct-merchant-respend.csv
cargo test --release --locked -p botho --test ct_economics_simulation
gzip -dc docs/research/generated/ct-merchant-respend.csv.gz | cmp - "$BOTHO_CT_MERCHANT_CSV"
python3 scripts/research/ct-economics/merchant_incidence.py "$BOTHO_CT_MERCHANT_CSV" \
  docs/research/generated/ct-mixed-invoice-prices.csv \
  docs/operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json \
  --check-report docs/research/ct-merchant-incidence.md
```
