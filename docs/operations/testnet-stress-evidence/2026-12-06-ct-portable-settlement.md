# One approval through certified payment settlement

Four distinct 4 BTH payments settled on a continuously mined, five-validator private testnet. Each needed one customer approval and two signed attempts. In each case the wallet verified that the first attempt had been excluded before signing again. A fifth checkout stopped before its first signature when the fee rose during review. The previous one-shot browser signer supplies the comparison at height 45. [Payment IDs, fees and certified blocks](2026-12-06-ct-portable-settlement.json) · [Earlier single-block trials](2026-12-06-ct-portable-review.md)

| Application and trial | Display height | Review time | First attempt | Next attempt | Displayed fee (BTH) |
|---|---:|---:|---|---|---:|
| Chromium, earlier one-shot signer | 45 | 31.08 s | Accepted at 50, excluded in 51 | None | 0.525769803776 |
| Chromium | 53 | 31.05 s | Accepted at 58, excluded in 59 | Signed at 59, included in 60 | 0.525769803776 |
| Chromium, deliberately delayed submission | 60 | 18.04 s | Signed at 63, relay reported parent changed, excluded in 64 | Signed at 64, included in 65 | 0.525769803776 |
| Swift, iOS simulator | 66 | 31.17 s | Accepted at 71, excluded in 72 | Signed at 72, included in 73 | 0.525769803776 |
| Kotlin, Android emulator | 73 | 33.47 s | Fee changed at 79, no signature | None | 0.525769803776 |
| Kotlin, Android emulator, separate new payment | 80 | 33.27 s | Accepted at 84, excluded in 85 | Signed at 85, included in 86 | 0.534359738368 |

Each settled payment used a separate mature test reward. The independent native reader checked both signed transfers for each payment, opened the 4 BTH recipient output and the exact change, and verified the certificate and the complete transfer batch at the single eligible child of each attempt. Both signatures spent the same input within a payment, and all four payments had distinct spend markers. All five validators agreed on the inclusion block for each payment.

## Fee review

At height 79 the fee for the original Android payment was 0.534359738368 BTH, an increase of 0.008589934592 BTH. The Android signer preserved the original exact fee and change. A fresh order from a different reward at height 80 displayed the higher price before approval.

The release WebAssembly wallet requoted one mature 50 BTH training reward and a 4 BTH purchase at 280 equally weighted starting heights from 35 through 314. Issuance increased by 50 BTH per block. Across a six-block review the price rose at 18 starts (6.43%) and stayed equal at 262. A one-block review crossed a higher fee at 3 starts, five blocks at 15, and seven blocks at 21. The largest increase was 0.017179869184 BTH. Swapping the issuance at heights 73 and 79 while holding the other quote inputs fixed swapped the prices. An independent native calculation reproduced all four window counts and both swapped prices. These frequencies describe one reward, ring and early issuance schedule. Forecasting mainnet checkout needs representative funding histories and review times.

```sh
npm --prefix web/packages/wasm-signer run build:wasm:ct1-payment
node web/packages/wasm-signer/test/ct1-review-window.mjs
```

## Wallet integration

On confirmation of the displayed terms, consume the prepared WebAssembly payment with `authorize()` or call the mobile wallet's `authorize_ct1_payment`. For each attempt, refresh the same local funding selection and pass the raw JSON-RPC decisions since the original review to `signAt` or `sign_ct1_attempt`. The approval expires after the original eight inclusion heights. Save the wire and its parent before submitting. An acknowledgment, network timeout or changed parent leaves that attempt pending.

Fetch the certified child of that exact parent and every page of its transfer batch. Pass the raw decision and complete bytes to `settle` or `settle_ct1_attempt`. A verified inclusion completes checkout. A verified exclusion allows another attempt on a certified descendant within the original terms and lifetime. An incomplete or inconsistent proof leaves the attempt pending.

The trials used release bindings and small application drivers with a provisioned committee and locally supplied rings. The approval lives in memory. The production checkout still needs to retain attempts across app restarts and wallet locks, reconcile them before another payment, discover funding rings, and present certified settlement to the customer. The observed Android fee change remains a separate checkout policy decision.
