# Recovering a confidential payment after a mobile app is killed

A native iOS simulator app and a native Android emulator app each made two 4 BTH payment attempts on the same five-validator private testnet. After one approval and a 31–34 second fee review, the driver killed the app before relay or immediately after validator admission. A new process opened the same app-private journal, observed the pending attempt and blocked a fresh review. It polled the original parent through the native wallet RPC client, then displayed the certified outcome. [Per-payment evidence](2026-12-06-ct-mobile-recovery.json)

| App | Time of termination | Review seconds | Relay submissions | Certified height | Result |
|---|---|---:|---:|---:|---|
| iOS | Before relay | 31.2 | 0 | 95 | Excluded |
| iOS | After admission | 31.3 | 1 | 97 | Confirmed |
| Android | Before relay | 33.3 | 0 | 99 | Excluded |
| Android | After admission | 33.3 | 1 | 101 | Confirmed |

Each transaction spent one 50 BTH test reward. A separate native reader opened the 4 BTH recipient output and 45.465640261632 BTH change, and reproduced the displayed 0.534359738368 BTH fee. That fee is 13.36% of the invoice and would exceed the 10% ceiling used in the household simulations. All five validators returned the same header for each decision. The reader verified the original signed wire and full batch against the certified child. Both confirmed attempts had exactly one relay submission. Both excluded attempts had zero.

The Swift app used Application Support. The Kotlin app used its private no-backup directory. The driver used SIGKILL on the iOS app process and Android's force-stop operation on the Kotlin app. Both harnesses reopened the public training identity in the new process. The Android driver tapped the visible approval button through UI Automator. The iOS driver dispatched the button's touch action after the review interval. The two harnesses received locally prepared funding data, and the driver made the initial relay submission. Each restarted app fetched its own decision and batch.

## Native wallet behavior

Open the wallet with `with_ct1_journal` using the same permanent app-private directory and trusted committee configuration on every launch. All three candidate signing paths check the last payment under a file lock and publish the wire, account receipt and committee configuration before returning bytes. A pending attempt blocks a fresh signature. A review prepared in another handle goes stale if the saved payment changes. A completed recovery replaces the pending wire with its terminal public receipt.

After unlocking, call `latest_ct1_payment` and poll `refresh_ct1_payment` for a pending transaction at the configured confidential wallet RPC. The client requests only the committee and block coordinates. An incomplete page, RPC error or invalid certificate leaves the receipt pending. The ordinary mobile bridge build can read and verify existing attempts. An in-memory wallet constructed with `new` retains its original session-scoped behavior. The shipping app still needs to wire the durable constructor and recovery into its unlock and send screens. Physical-device keychain unlock, loss of app data and mainnet economics require separate evidence.
