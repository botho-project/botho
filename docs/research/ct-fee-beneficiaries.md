# Who receives confidential payment fees?

Smaller households can pay a higher share of their wealth after redistribution. In a funded simulation of identical 5 BTH purchases, starting both household groups with ten native outputs gave the smaller households a net gain. Starting both groups with 10 BTH outputs gave smaller households a 4.40% net cost and larger households a 0.25% net cost. Both cases use the same opening balances, purchases, fee formula and uniform lottery. The denomination changes both the number of tickets and the principal the wallet uses to fund a payment. [Simulation](../../botho/tests/ct_household_beneficiaries.rs) · [Results by funding, fee rule and draw](generated/ct-beneficiary-households.csv)

## Fee burden and payout ownership

Twenty households start with 100 BTH each and twenty with 1,000 BTH each. A separate miner receives the scheduled block rewards. In each of six rounds, every household buys from the next household in its group. Each purchase and its change create confidential outputs. The study ran 384 matched pairs of histories with 76,800 funded purchases per eligibility policy. The table shows identical 5 BTH purchases under the current selector and the proposed per-input charge, averaged over 16 draw seeds. Payout shares use total awards as the denominator. Net cost is fees paid minus awards received, divided by the group's opening wealth. A negative cost is a gain.

| Funding at the start of six rounds | Small households' share of awards | Large households' share | Miner's share | Small households' net cost | Large households' net cost |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ten native outputs per household | 12.10% | 11.29% | 76.61% | −1.21% | 5.27% |
| Native outputs worth 10 BTH each | 5.24% | 50.86% | 43.90% | 4.40% | 0.25% |
| Ten confidential outputs per household | 0.00% | 0.00% | 100.00% | 4.92% | 5.84% |

![Net fee cost for smaller and larger wallets under three funding patterns.](generated/ct-beneficiary-net-cost.png)

Points show the mean across 16 draw seeds. The horizontal bars span the observed seed range.

Households with ten native funding outputs had an equal initial ticket count. Larger households funded the same 5 BTH purchases from 100 BTH inputs, and the reset fee applies to the input principal. Their fee exceeded the purchase amount on 84 of 120 payments in each seed. Giving both groups 10 BTH denominations lowered fees for these buyers and gave each larger household ten times as many initial tickets.


In the two-round control, households waited until their initial native tickets expired before buying. The miner received every current-rule award. Even allowing subsequent purchases and change into the draw left the miner with 99.86% of payouts in that short control. About 9,281 recent mining outputs were already old enough to compete by the first purchase.

A second workload sets each purchase to 5% of opening wealth, or 5 and 50 BTH. With 10 BTH native denominations, 91 of the larger households' 120 payments combined different origin factors. Hidden amount weighting produced net costs of 4.05% and 0.45% for the smaller and larger groups. Applying the protocol 10 wealth curve before the same proposed rounding and base charge produced 3.17% and 1.78%. These are comparisons of aggregation rules under one fee schedule. A release decision still requires the actual fee basis, authenticated input factors and proof costs. [Mixed-input decision](https://github.com/botho-project/botho/issues/2052)

## Privacy cost of admitting confidential outputs

When all household funding arrives privately and the miner is a separate owner, every eligible native record begins with the miner. Each award goes to the owner of a winning record, so every subsequent award in that workload also belongs to the miner. An individual who owns a confidential receipt can still win through a separate native record.

The counterfactual admits a confidential output when its owner-known fixture value and public age meet the current thresholds. With all initial funds delivered confidentially, this raises the household groups' shares of payouts to 14.32% and 14.03%. The separate miner receives 71.65%. Every payout in the current V2 format names the winning transaction hash and output index. Reusing that format in this counterfactual would publicly associate 3,166 of 12,800 qualifying confidential output observations with at least one award (24.73%). Each outpoint is counted once per seed. [Wire fields](../../botho/src/block.rs) · [Payout derivation](../../botho/src/ledger/lottery_v2.rs)

A named outpoint would disclose which committed output qualified and received an award. The model's recipient labels and exact output values are private fixture inputs. The measurement covers the source-to-award association. Extending eligibility requires a verifier for the minimum value, a payout the owner can recover, and a decision about whether the public source reference is acceptable. Fee rounding alone addresses a different disclosure. [Fee and hidden-share sensitivity](https://github.com/botho-project/botho/pull/2077)

## Certified ledger replay

A five-validator local committee running integrated candidate `7f3c6309` on the mainnet network ID confirmed six ordinary wallet payments from heights 17,013 through 17,050. The six signed fees totaled 18.452495638528 test BTH. At each draw the strict node selector returned 9,281 coinbase records. Replaying the parent PoW seed, fee split, cap and draw reproduced all 24 committed winner outpoints and amounts. These first six draws occurred before their own payment and change outputs reached maturity. [Offline replay](../../botho/src/ledger/store/ct_origin/settlement/beneficiary_replay.rs)

