# One fee review across a certified block

Chromium, an iOS simulator and an Android emulator each finalized a distinct 4 BTH payment on a five-validator private testnet. Each application displayed a fee of 0.525769803776 BTH and change of 45.474230196224 BTH. While those terms were on screen, the producer advanced the chain by one block. One approval then signed a payment at the new parent. The independent native reader verified the certificate, found the payment in the certified batch, checked the proof and opened both the recipient's output and the payer's change.

| Application | Time to approve | Reviewed parent height | Signing parent height | Certified inclusion height | Transaction |
|---|---:|---:|---:|---:|---|
| Chromium with release WebAssembly | 38.81 s | 35 | 36 | 37 | `bdc1226a271069c2732297df32b2f21019a240a63369dca7274a5ead29bbc99c` |
| Swift with the native mobile bridge | 34.89 s | 38 | 39 | 40 | `960ee4c2018f92a72fe0ad0bda289e5988ba02abaa7d1b61cec8182c021900f5` |
| Kotlin with the native mobile bridge | 37.98 s | 41 | 42 | 43 | `f1c9806630044681d88ab0e1b0d3a7edaffc831812597f8f965b99b369f26523` |

All five validators reached the same subsequent tip after each payment. The three transactions had different spend markers. The harness used a separate mature test reward each time and held block production briefly at the new parent for submission. The application drivers exercised the wallet libraries with public training identities and locally supplied rings. The ordinary checkout screens still need ring discovery, committee provisioning and recovery after an interrupted submission. This run covers a block arriving during review. A separate Chromium trial left mining on throughout. While the customer read the same fee for 31.08 seconds, the tip advanced from height 45 to 50. The receiving validator accepted the signature at parent 50. All five validators then agreed on block 51 with an empty confidential batch. An independent reader verified the signed payment and certified its exclusion. The one-shot portable signer could report admission but could not retry after this decision. Checkout must track certified inclusion to report delivery.

## Wallet contract

For an ordinary review the CLI and portable signer allow eight possible inclusion heights beginning with the next block. The terms include the last permitted inclusion height. The prepared handle can sign its original body or consume a fresh local preparation at a certified descendant. The network, pinned committee, recipient, amount, fee, change destination and amount, real inputs, rings and funding-record commitments must match. Each step from the displayed parent needs a finalized decision signed by the pinned committee. A missing decision, a different fee or a parent outside the window ends the attempt before signing. Both preparations are consumed. The mobile session also checks the original approval ID.

Supply each complete `wallet_getDecisionProof` JSON-RPC response as text to `approveAt` or `approveCt1PaymentAt`. During the first browser trial, parsing a response to JavaScript numbers and serializing it again rounded a 64-bit block nonce. The certificate check refused the altered header. The passing trial began with a fresh review and passed the raw text into Rust. The release WebAssembly test uses the original signed nonce 144115188075855873 and checks both paths. Only the public ring outpoints are needed by the funding RPC. Real input selections and the recovery phrase stay in the wallet.

The following commands replay the portable wallet regressions and the native certificate and CLI checks. The live committee, individually signed payments and device harnesses are retained separately.

```sh
cargo test --release --locked -p bth-ct-certificate
cargo test --release --locked -p botho-wallet --features ct1-wallet --bin botho-wallet ct1_send::approval
cargo test --release --locked -p botho-mobile --features ct1-payment --test ct1_payment
npm --prefix web/packages/wasm-signer run build:wasm:ct1-payment
npm --prefix web/packages/wasm-signer run test:ct1-payment
```
