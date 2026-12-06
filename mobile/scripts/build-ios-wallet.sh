#!/usr/bin/env bash
# Build the native wallet slices consumed by the local Expo module.
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo"
export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-16.4}"
target_dir=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
case "$(uname -m)" in
  arm64) simulator=aarch64-apple-ios-sim ;;
  x86_64) simulator=x86_64-apple-ios ;;
  *) echo "Unsupported simulator architecture" >&2; exit 1 ;;
esac
case "${BOTHO_MOBILE_NETWORK:-testnet}" in
  testnet) features=ios ;;
  mainnet) features=ios,mainnet ;;
  *) echo "BOTHO_MOBILE_NETWORK must be testnet or mainnet" >&2; exit 2 ;;
esac
for target in aarch64-apple-ios "$simulator"; do
  cargo build --locked --release --target "$target" -p botho-mobile --no-default-features --features "$features" --lib
done
module_dir="$repo/mobile/app/modules/botho-wallet/ios"
tmp=$(mktemp -d "$module_dir/.build-XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/Headers"
cp "$module_dir/Generated/botho_mobileFFI.h" "$tmp/Headers/"
cp "$module_dir/Generated/botho_mobileFFI.modulemap" "$tmp/Headers/module.modulemap"
xcodebuild -create-xcframework \
  -library "$target_dir/aarch64-apple-ios/release/libbotho_mobile.a" -headers "$tmp/Headers" \
  -library "$target_dir/$simulator/release/libbotho_mobile.a" -headers "$tmp/Headers" \
  -output "$tmp/BothoMobile.xcframework"
mkdir -p "$module_dir/BothoMobile.xcframework"
rsync -a --delay-updates --delete-after "$tmp/BothoMobile.xcframework/" "$module_dir/BothoMobile.xcframework/"
