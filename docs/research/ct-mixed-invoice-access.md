# Paying one invoice from two confidential origin epochs

A payer with a 1 BTH receipt from one epoch and a 50 BTH reward from the next paid a 50 BTH invoice on the private five-validator chain. Using only those two notes, the ordinary wallet needed two payments, two approvals and 0.853079215104 BTH in fees. A simulated mixed payment would cover the same invoice for 0.500000 BTH under hidden amount weighting with fixed output tags. Pricing both inputs at the highest factor would require 2.149267441664 BTH in fees. The payer's 51 BTH would fall short.

The choice of **output tags** matters as much as the choice of input weights. In a second comparison the fee was identical for every possible older input amount. The public tags on the recipient and change nevertheless distinguished all four amounts. A policy decision needs to say what origin the recipient and change inherit and what the observer learns from both the tags and the fee. [Earlier household study](ct-epoch-inventories.md) · [Mixed-input fee alternatives](ct-mixed-input-fees.md)

## The invoice that settled

At height 17,885 one public rehearsal account held all five notes used below. The older epoch had issued 863,950 BTH and the newer epoch 30,300 BTH. A restored ledger and full wallet scan establish the opening inventory. At that parent, the ordinary wallet separately quoted a small purchase with change and the exact amount that drained each note. The three older payment notes used the same twenty public outputs in the same order. The two native rewards used twenty-reward rings in their respective epochs. Every ring fitted a centered window allowed by the wallet's age selector. The experiment explicitly selected the inputs and rings. The account also held other funds. [Five recorded rings, openings and wallet quotes](../operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json)

The same committee continued from its subsequent signed checkpoint at height 17,889. The specified 1 BTH receipt and 50 BTH reward were still unspent. Both payments used the ordinary release-candidate CLI and the same recipient address. The single producer paused for each 30-second review and resumed after submission.

| Height | Source | Paid to recipient, BTH | Fee, BTH | Change, BTH |
|---:|---|---:|---:|---:|
| 17,890 | Older receipt | 0.750000000000 | 0.250000000000 | 0 |
| 17,891 | Newer reward | 49.250000000000 | 0.603079215104 | 0.146920784896 |

The first payment was final before the second approval. Losing the second payment at that point would have left the invoice partly paid. Each payment had one approval, one submission and five confirming replicas. Separate macOS and Linux replays restored both checkpoints, verified the two distinct input spends and opened all three certified outputs. The receiver’s wallet gained exactly 50 BTH. Full scans of the paying wallet confirmed that it spent the two specified notes and received its change and both 50 BTH mining rewards. The fee burn was 0.170615843021 BTH. [Certified invoice evidence](../operations/testnet-stress-evidence/2026-12-06-ct-mixed-invoice.json)

## Which methods cover a 50 BTH purchase?

Each row pairs a different older output with the same 50 BTH newer reward. The existing wallet's columns give the lowest achievable fee on these fixed rings. A split may allocate any positive integer number of picocredits to each leg, including exactly draining a note. The four mixed columns use the same recipient amount, input-total charge basis, published output tags and two-bit surcharge rounding. A dash means those two notes cannot cover the invoice by that method. Fees are in BTH.

| Older note, BTH | One existing payment | Two existing payments | Hidden amount weights | Public amount-bucket weights | Equal input weights | Highest input factor |
|---:|---:|---:|---:|---:|---:|---:|
| 1.000000 | — | 0.853079 | 0.500000 | 0.500000 | 0.551540 | — |
| 25.293842 | — | 0.853079 | 0.500000 | 0.500000 | 0.568719 | 2.149267 |
| 48.293842 | — | 0.853079 | 0.551540 | 0.603079 | 0.603079 | 2.699023 |
| 50.000000 | — | 1.059238 | 0.912317 | 0.912317 | 0.912317 | 3.798535 |

The equal 50 BTH rewards produce the same factor under hidden, binary-bucket and equal input weights. In the nonlinear control, substituting gross epoch issuance for effective cluster wealth and applying the wealth curve after averaging gives a 2.699023 BTH fee on the input total. Actual protocol 10 uses authenticated cluster wealth and amount-matched members. This checkpoint supplies epoch issuance. The control is restricted to the pair of all-reward rings and supplies no deployed protocol 10 quote.

## Purchase access near the balance limit

One ordinary input can return change or pay exactly its value less the one-output fee. Between those amounts there is a gap. For the 1 BTH receipt, it can pay any positive amount below 0.5 BTH with change, or exactly 0.75 BTH with no change. For the newer 50 BTH reward the corresponding limits are 49.396920784896 and 49.646920784896 BTH. The split calculation combines both sets of possible amounts in integer picocredits. It includes every exact-drain allocation even when each individual leg falls between invoice grid points.

