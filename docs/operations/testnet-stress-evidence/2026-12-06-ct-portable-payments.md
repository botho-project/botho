# Confidential payment signing on Chromium, iOS and Android

A private five-validator testnet finalized three 4 BTH payments. Each payer
reviewed a fee of **0.525769803776 BTH** and change of **45.474230196224 BTH**
before approving once. A native reader verified the committee certificate, the
transaction's inclusion and spend proofs, and decrypted the recipient and
change outputs. Each transaction spent a distinct mature 50 BTH mining reward
in a ring of 20. All five replicas agreed at height 45.

| Client running the signing library | Review interval | Reviewed parent height | Certified payment height |
|---|---:|---:|---:|
| Chromium 158, release WebAssembly | 31.92 s | 35 | 36 |
| Swift, iOS 26.5 ARM64 simulator | 31.15 s | 39 | 40 |
| Kotlin, Android ARM64 emulator | 33.13 s | 43 | 44 |

The interfaces were rehearsal applications using the exported wallet APIs.
Each showed the recipient, amount, fee and change. The Chromium interval runs
from rendering through completion of the approval click and signature. The
mobile intervals end at the button action. The producer paused while the
payer read the screen. A nonproducing validator accepted the signed bytes
and relayed them to the committee. A second Android signature on the iOS
input was verified offline as a control and stayed off the network.

Chromium also signed two archived payments from a private mainnet-genesis
rehearsal, spending encrypted receipts. For a 1 BTH purchase, the wallet
matched the CLI's 0.506442450944 BTH quote on two receipts and its
0.603079215104 BTH quote on one receipt. A native reader verified both new
signatures and decrypted both outputs of each transfer. The original
payments had already spent those inputs.

## Wallet integration

The opt-in `ct1-payment` feature uses the same funding checks, output builder
and prover as the CLI. The wallet supplies a trusted parent hash and height,
committee digest, network, recipient, amount and locally selected rings. Only
public ring members are needed for the validator's funding response. Keep the
real outpoint and mnemonic on the device. Amounts and the optional fee ceiling
cross the application boundary as decimal strings in picocredits.

Web callers use `prepareCt1Payment`, read `terms()`, and invoke `approve()`
once or discard the handle with `free()`. The mobile bindings use the unlocked
wallet's network. Preparation returns terms and an opaque approval ID. A new
preparation or a wallet lock discards the previous one. Approval consumes the
matching ID and returns the bytes to submit at the reviewed parent.

The proof covers one parent. The ordinary web and mobile checkout screens
still need local ring discovery, certified parent advancement during review,
and recovery of an interrupted submission. The mobile network used here is
testnet. The three fee quotes use the candidate schedule and equal 13.14% of
each 4 BTH payment. A 10% ceiling would decline all three. These observations
cover one funding shape, with no comparison of household wealth.

## Reproduce the checks

The mobile regression covers replacement, cancellation, lock and concurrent
approval. The WebAssembly regression exercises rewards and returning receipts,
review lifetime, fee ceilings and network and chain pins. The native regression
reads all three archived certificates and bodies. The test identities are
public BIP39 fixtures.

```sh
cargo test --locked -p botho-mobile --features ct1-payment --test ct1_payment
cargo test --locked -p botho-wallet --features ct1-wallet --test ct1_settlement
cd web/packages/wasm-signer
npm run build:wasm:ct1-payment
npm run test:ct1-payment
```

[Reviewed payments and certified batches](../../../botho-wallet/tests/fixtures/ct1-portable) ·
[Native settlement verification](../../../botho-wallet/tests/ct1_settlement.rs)
