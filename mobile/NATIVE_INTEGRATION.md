# Mobile wallet native integration

The React Native app loads the local Expo module in `app/modules/botho-wallet/`.
Each platform holds one UniFFI `MobileWallet` for the unlocked session. The
module passes amounts and fees to JavaScript as decimal strings. When Rust
returns `FeeAboveApproved`, the send screen displays the previous ceiling,
required fee, recipient and payment amount. Approving retries that payment
with the displayed ceiling. Cancelling returns to the form.

## iOS

From the repository root on an Apple Silicon Mac with Xcode and CocoaPods, run

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
pnpm --dir mobile/app install --frozen-lockfile
pnpm --dir mobile/app ios
```

The build creates a device and simulator XCFramework, then runs Expo. Intel Macs
use the `x86_64-apple-ios` simulator target. A physical device requires a
provisioning profile for the app.

## Android

Install JDK 17, the Android SDK and the NDK version selected by React Native.
With those tools on the build path, run

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
cargo install --locked --version 4.1.2 cargo-ndk
pnpm --dir mobile/app install --frozen-lockfile
pnpm --dir mobile/app android
```

Gradle builds the wallet library for each requested ABI and packages JNA with
the app. Use a development or release build that includes the native module.

## Refresh the bindings

The exported Rust implementation defines the UniFFI interface. The checked-in
UDL describes that interface. From the repository root on macOS, regenerate
both languages from the same default-feature library.

```sh
cargo build --locked -p botho-mobile --lib --bin uniffi-bindgen
target_dir=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
module=mobile/app/modules/botho-wallet
for language in swift kotlin; do
  case "$language" in
    swift) output="$module/ios/Generated" ;;
    kotlin) output="$module/android/src/main/java" ;;
  esac
  "$target_dir/debug/uniffi-bindgen" generate --library "$target_dir/debug/libbotho_mobile.dylib" \
    --language "$language" --no-format --out-dir "$output"
done
perl -pi -e 's/[ \t]+$//' "$module"/ios/Generated/*.swift "$module"/ios/Generated/*.h \
  "$module/android/src/main/java/uniffi/botho_mobile/botho_mobile.kt"
```

Use `libbotho_mobile.so` as the host library on Linux.