The table tests each invoice in 0.01 BTH increments, from 0.01 BTH through the opening balance rounded down to cents. The ceiling applies to the total fee for the invoice. Existing options allow the payer to pick either of the two specified notes or split across them. The hypothetical one-payment option also permits a mixed payment using hidden amount weights and fixed output tags. The last column counts invoices that still failed after trying *all* existing options.

| Older note, BTH | Total fee ceiling | Invoices tried | One existing payment | Up to two existing payments | One payment with mixed option | Newly affordable over all existing options |
|---:|---|---:|---:|---:|---:|---:|
| 1.000000 | None | 5,100 | 4,939 | 5,014 | 5,050 | 36 |
| 1.000000 | 0.65 BTH | 5,100 | 4,939 | 4,939 | 5,050 | 111 |
| 25.293842 | None | 7,529 | 4,939 | 7,444 | 7,479 | 35 |
| 25.293842 | 0.65 BTH | 7,529 | 4,939 | 4,939 | 7,479 | 2,540 |
| 48.293842 | None | 9,829 | 4,939 | 9,744 | 9,774 | 30 |
| 48.293842 | 0.65 BTH | 9,829 | 4,939 | 4,939 | 9,774 | 4,835 |
| 50.000000 | None | 10,000 | 4,939 | 9,894 | 9,908 | 14 |
| 50.000000 | 0.65 BTH | 10,000 | 4,939 | 4,939 | 4,939 | 0 |

At a 0.65 BTH ceiling the 48.293842 BTH receipt and 50 BTH reward gain 4,835 invoice amounts. Two 50 BTH rewards gain none. The older receipt's ring consists of payment outputs whose retained origin weight is 95%. The older reward's ring has a 100% origin weight. These are counts of price points on a prescribed grid. Household spending frequency and merchant invoice sizes would be needed to estimate how many customers gain access.

## What the recipient's output inherits

For each proposed mixed payment, the recipient and any change receive the same public tag vector. The rows vary that vector while keeping the hidden input-weighting rule fixed. **equal_tags** assigns 47.5% to each epoch. **proportional** allocates 95% across the epochs by hidden input amount, flooring the older share to whole parts per million and assigning the remainder to the newer epoch. **older_only** and **newer_only** assign the whole 95% to one epoch. **background** emits neither tag. Untagged weight is background. All five policies are research assumptions. The input factors and ages come from the selected rings. Output factors follow the chosen tag policy. The table uses input-total fees in BTH.

| Output policy | Older 1 BTH | Older 24 BTH | Older 25.293842 BTH | Older 48.293842 BTH | Older 50 BTH |
|---|---:|---:|---:|---:|---:|
| equal_tags | 0.500000 | 0.500000 | 0.500000 | 0.551540 | 0.912317 |
| proportional | 0.603079 | 0.603079 | 0.603079 | 0.603079 | 0.912317 |
| older_only | 0.500000 | 0.500000 | 0.500000 | 0.500000 | 0.500000 |
| newer_only | 0.637439 | 2.149267 | 2.149267 | 2.699023 | 3.798535 |
| background | 2.699023 | 4.898047 | 4.898047 | 7.097070 | 7.097070 |

The 24 BTH opening belongs to another public fixture and occurs in the common payment ring. It contributes to the observer comparison. The four invoice-access portfolios above use notes actually held together by the payer. Assigning both outputs entirely to the older origin gave the lowest immediate charge here. It also changes the origin the recipient carries into a later spend. This experiment measures the current invoice before downstream charges and lottery redistribution.

The CSV separately assesses a fee charged on total **outputs**. It checks every allowed public fee below the balance, looking for an exact equality between the offered fee and the charge on the outputs remaining after that fee. Six of the 130 aggregate-rule rows have no such fee, including equivalent hidden-weight and declared-share entries. For example, the older 25.293842 BTH receipt paired with 50 BTH under equal input weights and newer-only output tags has an input-total fee of 2.699023 BTH. The output-total equality has no solution. The separate per-input control charges each source on the value it contributes and has no output-total entry. [All 155 price comparisons](generated/ct-mixed-invoice-prices.csv)

## What a fee and an output tag disclose together

The modeled buyer pays a 45 BTH invoice and uses both inputs in every case. The newer ring consists entirely of 50 BTH rewards. The older ring is the same twenty payment outputs for every hypothesis. Opening the rehearsal fixtures gives nine 1 BTH outputs, one 24 BTH output, one 25.293841569792 BTH output and nine 48.293841569792 BTH outputs. The observer knows that multiset, the invoice, the rule and the fixed rings. The buyer is equally likely to use each older member. All four amounts can fund this invoice in every row below.

![Mean fees and amount disclosure across five hypothetical output tag policies, with proportional tags distinguishing all four source amounts](generated/ct-mixed-invoice-access.png)

There are **1.469 bits** of prior uncertainty about the older input's value. The columns show the information revealed by the deterministic fee alone and by the fee with the public output tags and any input amount buckets or declared proportions required by the rule. A matching fee merges amounts that would otherwise be distinguishable. Hidden weights publish no separate amount share.

