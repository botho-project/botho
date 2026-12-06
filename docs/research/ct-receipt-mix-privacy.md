# What public fees reveal when wallets split their balances

An existing ordinary-wallet trial recorded 640 uncapped quotes for 100 BTH and **1,000 BTH** wallets. We replayed the public fee and input count on a common five-invoice menu, using four receipt arrangements and eight ring-selection seeds. The four arrangements were one principal, ten equal receipts, all receipts worth 10 BTH, and a reserve alongside ten 0.8 BTH receipts. The equal mixture assigns the same frequency to each arrangement for both balances. Each traffic setting has its own observer. The observer trains on the even-numbered seeds and tests on the odd seeds, then swaps them so every payment is tested once. A frequency classifier and a classifier that also uses the nearest fee for an unfamiliar signal produced the same scores. Exact ties predict the smaller balance. This is a synthetic portfolio comparison with installed prices. [Underlying wallet quotes](ct-wallet-fee-limits.md) · [All inventory and traffic results](generated/ct-receipt-mix-privacy.csv)

| With three background payments per block | No fee ceiling | Ceiling of 10% of invoice |
| --- | ---: | ---: |
| Equal mixture, observer’s balanced accuracy | 73.44% | 69.07% |
| Equal mixture, offers completed by both balances | 160/160 | 56/160 |
| Mean fees on those common purchases, smaller / larger | 0.841 / 2.726 BTH | 0.994 / 1.973 BTH |
| Mean fee as basis points of opening balance, smaller / larger | 84.09 / 27.26 | 99.37 / 19.73 |
| Both use 10 BTH receipts, observer’s balanced accuracy | 50.00% | 58.77% |

The ceiling changed which invoices could be paid. In the equal mixture the 100 BTH wallet completed 71 of 160 offers and the 1,000 BTH wallet completed 61. Only 56 were common to both. On the common purchases for two wallets holding only 10 BTH receipts, public fees and input counts matched in **every** case. Their mean fee was the same in BTH, so the smaller wallet paid ten times as much relative to its opening balance. The above-chance score with a ceiling comes from observing different sets of completed purchases.

For a balance-blind return of the same amount per common checkout, we also computed the smallest credit that would give the smaller wallet an equal or lower average net fee per opening BTH while keeping both net bills nonnegative. With equal 10 BTH receipts this requires refunding **100%** of the pair’s fees. The recorded native award fraction was about **80%**. The equal mixture needed 35.41% of common fees without a ceiling, or 59.66% with one. This comparison grants both wallets free, fully usable returns and uses only the fees from those matched purchases. Cross-subsidies, original award recipients and delivery costs change the budget. The earlier 100 and 200 BTH diary study priced the cost of delivering periodic returns. [Delivery-only calculations](ct-return-spending.md) [Matched fee and credit calculations](generated/ct-receipt-mix-privacy.csv)

Changing the amount of a visible charge can preserve its identifying information. We repriced the same 160 uncapped payment pairs at three background payments per block, holding the wallet’s selected inputs and the 0.25 BTH size unit fixed. Quartering the origin surcharge reduced its cost but left all public signals distinguishable to the same degree. Rounding it down to one of six coarser units let us test what happens when different charges collapse to one value.

| Public origin surcharge | Balanced accuracy | Gross fee in basis points of opening, smaller / larger | Minimum common fees redirected to reach equal net burden |
| --- | ---: | ---: | ---: |
| Installed | 73.44% | 84.09 / 27.26 | 35.41% |
| One quarter of the installed surcharge | 73.44% | 66.02 / 10.94 | 69.78% |
| Rounded down to whole BTH | 73.44% | 60.00 / 24.25 | 26.26% |
| Size fee alone | 55.00% | 60.00 / 5.50 | No feasible equal credit |

With whole-BTH rounding the wallets produced 69 identical public signals on matched purchases, up from 48 at the installed price. The remaining signal frequencies still gave the observer the same overall score. Rounding in 8 BTH increments removed the origin charge on every observed payment and produced the size-only result. The smaller group then paid **0.60 BTH** per purchase on average and the larger group paid **0.55 BTH**, even before dividing by opening balances. An equal credit large enough to bring the smaller group to parity would make the larger group’s average bill negative. These are fixed-input sensitivities. A wallet that changed how it selected or combined receipts in response to a revised tariff could produce different results. [Every tested price, traffic setting and inventory](generated/ct-receipt-mix-privacy.csv)

## Reproduce

The following commands read the retained wallet quotes and fee-award budget. The ordinary wallet trial’s reproduction command and original inputs are in the [fee-ceiling study](ct-wallet-fee-limits.md).

```sh
python3 scripts/research/ct-economics/test_receipt_mix_privacy.py
python3 scripts/research/ct-economics/receipt_mix_privacy.py --check
```
