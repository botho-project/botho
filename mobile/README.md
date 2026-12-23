# Botho Mobile Wallet

Mobile wallet for Botho cryptocurrency with post-quantum cryptography support.

## Architecture

```
mobile/
├── FRAMEWORK_DECISION.md    # Framework selection rationale
├── MOBILE_BACKUP_DESIGN.md  # Wallet backup/restore design
├── MATRIX_PAYMENTS_DESIGN.md # Matrix chat and private payments proposal
├── NATIVE_INTEGRATION.md    # Native module integration notes
├── rust-bridge/             # Rust FFI crate (UniFFI bindings)
│   ├── Cargo.toml
│   ├── build.rs
│   ├── uniffi.toml
│   ├── src/
│   │   ├── lib.rs           # Rust implementation
│   │   ├── botho_mobile.udl # UniFFI interface definition
│   │   ├── ct1_history.rs   # CT1 receipt archive verification
│   │   ├── rpc.rs           # JSON-RPC client helpers
│   │   ├── wallet_ops.rs    # Wallet key, sync, and signing operations
│   │   └── bin/
│   └── tests/
└── app/                     # React Native app (Expo)
    ├── app/                 # Expo Router screens
    ├── src/
    │   ├── config/          # Network identity / trust config
    │   ├── native/          # Native module bridges
    │   ├── store/           # Zustand state management
    │   └── types/           # TypeScript types
    ├── ios/                 # iOS native code (after prebuild)
    ├── android/             # Android native code (after prebuild)
    └── package.json
```

## Design Documents

- [Framework selection](FRAMEWORK_DECISION.md): React Native and Rust/UniFFI rationale.
- [Wallet backup and recovery](MOBILE_BACKUP_DESIGN.md): proposed recovery UX and prerequisites.
- [Matrix chat and private payments](MATRIX_PAYMENTS_DESIGN.md): existing Matrix identities, segmented payment contexts, and a combined mobile experience with separate server systems.
- [Native integration](NATIVE_INTEGRATION.md): current bridge status and remaining device work.

## Getting Started

### Prerequisites

- Node.js 22 (CI pins `node-version: 22`)
- pnpm 11
- Rust installed with rustup, which selects the nightly in the repository’s [rust-toolchain](../rust-toolchain).
- Xcode 15+ (for iOS)
- iOS Simulator or device

### Development Setup

```bash
# Install dependencies
cd mobile/app
pnpm install

# Build Rust bindings (first time)
cd ../rust-bridge
cargo build --target aarch64-apple-ios-sim --release

# Generate UniFFI bindings
cargo run --features=uniffi/cli -- generate \
  --library target/aarch64-apple-ios-sim/release/libbotho_mobile.a \
  --language swift \
  --out-dir ../app/ios/Generated

# Start development server
cd ../app
pnpm start
```

### Running on iOS Simulator

```bash
cd mobile/app
pnpm ios
```

## Checks

CI (`.github/workflows/mobile-ci.yml`) gates changes under `mobile/app/**` with
typecheck, jest, and an Expo SDK version-alignment check. Run the same checks
locally before pushing:

```bash
cd mobile/app
pnpm install
pnpm typecheck
pnpm test
npx expo-doctor
```

## Security Model

### Key Protection

- **Mnemonic never leaves Rust memory**: All cryptographic operations happen in Rust
- **Zeroization on drop**: Keys are securely wiped when wallet locks
- **Session timeout**: 15-minute auto-lock for inactivity

### iOS Keychain

- `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`: No iCloud backup
- Biometric protection (Face ID / Touch ID)
- Hardware-backed encryption (Secure Enclave where available)

### Android Keystore

The same `expo-secure-store`-backed storage layer (`app/src/native/keychain.ts`)
runs on Android with no per-platform caller branching — parity with the iOS path:

- **Android Keystore + `EncryptedSharedPreferences`**: the encrypted wallet blob
  is stored in `EncryptedSharedPreferences`, encrypted with an Android
  Keystore-held AES key. Analogous to iOS's `WHEN_UNLOCKED_THIS_DEVICE_ONLY`,
  Keystore-backed data is excluded from Android Auto Backup by default, so the
  wallet is not synced to the cloud.
- **Biometric / device-credential protection**: `requireAuthentication: true`
  routes reads/writes through Android's `BiometricPrompt` and creates the
  Keystore key with `setUserAuthenticationRequired(true)`. This requires the
  device to have a biometric or device credential (PIN/pattern/passcode)
  enrolled — on a device with "Swipe"/"None" screen lock, `keychain.ts` throws a
  typed `SecureStoreUnavailableError` prompting the user to set up a screen lock,
  rather than silently downgrading to unauthenticated storage.
- **Hardware backing is device-dependent**: whether the Keystore key lands in a
  hardware-backed **StrongBox** / TEE keymaster vs. a software keystore depends
  on the device's hardware. There is no public `expo-secure-store` API to *force*
  StrongBox, so the app does **not** enforce it — this is a known platform
  variance, not a guarantee. (Note: `keychainAccessible` in `SECURE_OPTIONS` is
  iOS-only and is silently ignored by `expo-secure-store` on Android.)

### Network Security

- Certificate pinning for RPC connections
- TLS 1.3 required

## Framework Decision

See [FRAMEWORK_DECISION.md](./FRAMEWORK_DECISION.md) for detailed rationale on choosing React Native with UniFFI.

**Summary**: React Native provides the best balance of:
- Mature Rust FFI (UniFFI from Mozilla)
- Large ecosystem for wallet features
- Team expertise alignment (existing TypeScript stack)
- Cross-platform support (iOS + Android)

## Related

- [Desktop Wallet](../web/packages/desktop/) - Tauri-based desktop wallet
- [botho-wallet](../botho-wallet/) - Core wallet library
- [account-keys](../account-keys/) - Key derivation and management