| Output policy | Input rule | Distinct fees | Fee alone, bits | Fee, tags and required disclosure, bits |
|---|---|---:|---:|---:|
| equal_tags | hidden | 2 | 0.993 | 0.993 |
| equal_tags | bucket | 2 | 0.993 | 1.369 |
| equal_tags | declared | 2 | 0.993 | 1.469 |
| equal_tags | equal | 3 | 1.369 | 1.369 |
| equal_tags | maximum | 2 | 0.993 | 0.993 |
| proportional | hidden | 1 | 0.000 | 1.469 |
| older_only | hidden | 1 | 0.000 | 0.000 |
| newer_only | hidden | 3 | 1.369 | 1.369 |
| background | hidden | 3 | 1.369 | 1.369 |

With proportional output tags and hidden input weights, all four fees were 0.603079215104 BTH. The four distinct tag vectors still disclosed the older amount under this prior. With fixed equal output tags, the hidden-weight fee alone revealed 0.993 bits. Those figures describe a controlled purchase and uncertainty about an amount. The experiment gives no population estimate of sender anonymity or household wealth. It also assumes the observer knows a multiset that came from opening public test wallets.

### An invoice that requires both sources

The 45 BTH control holds payment success constant, and the newer reward could also pay it alone. At 50 BTH every buyer in the common payment ring needs both sources. Here the observer knows the invoice and whether a 0.65 BTH ceiling applies. The table gives the number of older ring members whose amount can fund the purchase, with one vote per member. The uncertainty column measures the information *remaining* about the older amount after seeing an included payment, its fee, its output tags and any rule-specific disclosures. A dash means no purchase was funded.

| Output policy | Input rule | Funded without ceiling | Remaining uncertainty, bits | Funded with 0.65 BTH ceiling | Remaining uncertainty, bits |
|---|---|---:|---:|---:|---:|
| equal_tags | hidden | 20/20 | 0.476 | 20/20 | 0.476 |
| equal_tags | bucket | 20/20 | 0.100 | 20/20 | 0.100 |
| equal_tags | declared | 20/20 | 0.000 | 20/20 | 0.000 |
| equal_tags | equal | 20/20 | 0.100 | 20/20 | 0.100 |
| equal_tags | maximum | 11/20 | 0.182 | 0/20 | — |
| proportional | hidden | 20/20 | 0.000 | 20/20 | 0.000 |
| older_only | hidden | 20/20 | 1.469 | 20/20 | 1.469 |
| newer_only | hidden | 20/20 | 0.100 | 9/20 | 0.000 |
| background | hidden | 11/20 | 0.182 | 0/20 | — |

For proportional output tags all twenty cases still fund the invoice at the ceiling and the observer can distinguish all four amounts. Fixed equal tags and hidden input weights also fund all twenty and leave 0.476 bits of uncertainty. With newer-only tags and hidden weights, the ceiling permits only nine cases. All nine carry the 1 BTH older amount. Under this prior, the fact that the purchase succeeded identifies it even though every included payment pays the same fee.

## Reproduction

At model revision `ba6d0be38f1e2c583a6ef10e234efaa2572f41d5`, the prices use the existing issue #2052 aggregation functions, source-epoch factors, the production split-rate charge kernel and the candidate size fee of 0.25 BTH per unit. Two mixed inputs set a 0.5 BTH base with or without a change output. At this height holding accrual is zero and the exit rate is 200 basis points. Exact charge precedes two-significant-bit upward rounding. The hypothetical single payment funds the recipient and any change from the sum of both notes. No mixed transfer was admitted, signed or implemented by this study.

```sh
export BOTHO_CT_INVOICE_CSV=/tmp/ct-invoice-prices.csv
cargo test --locked --release -p botho --test ct_economics_simulation
cmp "$BOTHO_CT_INVOICE_CSV" docs/research/generated/ct-mixed-invoice-prices.csv
python3 scripts/research/ct-economics/invoice_access.py \
  docs/operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json \
  "$BOTHO_CT_INVOICE_CSV" --check-report docs/research/ct-mixed-invoice-access.md
python3 scripts/research/ct-economics/plot_invoice_access.py \
  docs/operations/testnet-stress-evidence/2026-12-06-ct-invoice-rings.json \
  "$BOTHO_CT_INVOICE_CSV" docs/research/generated/ct-mixed-invoice-access.png
```

The Python reader independently checks fee-bucket clearing, quote coverage and disclosure. ARM64 macOS and network-isolated ARM64 Linux produced identical price and payment replay records on one physical host. The signed packet contains the offline archive drivers, proof readers, certified closing snapshot and both individual receipts. The candidate still needs a rule for carrying origin forward, authenticated mixed inputs, a proof and independent review before a one-approval mixed invoice could be offered to customers.
