# Mobile wallet native integration

The iOS and Android apps register the Expo module `BothoWallet` from
`app/modules/botho-wallet/`. Each module holds one Rust
`MobileWallet` for the current session. The TypeScript adapter in
`app/src/native/walletModule.ts` converts decimal amount strings to and from
`bigint`. The protocol 10 send screen checks a quoted fee against the approved maximum
and asks the customer to approve an increase.

## Select the release network

Set `BOTHO_MOBILE_NETWORK=mainnet` when building the iOS XCFramework or the
Android app. Omitting the variable builds for testnet. The native binary
reports its network to Expo. The receive screen, address parser and node
enrollment use that value. For protocol 10, a mainnet install starts offline. Open the node
picker, enter the operator's RPC URL, verify its identity, then select it.
The app keeps each network's node choices and wallet storage separate.

## Build and use confidential checkout

Set `BOTHO_CT_MOBILE_PROFILE` to the absolute path of a JSON file when
building the Rust libraries for both platforms. Its `rpc` field is the
HTTPS URL of the confidential wallet service. For an isolated rehearsal,
it can be a bare loopback socket address such as `127.0.0.1:7400`.
Its `committee` field is the public committee JSON object for the selected
network. Both values are bundled into the app. Omit the profile to build
the protocol 10 Send form with support for checking saved receipts.

Unlock the wallet, open **Send**, enter the recipient and amount, then tap
**Review payment**. The phone scans the public history for funds and selects
ring members locally. Check the address, amount, fee, total and change. Tap
**Approve and send** once. If blocks have advanced, the signer checks the
certified descendants, the selected inputs and the original terms. A changed
price or expired review requires a new review. A signed payment with an
unresolved outcome appears as **pending** and can be checked after restart.

## Recover an interrupted confidential payment

After unlock, Home and Send look for the last signed confidential attempt for
this account and network. The native bridge uses Application Support on iOS
and the app's no-backup directory on Android. Returning to either screen reads
the account's journal again. A pending or unreadable receipt blocks the payment
form. The native sender also checks for an unresolved receipt.

For a pending attempt, check the selected node or enter the operator's exact
confidential receipt service URL and tap **Check again**. A standalone
`botho-ct1-ledger serve-receipts` accepts a POST at its root. The request
includes the original committee and block coordinates. The phone verifies the
certified child and transaction batch before recording **confirmed** or
**excluded**. An unavailable service leaves the signed attempt pending.
The archive URL applies to this check and does not enroll a wallet node.

A build with a confidential checkout profile checks the bundled receipt
endpoint on unlock. The recorded committee still authenticates the result.

## Run on iOS

Use full Xcode with a simulator runtime, CocoaPods, pnpm and the repository's
pinned Rust toolchain. On an Apple Silicon Mac, run the following from the
repository root.

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
pnpm --dir mobile/app install --frozen-lockfile
pnpm --dir mobile/app ios
```

On an Intel Mac, install `x86_64-apple-ios` for the simulator and
`aarch64-apple-ios` for the device. The build script packages both libraries
and the C module headers into a local XCFramework. Expo prebuild discovers the
module under `app/modules/`. CocoaPods selects the library for the build
destination. A physical device build also needs the project's signing identity.
Expo Go supports layout work. Wallet operations require the native app.

## Refresh mobile bindings

After editing an exported Rust interface or its documentation, run
`python3 mobile/scripts/wallet-bindings.py` on macOS or Linux. The script
generates the Swift wrapper, header, module map and Kotlin wrapper from the
same compiled library. Run it with `--check` to verify the committed files.
Both apps validate the interface checksums when they open the wallet.

## Verify testnet payments

1. Select a protocol-10 testnet node with a funded faucet and record its identity.
2. Create two wallets. Lock and restore the sender and verify its v2 address.
3. Request a grant and wait for the sender's confirmed balance.
4. Send to the recipient's `tbotho://2/…` address with an explicit fee cap.
5. Check the exact credit, transaction hash and creating block in the recipient's
   history. Look up the transaction on the node and check the paid fee against
   the cap. The receive history also retains grants after they have been spent.

The history screen recovers owned outputs from the chain, including change
returned to the default address. Protocol 10 outgoing history and encrypted
backup of confidential receipts remain open. The backup design
describes the additional key storage and bridge methods. [Mobile backup design](MOBILE_BACKUP_DESIGN.md)

## Run on Android

Use JDK 17 with Android Studio, the Android SDK and the NDK version declared by the
app's React Native version. Add the Rust Android targets and cargo-ndk to the
toolchain that Gradle will use. From the repository root run

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
cargo install --locked --version 4.1.2 cargo-ndk
pnpm --dir mobile/app install --frozen-lockfile
pnpm --dir mobile/app android
```

Gradle builds the wallet shared library for each ABI in
`reactNativeArchitectures` and packages the Android JNA runtime with the app.
An emulator-specific release build can select one ABI, for example
`./gradlew :app:assembleRelease -PreactNativeArchitectures=arm64-v8a` from
`mobile/app/android/` after Expo prebuild. Run the payment checks above with
the native app installed on the test device.
