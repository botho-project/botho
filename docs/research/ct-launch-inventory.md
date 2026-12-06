# Confidential checkout in the opening mining epoch

A 4 BTH purchase at height 210 cost 0.551539607552 BTH in every successful trial. On the same simulated ledger, the miner that earned half the rewards could get a quote in 107 of 128 draws. The miner that earned one reward in twenty could get a quote in 10. A larger inventory gave the wallet more receipts to try when a sampled age window lacked the nineteen other outputs it needed. The fee on a successful payment concealed this difference in access.

| Parent height | Buyer’s share of rewards | Quoted out of 128 | Same fee two blocks later | Mean distinct holders in a quoted ring | Fee for 4 BTH |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 210 | 50% | 107 | 107 | 10.67 | 0.551539607552 BTH |
| 210 | 5% | 10 | 10 | 10.40 | 0.551539607552 BTH |
| 230 | 50% | 128 | 0 | 10.04 | 0.551539607552 BTH |
| 230 | 5% | 128 | 0 | 10.51 | 0.551539607552 BTH |
| 250 | 50% | 128 | 128 | 9.85 | 0.568719476736 BTH |
| 250 | 5% | 128 | 128 | 9.89 | 0.568719476736 BTH |

At height 250 the larger miner held 6,250 BTH and the smaller miner held 650 BTH. Each spent one 50 BTH reward and paid the same 14.22% of the invoice in fees. The larger miner’s average ring represented 9.85 independent holders among 20 outputs under the assumed allocation. In a separate run in which one miner owned all the rewards, the wallet could also quote all 128 times, but every ring represented just that one holder. These counts use the simulated ownership labels. An observer’s ability to identify the actual spender would require a separate measurement.

## Time to review

With one mining reward per block and zero payment outputs, no wallet could form a 20-member ring at the sampled heights 110 and 200. The wallet that owned every reward got its first quotes at height 201, in 10 of 128 trials. A wallet with only the first reward still found just 21 quotes at height 250. Age windows near genesis can extend beyond the oldest available output.

The same ring can also change price while the customer reads. For a fixed ring containing a height-one reward, scanning all parents from 201 through 2,000 found three one-block fee increases, after heights 230, 359 and 1,056. The first increased the fee by 0.017179869184 BTH. Every quoted height-230 ring in the table crossed that step in two blocks. Each quote at height 250 retained the same fee after both two and six blocks. Among the 1,794 possible review parents from 201 through 1,994, a two-block wait crossed a fee step at six parents and a six-block wait crossed one at eighteen. That count holds the height-one ring fixed and assigns equal weight to each starting height.

## Reproduce the draws

The experiment starts with one 50 BTH reward per height. Every reward in the first 17,279 blocks belongs to origin epoch zero. No outputs have been spent. The two buyers in the table share one ledger. The larger miner owns every even block. Ten smaller miners divide the odd blocks in rotation. The 5% buyer owns blocks 1, 21, 41 and so on. The other four inventories cover a sole miner, ten equal miners, a holder of the first reward and a holder of the middle reward. In each single-reward case one other miner owns the remaining rewards.

At ten sampled heights the production wallet selects inputs and ring members for each buyer with seeds 0 through 127. It then reprices each successful ring at the two later heights using the same protocol charge and change calculation. The 17,500 case spends only first-epoch rewards after issuance for that epoch has closed. Every trial starts from its opening inventory. The draws measure quote availability and fee stability. They hold the 20-member privacy rule and the current candidate fee policy fixed. The matched-invoice and award-adoption studies compare pricing rules.

```sh
cargo test --locked --release -p botho-wallet --features ct1-wallet --lib discovery::launch_sim -- --ignored --nocapture
```

The recorded rows include the quote count, fee range, number retaining the original fee, sum of distinct holders and sum of the largest holder’s member count. Divide the last two columns by successful quotes for the corresponding per-ring means. [All 7,680 draws summarized by inventory and height](../operations/testnet-stress-evidence/2026-12-06-ct-mobile-launch-inventory.json)
