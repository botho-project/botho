# What two origin epochs do to a household payment

At the same 25 BTH checkout, the proposed wallet's funding order changed which wealth group paid more. Each household held only 50 BTH notes. Each note was equally likely to come from either of two real domestic mining epochs. A household with two notes paid an average 0.679583 BTH and one with twenty paid 0.706158 BTH when both used the candidate wallet. Choosing the cheaper of the available single-epoch quotes gave averages of 0.631265 and 0.603079 BTH. Both comparisons use the same fee rule, households and rings.

This matters for the decision on mixed inputs. Even with the same expected origin proportions and the same denominations, two wealth groups can pay different fees because the wallet has different funding choices. A one-payment failure can also leave an invoice affordable in two pieces. The latter costs the customer another fee and approval. The measured payment and simulations use the existing single-epoch candidate. The separate mixed-input comparison evaluates the charge and information disclosed if a future construction combines sources. [Mixed-input fee alternatives](https://github.com/botho-project/botho/blob/d6209420/docs/research/ct-privacy-progressivity.md) · [Earlier funded market](https://github.com/botho-project/botho/blob/442858e8/docs/research/ct-funded-market.md)

![Expected fee difference and affordable invoices as older rewards become more common](generated/ct-epoch-inventories.png)

## A wallet holding both epochs

The private five-validator mainnet-genesis rehearsal closed at height 17,885. A full-history scan found 290 unspent outputs worth 13,876.644574128128 BTH from epoch zero in the paying account, and all 606 epoch-one mining rewards worth 30,300 BTH. Epoch zero had issued 863,950 BTH. Each new block added a 50 BTH reward to epoch one. The snapshot fixes the receipt heights, origin tags, age-window members and issuance used below. The simulation assigns different hypothetical households part of this account's inventory. [Starting checkpoint and committee evidence](https://github.com/botho-project/botho/blob/442858e8/docs/operations/testnet-stress-evidence/2026-12-06-ct-funded-turnover.json)

Two block-adjacent 50 BTH rewards belonged to the same account. The first was born at 17,279 and the second at 17,280. The ordinary wallet quoted a 25 BTH payment using each reward in turn, with explicit twenty-reward rings on its side of the boundary. The first fee was 0.706158430208 BTH and the second was 0.603079215104 BTH. The wallet fee kernel reproduced both prices at either ring's oldest height when the two epoch issuance totals were exchanged in the pricing calculation.

With automatic selection the wallet also quoted 49.35 BTH from two older inputs for 0.912316860416 BTH. Setting a 0.65 BTH ceiling selected one newer input for 0.603079215104 BTH. Setting the ceiling at 0.60 BTH failed before an approval prompt. The pinned archive captured all three paths at the same parent. The test driver declined both successful quotes at the approval prompt.

The 0.65 BTH case then ran through the ordinary wallet and a nonproducing relay on the original private chain. The customer reviewed the quote for 47.04 seconds. Three blocks increased the selected epoch's issuance from 30,300 to 30,450 BTH before approval. The single producer paused after those blocks and resumed for settlement. One approval and one submission paid 49.35 BTH at height 17,889. The proof preserved the input, fee, recipient amount and 0.046920784896 BTH change. All twenty reward outputs in its ring belonged to the paying account in this one-producer fixture. [Certified payment record](../operations/testnet-stress-evidence/2026-12-06-ct-epoch-inventories.json)

## What the same purchase costs

Each simulated customer received two or twenty distinct 50 BTH notes out of 400 measured unspent rewards. For each number of older notes, 64 common seeds selected the particular holdings and wallet age windows. The table gives the weighted population mean when each note independently has the stated chance of coming from epoch zero. Both wallet orderings use the same two single-epoch quote attempts. For every 25 BTH observation the older-first choice reproduced the ordinary selector's actual epoch and fee. The lower-fee comparison breaks equal-price ties in favor of the older epoch. Each cell rounds separately.

| Older probability per note | Wallet choice | 100 BTH household paid from older epoch | 100 BTH household fee, BTH | 1,000 BTH household paid from older epoch | 1,000 BTH household fee, BTH |
|---|---|---:|---:|---:|---:|
| 25% | Older first | 43.16% | 0.647572 | 99.65% | 0.705797 |
| 25% | Lower fee first | 8.01% | 0.611334 | 0.00% | 0.603079 |
| 50% | Older first | 74.22% | 0.679583 | 100.00% | 0.706158 |
| 50% | Lower fee first | 27.34% | 0.631265 | 0.00% | 0.603079 |
| 75% | Older first | 93.16% | 0.699112 | 100.00% | 0.706158 |
| 75% | Lower fee first | 58.01% | 0.662873 | 0.42% | 0.603508 |

With a 50% probability per note, the two-note wallet has a 75% chance of owning at least one older note. For twenty notes the chance is 99.999905%. At this checkpoint the older notes cost more for the same invoice. The larger wallet also has more chances to find a younger note when the wallet ranks quotes by price. That reverses the fee difference across the two groups. These calculations compare source selection for one purchase. Coin inventory after a succession of cheapest-first purchases would have to be measured separately.

### Who pays more when wallets choose differently

The current candidate always tries the older epoch first. For this sensitivity check, the same fraction of *each* wealth group chooses the cheaper quote when it has a choice. Every household buys the same 25 BTH item. Each note has an independent 50% chance of coming from either epoch. The two cohorts are equally common. At this checkpoint the public origin and fee identify one another on every funded quote in this comparison.

The final two columns give the information in bits about the buyer's balance group. The first observer sees the fee and origin. The second also knows which selection rule this buyer used, for example from a disclosed wallet setting. The model assigns that setting independently of wealth. The table integrates over its assigned population frequency.

| Buyers choosing lower fee first | 100 BTH wallet fee, BTH | 1,000 BTH wallet fee, BTH | Fee / smaller opening balance | Fee / larger opening balance | Fee and origin, bits | Fee, origin and known rule, bits |
|---:|---:|---:|---:|---:|---:|---:|
| 0.00% | 0.679583 | 0.706158 | 0.6796% | 0.0706% | 0.1427 | 0.1427 |
| 25.00% | 0.667504 | 0.680389 | 0.6675% | 0.0680% | 0.0132 | 0.1451 |
| 48.53% | 0.656135 | 0.656135 | 0.6561% | 0.0656% | 0.0000 | 0.1474 |
| 50.00% | 0.655424 | 0.654619 | 0.6554% | 0.0655% | 0.0000 | 0.1475 |
| 75.00% | 0.643345 | 0.628849 | 0.6433% | 0.0629% | 0.0165 | 0.1500 |
| 100.00% | 0.631265 | 0.603079 | 0.6313% | 0.0603% | 0.1524 | 0.1524 |

Omitting each of the 64 seeds in turn moved the equal-charge point from 47.73% to 49.24%.

When about 49% choose the cheaper quote, the two groups pay the same average fee. The larger group still spends one tenth as much of its opening balance on the fee. Across the full range of wallet choices, the smaller group always gives up a larger share of its balance to make the same purchase. This comparison measures one gross fee. A household's lifetime purchases, income and lottery proceeds would determine its cumulative burden.

At that equal-charge point the public fee and origin alone reveal zero information about the wealth group in this model. When the observer also knows the buyer's selection rule, the same payment reveals 0.1474 bits. Older-first users and cheaper-first users have fee differences in opposite directions, which cancel when pooled. The equality point is conditional on the acquisition model and on both cohorts adopting each rule equally often.

## Purchases lost to fragmentation or a fee ceiling

At 50% older probability per note, the table shows the share of invoices with one funded quote and the fee as a percentage of delivered principal. The last column for each cohort counts failed one-payment invoices for which both parts of a split invoice had funded quotes. The split sends the principal and fee budget in proportion to the holdings in each epoch, using two independent disjoint source sets at the same parent. A later 50 BTH invoice settled in two parts using the same private committee and two separately approved ordinary payments. [Payment receipts and mixed-input alternatives](ct-mixed-invoice-access.md) A dash indicates that no invoice had one funded quote.

| Invoice | Ceiling | 100 BTH, funded | Fee rate | Two parts only | 1,000 BTH, funded | Fee rate | Two parts only |
|---|---|---:|---:|---:|---:|---:|---:|
| 1 BTH | None | 100.00% | 67.96% | 0.00% | 100.00% | 70.62% | 0.00% |
| 1 BTH | 10% | 0.00% | — | 0.00% | 0.00% | — | 0.00% |
| 5 BTH | 10% | 0.00% | — | 0.00% | 0.00% | — | 0.00% |
| 25 BTH | None | 100.00% | 2.72% | 0.00% | 100.00% | 2.82% | 0.00% |
| 25 BTH | 0.65 BTH | 75.00% | 2.41% | 0.00% | 100.00% | 2.41% | 0.00% |
| 75 BTH | None | 48.05% | 1.08% | 46.88% | 100.00% | 1.22% | 0.00% |
| 75 BTH | 0.65 BTH | 0.00% | — | 0.00% | 0.00% | — | 0.00% |
| Half the balance | None | 48.05% | 1.63% | 46.88% | 14.74% | 1.20% | 84.30% |

For a 75 BTH purchase, a single quote was available for 48.05% of the 100 BTH households. Another 46.88% could quote both pieces. Holding the purchase size fixed, the 1,000 BTH households could quote every 75 BTH invoice in the tested seeds. When both cohorts instead tried to spend half of their balances, fewer of the larger wallets obtained a one-payment quote. The high input count and disjoint-ring requirement also limit what one epoch can fund.

For households allocated exactly half their coins in each epoch, the next table counts actual seeded draws. Each half of the 50 or 75 BTH invoice fits into one of the smaller customer's notes, including its fee. The larger customer's 500 or 750 BTH invoice also exceeds the single-epoch principal available after fees. The two-payment fee averages use only draws in which both parts could be funded.

| Opening BTH | Invoice BTH | One funded quote | Both split quotes | Split only | Mean combined split fee, BTH |
|---:|---:|---:|---:|---:|---:|
| 100 | 50 | 0/64 | 60/64 | 60/64 | 1.309238 |
| 100 | 75 | 0/64 | 60/64 | 60/64 | 1.309238 |
| 1,000 | 500 | 0/64 | 64/64 | 64/64 | 5.199023 |
| 1,000 | 750 | 0/64 | 37/64 | 37/64 | 6.473901 |

## What the observer can learn

For a 25 BTH invoice the observer sees the public source epoch, fee and input count, and knows the wallet policy, purchase amount and size of each reward. Both wealth groups are equally likely before trying the purchase. The information columns report empirical mutual information in bits about the balance group conditional on a funded quote. Each rate of funded quotes keeps all attempts in its denominator. The main case weights the possible number of older notes by its exact binomial probability. Percentages displayed as 100.00% can include a small probability of failure.

| Older probability per note | Ceiling | Smaller funded | Older among smaller funded | Larger funded | Older among larger funded | Fee bits | Origin bits | Fee, origin and count bits |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 25% | None | 100.00% | 43.16% | 100.00% | 99.65% | 0.353 | 0.353 | 0.353 |
| 25% | 0.65 BTH | 93.75% | 0.00% | 100.00% | 0.00% | 0.000 | 0.000 | 0.000 |
| 50% | None | 100.00% | 74.22% | 100.00% | 100.00% | 0.143 | 0.143 | 0.143 |
| 50% | 0.65 BTH | 75.00% | 0.00% | 100.00% | 0.00% | 0.000 | 0.000 | 0.000 |
| 75% | None | 100.00% | 93.16% | 100.00% | 100.00% | 0.035 | 0.035 | 0.035 |
| 75% | 0.65 BTH | 43.75% | 0.00% | 99.58% | 0.00% | 0.000 | 0.000 | 0.000 |

With equal origin odds the 0.65 BTH ceiling removed the fee and origin difference among funded 25 BTH quotes. It also dropped funding in the smaller group to 75.00%, compared with 99.999815% in the larger group. A statistic calculated only on settled payments misses that difference in access.

Acquisitions can be correlated. The following controls keep the same 50% marginal probability per note and assign a common origin to all notes in each acquisition. “Two equal receipts” means one note per event for a smaller wallet and ten for a larger wallet. “One receipt” assigns the whole endowment to one epoch. All controls use the same real reward records and the same precomputed quotes. The columns give older-origin usage for the uncapped 25 BTH invoice, single-quote funding for the capped 25 BTH invoice and single-quote funding for the uncapped 75 BTH invoice.

| Origin assignment | Smaller older | Smaller funded with ceiling | Smaller funded at 75 BTH | Larger older | Larger funded with ceiling | Larger funded at 75 BTH | Origin bits at 25 BTH uncapped |
|---|---:|---:|---:|---:|---:|---:|---:|
| Each note separately | 74.22% | 75.00% | 48.05% | 100.00% | 100.00% | 100.00% | 0.143 |
| Notes in pairs | 50.00% | 50.00% | 96.09% | 99.90% | 99.90% | 100.00% | 0.306 |
| Two equal receipts per household | 74.22% | 75.00% | 48.05% | 75.00% | 75.00% | 100.00% | 0.000 |
| One receipt per household | 50.00% | 50.00% | 96.09% | 50.00% | 50.00% | 100.00% | 0.000 |

When each household obtained its endowment in two equal events, the smaller and larger groups used the older origin for 74.22% and 75.00% of uncapped 25 BTH purchases. Origin alone then conveyed nearly zero measured information about wealth. With two notes per acquisition for both groups, the same statistic rose to 0.306 bits. The frequency and size of household receipts are therefore needed to interpret fee incidence and privacy under this selection policy. These priors describe hypothetical households. The checkpoint supplies actual ledger and wallet behavior for their holdings.

## Reproduction

The ordinary candidate wallet at `e634282a` scanned every public funding page. All simulated endowments come from consecutive, unspent rewards created at heights 17,080 through 17,479. The checked-in layout retains all 641 relevant records between heights 16,980 and 17,580, including payment outputs. For every assigned reward its widest admissible age window is inside that interval. The study uses the actual Rust wallet's age draws, disjoint-ring search, sixteen-input limit, fee rounding, change and ceiling. Its 27,072 observations price one invoice at a time, resetting holdings between attempts and using matched seeds across comparisons. The market has two domestic origins and one production size-fee setting. It measures source-epoch privacy and gross charges before lottery payouts. The controlled accounts, payment timing, acquisition assumptions and ring ownership do not estimate mainnet adoption or household wealth.

The macOS and network-isolated Linux ARM64 runs on one host produced identical uncompressed rows with SHA-256 `177783db6b9014159e681b0adb496905d8d87476097c62fcdcc0a594de70788d`. Each case records every independently funded choice and the two partial quotes. The Rust harness reconciles fees and change for every funded quote. The independent table reader checks payment bounds, fee limits, coverage of holdings and population weights. [Funding layout](generated/ct-epoch-funding.csv) · [All quote outcomes](generated/ct-epoch-quotes.csv.gz)

```sh
export BOTHO_CT_EPOCH_CSV=/tmp/ct-epoch-quotes.csv
cargo test --release --locked -p botho-wallet --features ct1-wallet --lib fee_study::epochs::adjacent_reward_quotes
cargo test --release --locked -p botho-wallet --features ct1-wallet --lib fee_study::epochs::two_epoch_wallets -- --ignored
gzip -dc docs/research/generated/ct-epoch-quotes.csv.gz | cmp - "$BOTHO_CT_EPOCH_CSV"
python3 scripts/research/ct-economics/epoch_inventories.py "$BOTHO_CT_EPOCH_CSV" --check-report docs/research/ct-epoch-inventories.md
python3 scripts/research/ct-economics/wallet_choice_mix.py "$BOTHO_CT_EPOCH_CSV" --check-report docs/research/ct-epoch-inventories.md
```
