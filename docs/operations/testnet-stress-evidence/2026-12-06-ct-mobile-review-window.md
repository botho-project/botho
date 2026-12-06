# Android fee review across a certified block

In the earlier private checkout, the Android buyer reviewed 0.551539607552 BTH for 44 seconds. By the time they approved, the required fee was 0.568719476736 BTH. The candidate now projects where the exact fee and change for the selected inputs will first change. The Send screen displays that projection before the customer approves. [Original checkout and settlement](2026-12-06-ct-mobile-checkout.md)

We restored the original closing snapshot and replayed all 240 certified blocks on a disposable ledger. The Android release APK queried separate copies of that ledger through an ordinary wallet RPC endpoint. A loopback proxy selected which archived parent the app saw. An arm64 Android emulator ran the installed APK on the same Mac as the replica. The installed and built APKs had the same SHA-256, `6dc292629937dc9161b8b5947d696e3cb63814e1409d8fd4eb96c0dedf7a36a5`.

| What the installed app did | Observed result |
| --- | --- |
| Reviewed a 4 BTH invoice at parent 230 | Displayed 0.551539607552 BTH and projected a change to 0.568719476736 BTH at spend height 232. The operator canceled this exploratory review. |
| Opened a new checkout at parent 231 | Displayed 0.568719476736 BTH, 45.431280523264 BTH in change and the same fee projected through spend height 239. |
| Left the fee on screen for 44.01 seconds | The proxy advanced to parent 232. One approval produced one signed submission. The restored validator admitted it and the app displayed the pending hash. |
| Restarted and unlocked at parent 233 | The app verified the original empty certified block, displayed the same hash as excluded and made no further submission. |

The admitted transaction ID was `92112a49b968a8afcd5fe94274ecf62ca54bca0c76c4cb29bab791fdaf2379b6`. Independent macOS and Ubuntu arm64 readers verified the submitted proof and opened the 4 BTH recipient output and 45.431280523264 BTH change output. Block 233 had already been certified in the original rehearsal. This experiment therefore measures admission and recovery from certified exclusion. The earlier private checkout supplies the evidence for payments included in a quorum-certified block. The replay operator chose when the stable-price checkout began. Automatic waiting, authorization of a maximum fee, and physical-device delivery remain open.

## What the wallet projects

The signer keeps the selected ring records and amounts locally. For each of the eight possible spend heights it recomputes the exact fee and change using integer issuance and the ordinary payment allocation. The validator supplies the network’s cumulative mining issuance in the same committed read as the parent’s funding records. A closed origin keeps its final issuance. Older nodes can still support a projection using the first epoch’s issuance or the scheduled halving reward. During an open tail-emission epoch an older node can supply too little information for the next price. In that case the wallet shows the shorter interval it can calculate.

The projection conveys no additional signing authority. A funding limit of 0.568719476736 BTH allowed preparation at both prices, but an authorization at the original price still refused to sign at the higher price. A funding limit one picocredit below the later fee rejected that quote. For a payment spending the exact available balance, the one-output quote became unfundable on the next parent.

The native tests used the original declined Android review’s complete 20-member reward ring. All its outputs carried 50 BTH and belonged to the public training customer. We used the first owned position for the fixed-ring tests. The installed app separately selected its own funding. Four overlapping eight-height projections matched 32 fresh preparations on the archived parents, including exact change. Tests also covered spending two returning receipts, epoch closure, the halving transition and an open tail epoch. Signed native transactions prepared on macOS and offline Ubuntu arm64 were each admitted on a separate copy at parent 232. Both environments ran on the same host.

```sh
cargo test --locked --release -p botho-mobile --no-default-features --features mainnet,ct1-payment --test ct1_review_window
```

The test fixture contains public funding records, the local committee and ten child certificates. The signed operator packet also retains the installed APK, the four review and recovery screens, submitted transactions, the proof of exclusion, verification logs and the archived parent states.
