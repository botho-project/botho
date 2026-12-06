# Confidential checkout in the release mobile apps

Source `a3046f4edf99019a91eee2903177fef37f34824f` adds local funding selection and certified payment submission to the profiled mobile Send screen. Both release apps paid a new recipient and verified the saved receipt after process termination and unlock. The Android exercise also crossed a fee increase that required a second approval for the same invoice.

| Release app | Amount | Reviewed fee | Time with fee visible | Reviewed / signed / included block | Approvals for this review | Submitted wires |
| --- | ---: | ---: | ---: | --- | ---: | ---: |
| Android, first review | 4 BTH | 0.551539607552 BTH | 44.0 s | 230 / — / — | 1 | 0 |
| Android, second review | 4 BTH | 0.568719476736 BTH | 42.4 s | 232 / 234 / 235 | 1 | 1 |
| iOS | 3 BTH | 0.568719476736 BTH | 42.0 s | 236 / 238 / 239 | 1 | 1 |

The first Android approval arrived at height 232. The new exact fee was 0.568719476736 BTH. The signer refused the changed terms and sent no wire. The buyer reviewed the new fee and approved the same 4 BTH invoice a second time. The app signed once for that invoice and returned 45.431280523264 BTH in change. The iOS sale returned 46.431280523264 BTH in change.

## Verification

The two transfers ran on a mainnet-format chain with a private 4-of-5 committee on one Apple Silicon host. An Android arm64 emulator and an iPhone simulator ran release builds whose installed bytes matched the APK and iOS executable and JavaScript bundle. The drivers entered the receiving address and amount, tapped **Review payment**, and held the price screen open as the committee advanced. The receiving address was a 4,380-character public test address. Each tap on **Approve and send** was recorded separately.

For both payments, the committee included the wallet’s exact wire in the first child of its signed parent. Each of five validators returned a matching certified header. The macOS and Linux readers verified the full transaction, the certificate and batch from each replica, the recipient output and the sender’s change. Each app showed the confirmed hash again after restart and unlock. A fresh archive restored the closing snapshot at height 240.

At height 110 the Android wallet scanned the chain and could not assemble a ring from the available rewards. The launch-inventory experiment repeats the public-history shape using the production selector. Concentrating the rewards in fewer hands changed both access to a quote and the number of distinct owners represented in the rings. [Opening inventory and fee results](../../research/ct-launch-inventory.md)

The isolated run used one mining wallet to fund the sales. It establishes local delivery and recovery for these payments. The price-change case remains an open one-approval launch requirement. Physical-device qualification, a geographically distributed committee, and the mixed-input economic policy also remain open. [Machine-readable results](2026-12-06-ct-mobile-checkout.json)
