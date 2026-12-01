#!/bin/bash
# Reproducible Release Build Script
#
# This script produces deterministic binaries by controlling all
# environment factors that can affect compilation output.
#
# Usage:
#   ./scripts/build-release.sh [--target TARGET] [--sign]
#
# Options:
#   --target TARGET  Build for specific target (default: host)
#   --sign           GPG sign the binaries after building
#
# Environment:
#   GPG_KEY_ID       GPG key ID for signing (required if --sign)
#
# Output:
#   dist/
#     botho                    - Main node binary
#     botho.sha256             - SHA256 checksum
#     botho-wallet             - Wallet CLI binary
#     botho-wallet.sha256      - SHA256 checksum
#     botho-exchange-scanner   - Exchange scanner binary
#     botho-exchange-scanner.sha256 - SHA256 checksum
#     checksums.txt            - All checksums in one file
#     *.asc                    - GPG signatures (if --sign)

set -euo pipefail

# Script directory
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# Parse arguments
TARGET=""
SIGN=false

while [[ $# -gt 0 ]]; do
    case $1 in
        --target)
            TARGET="$2"
            shift 2
            ;;
        --sign)
            SIGN=true
            shift
            ;;
        -h|--help)
            head -30 "$0" | tail -n +2 | sed 's/^# //' | sed 's/^#//'
            exit 0
            ;;
        *)
            echo "Unknown option: $1"
            exit 1
            ;;
    esac
done

cd "$PROJECT_ROOT"

BUILD_TARGET="${TARGET:-$(rustc -vV | sed -n 's/^host: //p')}"

echo "=== Reproducible Build ==="
echo "Project root: $PROJECT_ROOT"
echo "Target: $BUILD_TARGET"
echo "Sign: $SIGN"
echo ""

# ============================================================================
# Reproducibility Environment
# ============================================================================

# Use git commit timestamp for reproducible timestamps in binaries
# This ensures the same source always produces the same binary
export SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
echo "SOURCE_DATE_EPOCH: $SOURCE_DATE_EPOCH ($(date -r "$SOURCE_DATE_EPOCH" 2>/dev/null || date -d "@$SOURCE_DATE_EPOCH"))"

# Isolated cargo directories to prevent host contamination
export CARGO_HOME="$PROJECT_ROOT/.cargo-home"
export CARGO_TARGET_DIR="$PROJECT_ROOT/target-release"

# Deterministic locale and timezone
export LC_ALL=C.UTF-8
export TZ=UTC

# Rust flags for reproducibility
# - Disable incremental compilation (can cause non-determinism)
# - Use static relocation model for consistent addresses
export CARGO_INCREMENTAL=0
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$PROJECT_ROOT=botho"
if [[ "$BUILD_TARGET" == *-apple-darwin ]]; then
    # ld hashes debug-map object paths into the Mach-O UUID. Strip only
    # the checkout prefix so the UUID and embedded ad hoc signature match.
    export RUSTFLAGS="$RUSTFLAGS -C link-arg=-Wl,-reproducible -C link-arg=-Wl,-oso_prefix,."
fi

# C/C++ flags for reproducibility (issue #640)
# randomx-rs builds the RandomX C++ library via cmake, which honours CFLAGS/CXXFLAGS.
# Without path remapping, cmake embeds the absolute build-time path into the object
# files' debug sections, making `botho` hash-different across checkout paths.
# -ffile-prefix-map rewrites both __FILE__ macros and DWARF debug paths (GCC 8+, clang 10+).
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$PROJECT_ROOT=botho"
export CXXFLAGS="${CXXFLAGS:-} -ffile-prefix-map=$PROJECT_ROOT=botho"

# Ensure consistent ordering
export LANG=C.UTF-8

echo "CARGO_HOME: $CARGO_HOME"
echo "CARGO_TARGET_DIR: $CARGO_TARGET_DIR"
echo ""

