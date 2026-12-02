# Reproducible Builds

This document explains how to verify Botho release binaries using reproducible builds.

## Overview

Reproducible builds ensure that the same source code always produces identical binaries. This allows anyone to:

1. **Verify releases**: Confirm that published binaries match the source code
2. **Detect tampering**: Identify if binaries have been modified
3. **Build trust**: Multiple parties can independently verify the same result

## Quick Verification

Work in an empty directory. Set `tag` to the release under review and
`platform` to the build you intend to install. This Linux example also works
for historical releases, including v0.6.0.

```bash
set -e
tag=v0.6.0
platform=linux-x86_64
base="https://github.com/botho-project/botho/releases/download/$tag"
archive="botho-$tag-$platform.tar.gz"
curl -fSLO "$base/$archive"
curl -fSLO "$base/checksums-$platform.txt"
```

For releases that publish `archive-checksums.txt`, verify the compressed
download before extraction. v0.6.0 publishes only per-binary checksums.
The following commands use GNU `sha256sum`. On macOS, use `shasum -a 256 -c`
for the check.

```bash
curl -fSLO "$base/archive-checksums.txt"
awk -v name="$archive" '$2 == name { print; n++ } END { if (n != 1) exit 1 }' \
  archive-checksums.txt > selected-archive.sha256
sha256sum -c selected-archive.sha256
```

Verify all three installed files against their platform's manifest before
running them. Windows distributes a ZIP containing the three `.exe` files.

```bash
mkdir extracted
tar -xzf "$archive" -C extracted
(cd extracted && sha256sum -c "../checksums-$platform.txt")
```

The historical `SHA256SUMS.txt` concatenates per-platform binary manifests.
New releases retain it for compatibility. Checksums establish agreement with
the release files served by GitHub. The rebuild procedure below additionally
compares those files to a build from the tagged source.

## How It Works

### Pinned Rust Toolchain

Rustup uses the nightly selected in the checked-out tag's `rust-toolchain`.
The release's `build-info-<platform>.txt` records the commit, target and
compiler used for each set of binaries.

### Reproducible Build Script

The `scripts/build-release.sh` script controls all environment factors:

| Factor | Setting | Purpose |
|--------|---------|---------|
| `SOURCE_DATE_EPOCH` | Git commit timestamp | Consistent embedded timestamps |
| `CARGO_INCREMENTAL` | `0` | Disable incremental compilation |
| `RUSTFLAGS` | `--remap-path-prefix` | Normalize file paths |
| macOS linker | `-reproducible -oso_prefix .` | Remove checkout paths from the object map used to compute the Mach-O UUID |
| `LC_ALL` | `C.UTF-8` | Consistent locale |
| `TZ` | `UTC` | Consistent timezone |
| `CARGO_HOME` | Isolated | Prevent host contamination |

### Build Isolation

Each build uses isolated directories:

```
project/
├── .cargo-home/       # Isolated cargo cache
├── target-release/    # Isolated build output
└── dist/              # Final binaries and checksums
```

## Full Verification Process

### Prerequisites

- Git
- Rust (installed via rustup)
- Same OS as the target platform

### Step 1: Clone and Checkout

```bash
git clone https://github.com/botho-project/botho.git
cd botho
git checkout "$tag"
```

### Step 2: Build

On a Linux x86_64 builder matching the release runner, run

```bash
./scripts/build-release.sh --target x86_64-unknown-linux-gnu
```

### Step 3: Compare Checksums

```bash
curl -fSLo "checksums-$platform.txt" "$base/checksums-$platform.txt"
(cd dist && sha256sum -c "../checksums-$platform.txt")
```

All three files must report `OK`. For builds made with
`scripts/build-release.sh --sign`, the signer also produces
`checksums.txt.asc` alongside `checksums.txt`. Verify it with
`gpg --verify checksums.txt.asc checksums.txt` using an independently
authenticated signing key.

## Cross-Platform Verification

### Linux (x86_64)

```bash
./scripts/build-release.sh --target x86_64-unknown-linux-gnu
```

### Linux (aarch64)

This is the deploy target for the ARM64 seed/faucet hosts. The release
workflow builds it natively on an `ubuntu-22.04-arm` runner. The release
job starts the node, wallet and exchange scanner in a clean Ubuntu 22.04
container on each Linux architecture. The published v0.6.0 ARM64 node
requires glibc 2.38 and fails to start on Ubuntu 22.04. To build it
locally on a non-ARM host, use a cross-linker (e.g. `cross` or
`cargo-zigbuild`):

```bash
./scripts/build-release.sh --target aarch64-unknown-linux-gnu
```

### macOS (Intel)

```bash
./scripts/build-release.sh --target x86_64-apple-darwin
```

### macOS (Apple Silicon)

```bash
./scripts/build-release.sh --target aarch64-apple-darwin
```

### Windows

```bash
./scripts/build-release.sh --target x86_64-pc-windows-msvc
```

## Docker Reference Build

For a Linux x86-64 comparison, set `BUILDER_IMAGE` to the image used for
both builds. It needs rustup, a C/C++ compiler, CMake, pkg-config and the
OpenSSL development headers. Run this from the release checkout.