The same five replicas advanced to height 17,775, beyond the 720-block minimum age of all 12 earlier payment and change outputs. Eight further payments settled at heights 17,778 through 17,802. Every draw contained 9,281 coinbase records and all 24 native awards created in the same six blocks as the confidential outputs. All 12 earlier confidential outputs were absent from the native table and from each draw, despite their verified values exceeding the dust threshold. The draw was below the 10,000-record cap. All 32 winning outpoints came from coinbases. Of 5.649267441664 test BTH in fees, winners received 4.519413953328 and the protocol burned 1.129853488336. Lottery emission and the closing reserve were zero. [Replayed blocks and all winning outpoints](generated/ct-beneficiary-certified.json)

Each of the eight later payments required one approval. The six brief-review payments each retried one excluded submission under the original approval. Two additional payments allowed 15.01 and 30.01 seconds to read the fee. The latter settled seven blocks after its quote. All five closed ledgers and an independently compiled Linux ARM64 reader produced identical draw records. The fixture's miner also owned prior native records. The unit of observation for eligibility is the output.

The replay authenticates the transfer ID and encrypted outputs against the quorum-signed body, then checks each observed output ID directly in the native output table. This distinguishes exclusion from losing a uniform draw. The committee uses a four-of-five threshold. A separate reader verified each submitted wire and used the receiving and change wallets to open the certified outputs. The opened values matched the approved quotes. The production selector uses ages 720 through 10,000 and a minimum of 1,000,000 picocredits. Closing ledger snapshots preserve old native records after spending, and the age filter removes future records at each historical draw. The canonical uniform draw uses unit weight for each qualifying record. [Ledger scan](../../botho/src/ledger/store/validation.rs) · [Confidential settlement](../../botho/src/ledger/store/ct_origin/settlement.rs)

## Measurement details

- The main runs buy at heights 1,024 through 4,938 in six rounds 775 blocks apart. A separate two-round control starts at height 10,725, after the 10,000-block ticket window on the opening funds has elapsed. Native outputs remain in the historical ticket set through their age window after a spend. Awards stay in their owners' balances, can themselves supply tickets after maturity, and are held throughout the purchase schedule.
- Thirty percent of each smaller household's opening records and 70% of each larger household's opening records come from the synthetic 10-million-BTH origin. Other records have the background factor. Each ring has a single origin class. Both payment and change use the background factor. The wallet model takes up to sixteen mature unspent inputs, largest first. Decoy availability, household income, discretionary spending, identity inference and behavior in response to fees require separate data.
- The three pricing arms apply the exact charge kernel with zero holding accrual and a 200-basis-point exit rate. Each adds 0.25 BTH times the larger of two outputs and the input count, plus the surcharge rounded upward to two significant binary bits. The simulator uses integer picocredits through debits, awards, burn and reserve. Every run reconciles both household groups, miner receipts and the fee account.
- The draw uses the node's seed, reward cap, uniform draw, fee split and carryover functions with synthetic parent hashes. The existing funded-ledger adapter rotates candidates in source order and checks that the eligible set fits the 10,000-record cap. The same seeds, funding inventory, buyer schedule and payment IDs are paired across the two eligibility policies. The original funded model and the closed-ledger replay below provide distinct checks. [Funded model](../../botho/tests/common/funded_model.rs) · [Node draw](../../botho/src/consensus/lottery.rs)

## Reproduce the household runs

ARM64 macOS and Linux produced identical raw JSON (SHA-256 `8d2397cb1a56a79734526a7a9c233fff339fa6beddb544038409bc5e4771490a`). From the repository root, run the following with the pinned Rust toolchain and Python 3. The CSV records fee burdens, seed ranges, transfer counts and the fraction of private outpoints named by a payout. Add `--plot /tmp/botho-net-cost.png` to the Python command to recreate the figure with matplotlib.

```sh
BOTHO_HOUSEHOLD_RESULT=/tmp/botho-household-draws.json cargo test --locked --release -p botho --test ct_household_beneficiaries funded_household_draws -- --ignored --exact
python3 scripts/research/ct-economics/beneficiaries.py /tmp/botho-household-draws.json /tmp/botho-household-draws.csv
diff -u docs/research/generated/ct-beneficiary-households.csv /tmp/botho-household-draws.csv
```

## Reproduce the certified draws

The signed `ct-fee-beneficiaries-49b3aa75-20261205` evidence packet contains the closed fixture database, committee, verified quotes and certified payment wires. From a checkout of this PR, unpack the database into a temporary directory and run the ignored offline replay. Here `packet` is the absolute path to the retained packet and `workdir` is a new temporary directory.

```sh
mkdir "$workdir/ledger"
zstd -qdc "$packet/data.mdb.zst" > "$workdir/ledger/data.mdb"
export BOTHO_BENEFICIARY_LEDGER="$workdir/ledger"
export BOTHO_BENEFICIARY_COMMITTEE="$packet/verified/committee.json"
export BOTHO_BENEFICIARY_QUOTES="$packet/verified/quotes.json"
export BOTHO_BENEFICIARY_RESULT="$workdir/draws.json"
cargo test --locked --release -p botho --features ct1 --lib beneficiary_replay::certified_fee_beneficiaries -- --ignored
cmp docs/research/generated/ct-beneficiary-certified.json "$workdir/draws.json"
```

The enrollment study measures household payouts and the number of source transactions that could have supplied a winning ticket. [Private payout enrollment](ct-payout-enrollment.md)