# ============================================================================
# Build
# ============================================================================

echo "=== Building Release Binaries ==="

# Build only the crates that produce shipped binaries. Building the entire
# workspace (--workspace) pulls in GUI/platform crates such as the Tauri
# desktop app (web/packages/desktop/src-tauri), which require system
# libraries like gdk-3.0/GTK that are not installed on the release runners
# (this caused the v0.1.0 release run to fail). Those crates are not part of
# a release, so we build the binary crates explicitly instead.
BUILD_ARGS=(
    --release
    --locked
    -p botho
    -p botho-wallet
    -p botho-exchange-scanner
)

# Add target if specified
if [[ -n "$TARGET" ]]; then
    BUILD_ARGS+=(--target "$TARGET")
    BINARY_DIR="$CARGO_TARGET_DIR/$TARGET/release"
else
    BINARY_DIR="$CARGO_TARGET_DIR/release"
fi

# Build all binaries
cargo build "${BUILD_ARGS[@]}"

echo ""
echo "=== Collecting Binaries ==="

# Create dist directory
DIST_DIR="$PROJECT_ROOT/dist"
rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

# Portable SHA-256: coreutils sha256sum on Linux, shasum on macOS runners
sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$@"
    else
        shasum -a 256 "$@"
    fi
}

# Use the target's executable suffix for both native and cross builds.
EXE_SUFFIX=""
if [[ "$BUILD_TARGET" == *-windows-* ]]; then
    EXE_SUFFIX=".exe"
fi
BINARIES=("botho$EXE_SUFFIX" "botho-exchange-scanner$EXE_SUFFIX" "botho-wallet$EXE_SUFFIX")

for bin in "${BINARIES[@]}"; do
    if [[ ! -s "$BINARY_DIR/$bin" ]]; then
        echo "Missing release binary: $BINARY_DIR/$bin" >&2
        exit 1
    fi
    cp "$BINARY_DIR/$bin" "$DIST_DIR/$bin"
    (cd "$DIST_DIR" && sha256 "$bin" > "$bin.sha256")
    cat "$DIST_DIR/$bin.sha256" >> "$DIST_DIR/checksums.txt"
done

echo ""
echo "=== Build Metadata ==="

# Save build metadata for verification
cat > "$DIST_DIR/build-info.txt" << EOF
Build Information
=================

Git Commit: $(git rev-parse HEAD)
Git Tag: $(git describe --tags --always 2>/dev/null || echo "untagged")
Build Date: $(date -u +"%Y-%m-%dT%H:%M:%SZ")
SOURCE_DATE_EPOCH: $SOURCE_DATE_EPOCH

Rust Version:
$(rustc --version)
$(cargo --version)

Target: $BUILD_TARGET

Cargo Profile: release

Checksums (SHA256):
$(cat "$DIST_DIR/checksums.txt")
EOF

cat "$DIST_DIR/build-info.txt"

# ============================================================================
# Signing (optional)
# ============================================================================

if [[ "$SIGN" == "true" ]]; then
    echo ""
    echo "=== GPG Signing ==="

    if [[ -z "${GPG_KEY_ID:-}" ]]; then
        echo "ERROR: GPG_KEY_ID environment variable required for signing"
        exit 1
    fi

    for bin in "${BINARIES[@]}"; do
        if [[ -f "$DIST_DIR/$bin" ]]; then
            gpg --armor --detach-sign --default-key "$GPG_KEY_ID" "$DIST_DIR/$bin"
            echo "  Signed: $bin.asc"
        fi
    done

    # Sign the checksums file
    gpg --armor --detach-sign --default-key "$GPG_KEY_ID" "$DIST_DIR/checksums.txt"
    echo "  Signed: checksums.txt.asc"
fi

echo ""
echo "=== Build Complete ==="
echo "Output directory: $DIST_DIR"
echo ""
ls -la "$DIST_DIR"
