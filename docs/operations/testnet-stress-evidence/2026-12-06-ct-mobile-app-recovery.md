# Recovery in the packaged mobile wallet

Both release apps recovered the same 47 BTH supplier payment from a private five-validator exercise. Its payer had approved the amount and fee once after 39.3 seconds of review. Validators certified it at height 18,114. This rehearsal started with the existing signed wire and pending receipt. [Payment, committee, block and build hashes](2026-12-06-ct-mobile-app-recovery.json)

| Packaged wallet | Pending after unlock | After checking the receipt service | After process termination and unlock |
|---|---|---|---|
| iPhone 17 simulator, iOS 26.5 | Transaction hash visible, Send form closed | Confirmed, recipient field available | Confirmed, recipient field available |
| Android arm64 emulator, API 36 | Transaction hash visible, Send form closed | Confirmed, recipient field available | Confirmed, recipient field available |

The app started offline on each platform. A driver staged the original journal in Application Support on iOS and the no-backup directory on Android. Android used a disposable staging package followed by installation of the release APK with the same local signing identity. Both drivers restored the public exercise account through the wallet screen. They opened Send, checked the pending hash and entered the URL of a local receipt archive. The archive served the signed merchant snapshot after restoration against its expected committee, tip and state root.

The native client requested the child of the saved parent, then fetched its transaction batch. It checked the quorum certificate, root and signed wire and saved the terminal outcome. The receipt service sees the caller's connection and requested block coordinates. These calls omit the account address, transaction hash and signed payment. The installed binary and JavaScript bundle on iOS and the installed APK on Android matched the tested artifacts. The signed evidence packet contains the installers, six screen captures and public payment proof.

The app tests also cover certified exclusion, an unreadable journal, an unavailable service and an account change during a delayed check. The Rust release test reopens the mainnet-address account, checks that the pending receipt blocks a send, and verifies the supplier certificate independently of the app. [Native regression test](../../../mobile/rust-bridge/tests/ct1_app_recovery.rs) · [Send screen regressions](../../../mobile/app/src/__tests__/payment-recovery.test.js)

The two devices recovered a staged payment. Creating a new confidential payment through the ordinary Send screen, retaining recovery across loss of app data, and qualifying release signing and key storage on physical devices remain open. The earlier native signing rehearsal covered one approval across advancing blocks. [Interrupted payments on five validators](2026-12-06-ct-mobile-recovery.md)