```bash
docker run --rm --platform linux/amd64 -v "$PWD:/workspace" -w /workspace \
  "$BUILDER_IMAGE" env -u RUSTUP_TOOLCHAIN bash -ec 'rustup show active-toolchain
    ./scripts/build-release.sh --target x86_64-unknown-linux-gnu'
```

Native compilers and system libraries in the image can differ from those on the release runner.

## Verify the running node's chain

After starting the candidate with the intended configuration, query the same
RPC endpoint the wallet or exchange scanner will use. Compare both the network
name and block zero with the release source. A node running on an existing
data directory can report its configured name even if the ledger was
initialized for another network.

| Network | Block-zero header hash in this source |
|---|---|
| `botho-mainnet` | `34ccd72482b8bc48d294951a1644062e96f67db9f726ebe63b59f08f910cb09b` |
| `botho-testnet` | `9ba39a7a724ce1c954d9cbf9b83c019e898a5129ef5f485c0488a3fad6d396df` |

This example checks the loopback mainnet endpoint. For testnet, use port
17101 and both testnet values from the table.

```bash
set -euo pipefail
rpc=http://127.0.0.1:7101/rpc
network=botho-mainnet
genesis=34ccd72482b8bc48d294951a1644062e96f67db9f726ebe63b59f08f910cb09b
curl -fsS -H 'Content-Type: application/json' --data '{"jsonrpc":"2.0","id":1,"method":"node_getStatus","params":{}}' "$rpc" |
  jq -e --arg network "$network" '.result.network == $network'
curl -fsS -H 'Content-Type: application/json' --data '{"jsonrpc":"2.0","id":2,"method":"getBlockByHeight","params":{"height":0}}' "$rpc" |
  jq -e --arg genesis "$genesis" '.result.height == 0 and .result.hash == $genesis'
```

Record the matching pair alongside the artifact digest and deployed source
revision. Wallets and scanners with a v2 account address check the same pair.

## Troubleshooting

### Checksums Don't Match

1. **Wrong Rust version**: Verify `rustc --version` matches the pinned version
2. **Different target**: Ensure you're building for the correct platform
3. **Modified source**: Check `git status` for uncommitted changes
4. **Native dependencies**: Some dependencies compile differently across systems

### Build Fails

1. **Missing dependencies**: Install platform-specific build tools
2. **Disk space**: Ensure sufficient space for build artifacts (~5GB)
3. **Memory**: Large builds may require 8GB+ RAM

## Known Limitations

1. **Native code**: Dependencies with C/C++ code may vary across systems
2. **Nightly Rust**: Using nightly means the toolchain date is critical
3. **Cross-compilation**: Some targets require additional setup

## CI/CD Integration

The release workflow builds five targets, verifies each platform's three
binaries against its manifest and packages the checked bytes. A runner
for each target downloads its prepared archive, verifies its checksums
and starts the node, wallet and exchange scanner. The packaged node
restores a testnet snapshot at block 8. Its export must match the
testnet genesis, original tip and state commitment. The same node must
require explicit mainnet opt-in, initialize the expected mainnet genesis,
reject that testnet snapshot on mainnet and re-export the original mainnet
state byte for byte. From the restored testnet ledger the job starts a
temporary loopback relay with seed discovery and minting disabled.
It checks that the relay reports its own peer ID, the restored tip and the
full Git commit selected by the release event. To repeat the check on the
matching platform with Python 3 installed, run
`bash scripts/check-release-runtime.sh path/to/release-assets "$tag" "$platform" "$commit"`.
With three arguments the script uses `GITHUB_SHA`, a full commit supplied
as the release identifier, or the commit behind the local release tag.

Both a manual dry run and a tagged release require a second Linux x86_64
build to match all three binaries byte for byte. To rehearse a candidate,
select its branch in the Release Build workflow and enable `dry_run`.
The archives and checksums are available as workflow artifacts. Publication
requires a version tag and `dry_run` disabled. Release signing is a separate
operator step.

See [the release workflow](../../.github/workflows/release.yml).

## Security Considerations

### Supply Chain Security

- All dependencies are locked in `Cargo.lock`
- Patched crates use specific Git commits
- The build script isolates cargo cache

### Verification Recommendations

For high-security deployments:

1. Build from source on trusted hardware
2. Compare checksums with multiple independent verifiers
3. Verify GPG signatures when available
4. Audit the build script before running

## Web Operator Bundle

The node binaries above are not the only artifact operators verify. The
**operator dashboard** (`/operator`) is a browser bundle that imports the
operator signing key, so operators can verify and self-host it using the same
build-then-compare-hashes discipline. See
[`self-hosted-operator-dashboard.md`](./self-hosted-operator-dashboard.md) for
the web-bundle procedure (`web/scripts/verify-operator-bundle.sh`) and
[`../security/quorum-write-path.md`](../security/quorum-write-path.md) §8.3.1 for
why it matters.

## Resources

- [Reproducible Builds](https://reproducible-builds.org/) - Standards and best practices
- [Rust Reproducibility](https://reproducible-builds.org/docs/source-date-epoch/) - Rust-specific guidance
- [cargo-auditable](https://github.com/rust-secure-code/cargo-auditable) - Dependency auditing

## Release Key

A project release-signing key and fingerprint are pending publication.
